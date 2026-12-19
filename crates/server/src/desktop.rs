//! A window subscribes to one session. Its own engine terminals are display mirrors:
//! selection, scrolling and search stay local; only the server answers PTY queries.

use std::cell::Cell;
use std::collections::{BTreeMap, VecDeque};
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

use termy_engine::config::WorkingDirFallback;
use termy_engine::{ColorScheme, SNAPSHOT_VERSION, Terminal, TerminalOptions};

use crate::command::{Kind, Open, Target};
use crate::frame::{self, Frame, Mirror};
use crate::host::Server;
use crate::layout::PaneId;
use crate::local::{self, Stream};
use crate::model::{Tab, Viewer, World};
use crate::output::{Failure, Result};
use crate::tabs::TabAction;
use crate::wire::{self, Reader};

const DATA: u8 = 1;
const SIZE: u8 = 2;
const OPEN: u8 = 3;
const FOCUS: u8 = 4;
const CLEAR_SCREEN: u8 = 5;
const CLEAR_HISTORY: u8 = 6;
const CONFIG: u8 = 7;
const CLIPBOARD: u8 = 8;
const FONT: u8 = 9;
const VIEWPORT: u8 = 10;
const TAB: u8 = 11;
const TAB_CONTROLS: u8 = 0x80;
const NATIVE_TABS: u8 = 0x40;
const PINNED: u8 = 0x20;
const LEGACY_TAB: u8 = 0;
const MAX_WRITE: usize = 16 << 20;

/// A normal launch reattaches the detached session that most recently lost its windows. An
/// explicit program, directory or new window starts fresh.
#[derive(Debug, Default)]
pub struct Launch {
    pub cwd: Option<PathBuf>,
    /// Where the launch came from (this process's folder when none): a new session starts there
    /// under `working_dir_fallback = "process"`, a reattached one is left as it is.
    pub caller: Option<PathBuf>,
    pub command: Vec<String>,
    pub new_tab: bool,
    pub new_window: bool,
    pub input: Option<String>,
    pub grid: Option<(u16, u16)>,
    pub appearance: Option<(bool, ColorScheme)>,
    /// The window is a native tab's (macOS), showing one tab of its session.
    pub pin: Option<Pin>,
}

/// Which tab a native tab's window shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pin {
    /// The attached session's selected tab; the host asks for windows for its other tabs.
    Selected,
    /// Tab `id`, which the host asked a window for.
    Tab(u32),
    /// A new tab after tab `id`, in that tab's session.
    After(u32),
}

impl Launch {
    pub(crate) fn message(&self, tag: u8) -> Vec<u8> {
        let mut buf = vec![tag];
        if tag == wire::ATTACH {
            wire::number(&mut buf, SNAPSHOT_VERSION);
            let (cols, rows) = self.grid.unwrap_or_default();
            buf.extend(cols.to_le_bytes());
            buf.extend(rows.to_le_bytes());
            let appearance = match self.appearance {
                None => 0,
                Some((dark, scheme)) => {
                    1 + u8::from(dark) + 2 * u8::from(scheme == ColorScheme::Dark)
                }
            };
            let pinned = match self.pin {
                Some(Pin::Tab(id)) => Some((1, id)),
                Some(Pin::After(id)) => Some((2, id)),
                _ => None,
            };
            let native = match (self.pin, pinned) {
                (None, _) => 0,
                (Some(_), None) => NATIVE_TABS,
                (Some(_), Some(_)) => NATIVE_TABS | PINNED,
            };
            buf.push(appearance | TAB_CONTROLS | native);
            let cwd = self.caller.clone().or_else(|| std::env::current_dir().ok());
            wire::text(
                &mut buf,
                cwd.as_deref().and_then(|p| p.to_str()).unwrap_or_default(),
            );
            if let Some((kind, id)) = pinned {
                buf.push(kind);
                wire::number(&mut buf, id);
            }
        }
        buf.extend([u8::from(self.new_tab), u8::from(self.new_window)]);
        let cwd = self.cwd.as_ref().map(|path| path.to_string_lossy());
        wire::text(&mut buf, cwd.as_deref().unwrap_or_default());
        wire::args(&mut buf, &self.command);
        wire::text(&mut buf, self.input.as_deref().unwrap_or_default());
        wire::command_path(&mut buf, &self.command);
        buf
    }

    pub(crate) fn read(mut reader: Reader<'_>) -> io::Result<(Self, Option<String>)> {
        let new_tab = reader.byte()? != 0;
        let new_window = reader.byte()? != 0;
        let path = reader.text()?;
        let cwd = (!path.is_empty()).then(|| PathBuf::from(path));
        let command = reader.args()?;
        let text = reader.text()?;
        let input = (!text.is_empty()).then(|| text.to_owned());
        let search_path = reader.command_path(&command)?;
        reader.end()?;
        Ok((
            Self {
                cwd,
                command,
                new_tab,
                new_window,
                input,
                ..Self::default()
            },
            search_path,
        ))
    }
}

fn attach(
    world: &mut World,
    mut viewer: Viewer,
    launch: Launch,
    caller: &str,
    search_path: Option<String>,
) -> Result<()> {
    world.configure(launch.appearance);
    let mut open = Open {
        cwd: launch.cwd,
        command: launch.command,
        search_path,
        grid: launch.grid,
        select: false,
        ..Open::default()
    };
    let tab = |world: &World, id| {
        world.find(
            Some(Target {
                kind: Kind::Tab,
                id,
            }),
            None,
        )
    };
    let at = match launch.pin {
        Some(Pin::Tab(id)) => {
            let at = tab(world, id)?;
            let s = &mut world.sessions[at.session];
            if s.viewers.iter().any(|v| v.mirrors(id)) {
                return Err(Failure::invalid("tab already has a window"));
            }
            s.opening.retain(|&t| t != id);
            let panes = s.tabs[at.tab].panes();
            let (typing, rest) = std::mem::take(&mut s.typing)
                .into_iter()
                .partition(|(pane, _)| panes.contains(pane));
            s.typing = rest;
            viewer.typing = typing;
            if let Some(controls) = &mut viewer.controls {
                controls.raise = s.active == at.tab;
                controls.focus = s.focusing.take_if(|&mut t| t == id).is_some();
            }
            world.unwatch(at.session, false, Some(id));
            viewer.tab = Some(id);
            world.sessions[at.session].viewers.push(viewer);
            world.sessions[at.session].changed();
            if world.active == world.sessions[at.session].id {
                world.desktop_selected(at.session);
            }
            return Ok(());
        }
        Some(Pin::After(id)) => {
            let base = tab(world, id)?;
            if !world.sessions[base.session].native() {
                return Err(Failure::invalid("not a native tab"));
            }
            world.create(Kind::Tab, Some(base), open)?
        }
        Some(Pin::Selected) | None => {
            let resume = !launch.new_window && open.command.is_empty() && open.cwd.is_none();
            match world.newest_detached() {
                Some(i) if resume || launch.new_tab => {
                    world.detach(i);
                    world.sessions[i].opening.clear();
                    let current = world.current(i);
                    if launch.new_tab {
                        world.create(Kind::Tab, Some(current), open)?
                    } else {
                        current
                    }
                }
                _ if resume
                    && !launch.new_tab
                    && launch.input.is_none()
                    && let Some(restored) = world.restore(open.grid) =>
                {
                    restored
                }
                _ => {
                    let shell = &world.config.shell;
                    if open.cwd.is_none()
                        && shell.working_dir.is_none()
                        && !caller.is_empty()
                        && shell.working_dir_fallback == WorkingDirFallback::Process
                    {
                        open.cwd = Some(caller.into());
                    }
                    world.create(Kind::Session, None, open)?
                }
            }
        }
    };
    if let Some(text) = launch.input {
        viewer.typing.push((at.pane, text));
    }
    if launch.pin.is_some() {
        viewer.tab = Some(world.sessions[at.session].tabs[at.tab].id);
    }
    world.sessions[at.session].viewers.push(viewer);
    world.select(at, Some(at.session));
    Ok(())
}

fn offer_checkpoint(socket: &mut Stream, version: u32) -> io::Result<()> {
    if version == SNAPSHOT_VERSION {
        return wire::send(socket, &[]);
    }
    let sample = Terminal::new(TerminalOptions {
        cols: 1,
        rows: 1,
        ..Default::default()
    });
    wire::send(&mut *socket, &sample.encode_snapshot())?;
    let mut ack = [0];
    socket.read_exact(&mut ack)?;
    if ack != [1] {
        return Err(wire::invalid());
    }
    Ok(())
}

fn accept_checkpoint(socket: &mut Stream) -> io::Result<()> {
    let mut sample = Vec::new();
    wire::receive(&mut *socket, &mut sample, wire::REQUEST_LIMIT)?;
    if !sample.is_empty() {
        Terminal::decode_snapshot(&sample).map_err(|_| {
            io::Error::other("incompatible engine checkpoint; reopen with the server's Termy version (sessions are still running)")
        })?;
        socket.write_all(&[1])?;
    }
    Ok(())
}

pub(crate) fn serve(
    mut socket: Stream,
    mut request: Reader<'_>,
    server: &Arc<Server>,
) -> io::Result<()> {
    offer_checkpoint(&mut socket, request.number()?)?;
    let grid = request.number()?;
    let options = request.byte()?;
    let appearance = options & !(TAB_CONTROLS | NATIVE_TABS | PINNED);
    let caller = request.text()?;
    let pin = if options & PINNED != 0 {
        let kind = request.byte()?;
        let id = request.number()?;
        Some(match kind {
            1 => Pin::Tab(id),
            2 => Pin::After(id),
            _ => return Err(wire::invalid()),
        })
    } else {
        (options & NATIVE_TABS != 0).then_some(Pin::Selected)
    };
    let (mut launch, search_path) = Launch::read(request)?;
    launch.pin = pin.filter(|_| options & TAB_CONTROLS != 0);
    launch.grid = (grid != 0).then(|| Terminal::bounded_size(grid as u16, (grid >> 16) as u16));
    if let Some(bits) = appearance.checked_sub(1) {
        let scheme = if bits & 2 != 0 {
            ColorScheme::Dark
        } else {
            ColorScheme::Light
        };
        launch.appearance = Some((bits & 1 != 0, scheme));
    }
    let (notify, changes) = mpsc::sync_channel(1);
    let mut writer = socket.try_clone()?;
    local::streaming(&socket)?;
    let id = {
        let mut world = server.world();
        if server.stopping() {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        let id = world.allocate().map_err(|e| io::Error::other(e.message))?;
        let view = Viewer {
            id,
            focused: true,
            notify,
            dirty: true,
            typing: Vec::new(),
            controls: (options & TAB_CONTROLS != 0).then(crate::tabs::Controls::default),
            error: None,
            tab: None,
            windows: Vec::new(),
        };
        if let Err(e) = attach(&mut world, view, launch, caller, search_path) {
            drop(world);
            return frame::failed(socket, &e.message);
        }
        id
    };
    let source = Arc::clone(server);
    let output = thread::Builder::new()
        .name("termy-display".into())
        .spawn(move || {
            let mut frame = Frame::default();
            while changes.recv().is_ok() {
                if !frame.prepare(&mut source.world(), id) {
                    break;
                }
                if frame.send(&mut writer).is_err() {
                    local::disconnect(&writer);
                    return;
                }
            }
            let _ = frame::closed(&mut writer);
            local::disconnect(&writer);
        });
    if output.is_ok() {
        let mut buf = Vec::new();
        while wire::receive(&mut socket, &mut buf, MAX_WRITE + 16).is_ok() {
            let mut world = server.world();
            let Some(index) = world.viewing(id) else {
                break;
            };
            if let Err(e) = input(server, &mut world, index, id, Reader(&buf))
                && let Some(i) = world.viewing(id)
                && let Some(viewer) = world.sessions[i].viewer_mut(id)
            {
                viewer.error = Some(e.message);
                viewer.wake();
            }
        }
    }
    let mut world = server.world();
    if let Some(i) = world.viewing(id) {
        world.release(i, id);
    }
    drop(world);
    local::disconnect(&socket);
    output.map(drop)
}

fn input(
    server: &Server,
    world: &mut World,
    index: usize,
    viewer: u32,
    mut message: Reader<'_>,
) -> Result<()> {
    let tag = message.byte()?;
    let session = world.sessions[index].id;
    match tag {
        TAB => crate::tabs::handle(server, world, index, viewer, message)?,
        FOCUS => {
            let focused = message.byte()? != 0;
            let Some(view) = world.sessions[index].viewer_mut(viewer) else {
                return Ok(());
            };
            view.focused = focused;
            let pinned = view.tab.is_some();
            if focused {
                world.active = session;
                world.desktop_selected(index);
                if pinned {
                    let at = world.seat(index, viewer);
                    if world.sessions[index].active != at.tab {
                        world.select(at, Some(index));
                    }
                }
            }
        }
        OPEN => crate::tabs::open(world, index, viewer, message, false)?,
        CONFIG => {
            let dark = message.byte()? != 0;
            let scheme = if message.byte()? == 1 {
                ColorScheme::Dark
            } else {
                ColorScheme::Light
            };
            world.configure(Some((dark, scheme)));
        }
        _ => {
            let id = message.number()?;
            let Some(pane) = world.panes.get_mut(&id).filter(|p| p.session == session) else {
                return Ok(());
            };
            match tag {
                DATA => pane.write(message.0)?,
                VIEWPORT => {
                    let grid = message.number()?;
                    world.sessions[index].grid =
                        Terminal::bounded_size(grid as u16, (grid >> 16) as u16);
                }
                SIZE => {
                    let grid = message.number()?;
                    let pixels = message.number()?;
                    pane.resize(
                        grid as u16,
                        (grid >> 16) as u16,
                        pixels as u16,
                        (pixels >> 16) as u16,
                    )?;
                    world.sessions[index].wake();
                }
                CLEAR_SCREEN | CLEAR_HISTORY => {
                    pane.process.with_terminal(|t| {
                        if tag == CLEAR_SCREEN {
                            t.clear_keeping_cursor_line();
                        } else {
                            t.clear_history();
                        }
                        pane.changes.lock().expect("change buffer").stop();
                    });
                    world.sessions[index].wake();
                }
                CLIPBOARD => {
                    let selection = message.byte()?;
                    let allowed = message.byte()? != 0;
                    pane.process.with_terminal(|t| {
                        if t.pending_clipboard_read() == Some(selection) {
                            t.answer_clipboard_read(allowed.then_some(message.0));
                        }
                    });
                }
                FONT => {
                    let size = f32::from_bits(message.number()?);
                    let family = message.text()?;
                    if size.is_finite() && family.len() <= 1024 {
                        pane.process.with_terminal(|t| t.set_font(family, size));
                    }
                }
                _ => return Err(Failure::invalid("unknown desktop message")),
            }
        }
    }
    Ok(())
}

/// A complete selection and split tree with one terminal per leaf.
pub struct View {
    pub session: u32,
    pub active: usize,
    pub tabs: Vec<Tab>,
    pub panes: BTreeMap<PaneId, RemotePane>,
    pub confirm_close: Option<(u32, String)>,
    pub raise: bool,
    /// Raising also activates the app and takes the keyboard.
    pub focus: bool,
    pub tab_target: Option<PaneId>,
    pub tab_controls: bool,
    /// A native tab's window: `tabs` holds its one tab.
    pub native: bool,
    /// Tabs, by session and tab ID, to open native tab windows for.
    pub windows: Vec<(u32, u32)>,
}

pub enum DisplayEvent {
    Layout(View),
    Type(PaneId, String),
    Error(String),
    Disconnected(String),
    Closed,
}

struct Events {
    send: SyncSender<DisplayEvent>,
    woken: Arc<AtomicBool>,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl Events {
    fn notify(&self) {
        if !self.woken.swap(true, Ordering::AcqRel) {
            (self.wake)();
        }
    }

    fn emit(&self, event: DisplayEvent) -> io::Result<()> {
        self.send
            .send(event)
            .map_err(|_| io::ErrorKind::BrokenPipe)?;
        self.notify();
        Ok(())
    }
}

/// Window-scoped stream. Dropping it detaches without terminating the session.
pub struct Client {
    input: Arc<Outbox>,
    events: Receiver<DisplayEvent>,
    woken: Arc<AtomicBool>,
    viewport: Option<(PaneId, (u16, u16))>,
    current: Cell<(u32, PaneId)>,
    legacy: Cell<bool>,
    legacy_target: Cell<Option<u32>>,
}

impl Client {
    /// Starts the connection off the UI thread; layout and failures arrive via [`Self::poll`].
    pub fn attach(launch: Launch, wake: impl Fn() + Send + Sync + 'static) -> io::Result<Self> {
        let (send, events) = mpsc::sync_channel(16);
        let woken = Arc::new(AtomicBool::new(false));
        let updates = Arc::new(Events {
            send,
            woken: Arc::clone(&woken),
            wake: Box::new(wake),
        });
        let input = Arc::new(Outbox::default());
        let handle = Arc::clone(&input);
        thread::Builder::new()
            .name("termy-view".into())
            .spawn(move || {
                let result = read_updates(launch, &handle, &updates);
                handle.close();
                if let Err(e) = result {
                    let _ = updates.emit(DisplayEvent::Disconnected(e.to_string()));
                }
            })?;
        Ok(Self {
            input,
            events,
            woken,
            viewport: None,
            current: Cell::new((0, 0)),
            legacy: Cell::new(false),
            legacy_target: Cell::new(None),
        })
    }

    /// Re-arms the wakeup and drains control changes. Output is already in the mirrors.
    pub fn poll(&self) -> impl Iterator<Item = DisplayEvent> + '_ {
        self.woken.store(false, Ordering::Release);
        let error = self.input.pending.lock().expect("input queue").error.take();
        error
            .map(DisplayEvent::Error)
            .into_iter()
            .chain(self.events.try_iter())
            .map(|mut event| {
                if let DisplayEvent::Layout(view) = &mut event {
                    let tab = &view.tabs[view.active];
                    let (session, _) = self.current.replace((view.session, tab.focus));
                    if !view.tab_controls {
                        self.legacy.set(true);
                        view.tab_target = self.legacy_target.take().map(|id| {
                            if session == view.session && tab.id == id {
                                tab.focus
                            } else {
                                0
                            }
                        });
                    }
                } else if matches!(event, DisplayEvent::Error(_)) {
                    self.legacy_target.set(None);
                }
                event
            })
    }

    pub fn legacy(&self) -> bool {
        self.legacy.get()
    }

    fn tab_request(&self) -> Vec<u8> {
        let (session, pane) = self.current.get();
        let mut out = vec![TAB];
        wire::number(&mut out, session);
        wire::number(&mut out, pane);
        out
    }

    pub fn open_tab(&self, launch: Launch) -> bool {
        if self.legacy() {
            self.legacy_target.set(Some(0));
            return self.input.send(launch.message(OPEN));
        }
        let mut out = self.tab_request();
        out.extend(launch.message(0));
        self.input.send(out)
    }

    pub fn tab(&self, action: TabAction) -> bool {
        if self.legacy() {
            let wait = match action {
                TabAction::Select(id) => Some(id),
                TabAction::ConfirmClose(_) => Some(0),
                _ => None,
            };
            let mut out = vec![LEGACY_TAB];
            wire::number(&mut out, self.current.get().1);
            action.encode(&mut out);
            self.legacy_target.set(wait);
            return self.input.send(out) && wait.is_some();
        }
        let mut out = self.tab_request();
        action.encode(&mut out);
        self.input.send(out)
    }

    pub fn set_focused(&self, focused: bool) {
        self.input.send(vec![FOCUS, u8::from(focused)]);
    }

    /// The unsplit area, for sizing new tabs and layouts while detached. Summing
    /// individual PTYs would accumulate their rounding, minimums and padding.
    pub fn viewport(&mut self, pane: PaneId, grid: (u16, u16)) {
        if self.viewport != Some((pane, grid)) {
            self.viewport = Some((pane, grid));
            let mut out = vec![VIEWPORT];
            wire::number(&mut out, pane);
            out.extend(grid.0.to_le_bytes());
            out.extend(grid.1.to_le_bytes());
            self.input.send(out);
        }
    }

    pub fn configure(&self, dark: bool, scheme: ColorScheme) {
        self.input.send(vec![
            CONFIG,
            u8::from(dark),
            u8::from(scheme == ColorScheme::Dark),
        ]);
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.input.close();
    }
}

fn read_updates(launch: Launch, input: &Arc<Outbox>, updates: &Arc<Events>) -> io::Result<()> {
    let mut socket = local::connect(Some(local::Mode::Automatic))?;
    input.connect(socket.try_clone()?)?;
    wire::send(&mut socket, &launch.message(wire::ATTACH))?;
    accept_checkpoint(&mut socket)?;
    local::streaming(&socket)?;
    let mut writer = socket.try_clone()?;
    let output = Arc::clone(input);
    let replies = Arc::clone(updates);
    thread::Builder::new()
        .name("termy-input".into())
        .spawn(move || {
            while let Some(data) = output.next() {
                if data[0] == LEGACY_TAB {
                    if let Err(error) = crate::tabs::legacy(Reader(&data[1..])) {
                        let _ = replies.emit(DisplayEvent::Error(error.message));
                    }
                    continue;
                }
                if wire::send(&mut writer, &data).is_err() {
                    break;
                }
            }
            local::disconnect(&writer);
        })?;
    let mut frames = frame::Receiver::default();
    while frames.read(&mut socket)? {
        if frames.changed || !frames.windows.is_empty() {
            let layout = &frames.layout;
            let panes = layout
                .panes
                .iter()
                .map(|(&id, mirror)| {
                    (
                        id,
                        RemotePane {
                            id,
                            mirror: mirror.clone(),
                            input: Arc::clone(input),
                        },
                    )
                })
                .collect();
            updates.emit(DisplayEvent::Layout(View {
                session: layout.session,
                active: layout.active,
                tabs: layout.tabs.clone(),
                panes,
                confirm_close: frames.confirm_close.take(),
                raise: frames.raise,
                focus: frames.focus,
                tab_target: frames.tab_target,
                tab_controls: frames.controls,
                native: frames.native,
                windows: std::mem::take(&mut frames.windows),
            }))?;
        }
        for (id, text) in frames.typing.drain(..) {
            updates.emit(DisplayEvent::Type(id, text))?;
        }
        if let Some(error) = frames.error.take() {
            updates.emit(DisplayEvent::Error(error))?;
        }
        updates.notify();
    }
    updates.emit(DisplayEvent::Closed)
}

#[derive(Default)]
struct Outbox {
    pending: Mutex<Pending>,
    ready: Condvar,
}

#[derive(Default)]
struct Pending {
    socket: Option<Stream>,
    queue: VecDeque<Vec<u8>>,
    bytes: usize,
    error: Option<String>,
    closed: bool,
}

impl Outbox {
    fn connect(&self, socket: Stream) -> io::Result<()> {
        let mut pending = self.pending.lock().expect("input queue");
        if pending.closed {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        pending.socket = Some(socket);
        Ok(())
    }

    fn close(&self) {
        let mut pending = self.pending.lock().expect("input queue");
        pending.closed = true;
        pending.queue.clear();
        self.ready.notify_one();
        if let Some(socket) = pending.socket.take() {
            local::disconnect(&socket);
        }
    }

    fn send(&self, data: Vec<u8>) -> bool {
        let mut pending = self.pending.lock().expect("input queue");
        if pending.closed {
            return false;
        }
        if data[0] == SIZE {
            if let Some(old) = pending
                .queue
                .iter_mut()
                .rev()
                .find(|m| m.get(..5) == data.get(..5))
            {
                *old = data;
                return true;
            }
        } else if data.len() + pending.bytes > MAX_WRITE + 16 || pending.queue.len() >= 4096 {
            pending.error = Some("Server input queue is full; input was not sent".into());
            return false;
        }
        pending.bytes += data.len();
        pending.queue.push_back(data);
        self.ready.notify_one();
        true
    }

    fn next(&self) -> Option<Vec<u8>> {
        let pending = self.pending.lock().expect("input queue");
        let mut pending = self
            .ready
            .wait_while(pending, |p| p.queue.is_empty() && !p.closed)
            .expect("input queue");
        let data = pending.queue.pop_front()?;
        pending.bytes -= data.len();
        Some(data)
    }
}

/// A live, addressable terminal. Writes always target this ID, never a mutable index.
pub struct RemotePane {
    id: PaneId,
    mirror: Mirror,
    input: Arc<Outbox>,
}

impl RemotePane {
    pub fn same_terminal(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.mirror.terminal, &other.mirror.terminal)
    }

    pub fn cwd(&self) -> Option<PathBuf> {
        self.mirror.cwd.clone()
    }

    pub fn with_terminal<R>(&self, f: impl FnOnce(&mut Terminal) -> R) -> R {
        let mut t = self.mirror.terminal.lock().expect("display terminal");
        let result = f(&mut t);
        t.take_output();
        result
    }

    fn send(&self, tag: u8, payload: &[u8]) {
        if payload.len() > MAX_WRITE {
            self.input.pending.lock().expect("input queue").error =
                Some("Input exceeds 16 MiB; nothing was sent".into());
            return;
        }
        let mut buf = Vec::with_capacity(payload.len() + 5);
        buf.push(tag);
        wire::number(&mut buf, self.id);
        buf.extend(payload);
        self.input.send(buf);
    }

    pub fn write(&self, bytes: &[u8]) {
        if !bytes.is_empty() {
            self.send(DATA, bytes);
        }
    }

    pub fn resize(&self, cols: u16, rows: u16, px: (u16, u16)) {
        let mut size = [0; 8];
        for (out, n) in size
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip([cols, rows, px.0, px.1])
        {
            out.copy_from_slice(&n.to_le_bytes());
        }
        self.send(SIZE, &size);
    }

    pub fn clear_history(&self) {
        self.send(CLEAR_HISTORY, &[]);
    }

    pub fn clear_screen(&self) {
        self.send(CLEAR_SCREEN, &[]);
    }

    pub fn answer_clipboard(&self, selection: u8, data: Option<&[u8]>) {
        let mut bytes = vec![selection, u8::from(data.is_some())];
        bytes.extend(data.unwrap_or_default());
        self.send(CLIPBOARD, &bytes);
    }

    pub fn font(&self, family: &str, size: f32) {
        let mut buf = Vec::new();
        wire::number(&mut buf, size.to_bits());
        wire::text(&mut buf, family);
        self.send(FONT, &buf);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_version_difference_uses_the_public_decoder_before_attach() {
        let (mut server, mut client) = Stream::pair().unwrap();
        let offer = thread::spawn(move || offer_checkpoint(&mut server, SNAPSHOT_VERSION + 1));
        accept_checkpoint(&mut client).unwrap();
        offer.join().unwrap().unwrap();
    }

    #[test]
    fn a_reader_rejects_an_unknown_checkpoint_without_acknowledging_it() {
        let (mut server, mut client) = Stream::pair().unwrap();
        wire::send(&mut server, b"unsupported checkpoint").unwrap();
        let error = accept_checkpoint(&mut client).unwrap_err();
        assert!(error.to_string().contains("sessions are still running"));
        drop(client);
        assert_eq!(server.read(&mut [0]).unwrap(), 0);
    }
}
