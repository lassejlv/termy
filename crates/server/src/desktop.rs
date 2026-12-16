//! A window subscribes to one session. Its own engine terminals are display mirrors:
//! selection, scrolling and search stay local; only the server answers PTY queries.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread;

use termy_engine::config::WorkingDirFallback;
use termy_engine::{ColorScheme, SNAPSHOT_VERSION, Terminal, TerminalOptions};

use crate::command::{Kind, Open};
use crate::frame::{self, Frame, Mirror};
use crate::host::Server;
use crate::layout::PaneId;
use crate::local::{self, Stream};
use crate::model::{Tab, Viewer, World};
use crate::output::Result;
use crate::tabs::TabAction;
use crate::wire::{self, Reader};

mod actions;
mod launch;
mod outbox;
use actions::input;
#[cfg(target_os = "linux")]
pub(crate) use actions::remote_input;
pub use launch::{Launch, Remote};
pub(crate) use outbox::Outbox;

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
const LEGACY_TAB: u8 = 0;
const MAX_WRITE: usize = 16 << 20;

fn attach(
    world: &mut World,
    mut viewer: Viewer,
    launch: Launch,
    caller: &str,
    search_path: Option<String>,
) -> Result<()> {
    world.configure(launch.appearance);
    let available = world
        .session_index(world.active)
        .filter(|&i| world.sessions[i].viewer.is_none());
    let resume = !launch.new_window && launch.command.is_empty() && launch.cwd.is_none();
    let mut open = Open {
        cwd: launch.cwd,
        command: launch.command,
        search_path,
        grid: launch.grid,
        select: false,
        ..Open::default()
    };
    let at = match available {
        Some(i) if resume || launch.new_tab => {
            world.detach(i);
            let current = world.current(i);
            if launch.new_tab {
                world.create(Kind::Tab, Some(current), open)?
            } else {
                current
            }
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
    };
    if let Some(text) = launch.input {
        viewer.typing.push((at.pane, text));
    }
    world.sessions[at.session].viewer = Some(viewer);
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
    let appearance = options & !TAB_CONTROLS;
    let caller = request.text()?;
    let (mut launch, search_path) = Launch::read(request)?;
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
            remote_owner: None,
            focused: true,
            notify,
            dirty: true,
            typing: Vec::new(),
            controls: (options & TAB_CONTROLS != 0).then(crate::tabs::Controls::default),
            error: None,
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
            if let Err(e) = input(server, &mut world, index, Reader(&buf)) {
                let session = &mut world.sessions[index];
                if let Some(viewer) = &mut session.viewer {
                    viewer.error = Some(e.message);
                    viewer.wake();
                }
            }
        }
    }
    let mut world = server.world();
    if let Some(i) = world.viewing(id) {
        world.detach(i);
    }
    drop(world);
    local::disconnect(&socket);
    output.map(drop)
}

/// A complete selection and split tree with one terminal per leaf.
pub struct View {
    pub session: u32,
    pub active: usize,
    pub tabs: Vec<Tab>,
    pub panes: BTreeMap<PaneId, RemotePane>,
    pub confirm_close: Option<(u32, String)>,
    pub raise: bool,
    pub tab_target: Option<PaneId>,
    pub tab_controls: bool,
}

pub enum DisplayEvent {
    Layout(View),
    Type(PaneId, String),
    Error(String),
    Disconnected(String),
    Closed,
}

pub(crate) struct Events {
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

    pub(crate) fn emit(&self, event: DisplayEvent) -> io::Result<()> {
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
    remote: Option<Remote>,
    events: Receiver<DisplayEvent>,
    woken: Arc<AtomicBool>,
    viewport: Cell<Option<(PaneId, (u16, u16))>>,
    epoch: Cell<u64>,
    current: Cell<(u32, PaneId)>,
    legacy: Cell<bool>,
    legacy_target: Cell<Option<u32>>,
    requested_close: Cell<Option<u32>>,
}

impl Client {
    /// Starts the connection off the UI thread; layout and failures arrive via [`Self::poll`].
    pub fn attach(launch: Launch, wake: impl Fn() + Send + Sync + 'static) -> io::Result<Self> {
        let remote = launch.remote.clone();
        let (send, events) = mpsc::sync_channel(if remote.is_some() { 1 } else { 16 });
        let woken = Arc::new(AtomicBool::new(false));
        let updates = Arc::new(Events {
            send,
            woken: Arc::clone(&woken),
            wake: Box::new(wake),
        });
        let input = Arc::new(Outbox::new(remote.is_some()));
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
            remote,
            events,
            woken,
            viewport: Cell::new(None),
            epoch: Cell::new(0),
            current: Cell::new((0, 0)),
            legacy: Cell::new(false),
            legacy_target: Cell::new(None),
            requested_close: Cell::new(None),
        })
    }

    /// Re-arms the wakeup and drains control changes. Output is already in the mirrors.
    pub fn poll(&self) -> impl Iterator<Item = DisplayEvent> + '_ {
        self.woken.store(false, Ordering::Release);
        let error = self.input.take_error();
        error
            .map(DisplayEvent::Error)
            .into_iter()
            .chain(self.events.try_iter())
            .map(|mut event| {
                if let DisplayEvent::Layout(view) = &mut event {
                    let tab = &view.tabs[view.active];
                    let epoch = view.panes[&tab.focus].epoch;
                    if self.epoch.replace(epoch) != epoch {
                        self.viewport.set(None);
                        self.requested_close.set(None);
                    }
                    if self.input.remote {
                        view.confirm_close = view.confirm_close.take().filter(|(id, _)| {
                            view.tab_target == Some(0) && self.requested_close.get() == Some(*id)
                        });
                        if view.tab_target.is_some() {
                            self.requested_close.set(None);
                        }
                    }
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

    pub fn remote(&self) -> Option<&Remote> {
        self.remote.as_ref()
    }

    fn tab_request(&self) -> Vec<u8> {
        let (session, pane) = self.current.get();
        let mut out = vec![TAB];
        wire::number(&mut out, session);
        wire::number(&mut out, pane);
        out
    }

    pub fn open_tab(&self, launch: Launch) -> bool {
        if launch.remote.is_some() {
            self.input.error("Cannot change servers with a tab request");
            return false;
        }
        if self.input.remote {
            if launch.cwd.is_some() || !launch.command.is_empty() || launch.input.is_some() {
                self.input
                    .error("Remote tabs start the host shell; launch data was not sent");
                return false;
            }
            let mut out = self.tab_request();
            out.push(0);
            return self.input.send(self.epoch.get(), out);
        }
        if self.legacy() {
            self.legacy_target.set(Some(0));
            return self.input.send(0, launch.message(OPEN));
        }
        let mut out = self.tab_request();
        out.extend(launch.message(0));
        self.input.send(0, out)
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
            return self.input.send(0, out) && wait.is_some();
        }
        let mut out = self.tab_request();
        if self.input.remote
            && let TabAction::Close(id) | TabAction::CloseSingle(id) = action
        {
            self.requested_close.set(Some(id));
        }
        action.encode(&mut out);
        self.input.send(self.epoch.get(), out)
    }

    pub fn set_focused(&self, focused: bool) {
        self.input
            .send(self.epoch.get(), vec![FOCUS, u8::from(focused)]);
    }

    /// The unsplit area, for sizing new tabs and layouts while detached. Summing
    /// individual PTYs would accumulate their rounding, minimums and padding.
    pub fn viewport(&mut self, pane: PaneId, grid: (u16, u16)) {
        if self.viewport.get() != Some((pane, grid)) {
            let mut out = vec![VIEWPORT];
            wire::number(&mut out, pane);
            out.extend(grid.0.to_le_bytes());
            out.extend(grid.1.to_le_bytes());
            if self.input.send(self.epoch.get(), out) {
                self.viewport.set(Some((pane, grid)));
            }
        }
    }

    pub fn configure(&self, dark: bool, scheme: ColorScheme) {
        if self.input.remote {
            return;
        }
        self.input.send(
            0,
            vec![
                CONFIG,
                u8::from(dark),
                u8::from(scheme == ColorScheme::Dark),
            ],
        );
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.input.close();
    }
}

fn read_updates(launch: Launch, input: &Arc<Outbox>, updates: &Arc<Events>) -> io::Result<()> {
    if let Some(remote) = launch.remote {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        return crate::remote::view::run(remote, launch.grid.unwrap_or((80, 24)), input, updates);
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        return Err(io::Error::other(format!(
            "cannot connect to {} on this platform",
            remote.alias()
        )));
    }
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
            while let Some(data) = output.next(0) {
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
        updates.publish(&mut frames, input, 0)?;
    }
    updates.emit(DisplayEvent::Closed)
}

impl Events {
    pub(crate) fn publish(
        &self,
        frames: &mut frame::Receiver,
        input: &Arc<Outbox>,
        epoch: u64,
    ) -> io::Result<()> {
        if frames.changed {
            let layout = &frames.layout;
            let panes = layout
                .panes
                .iter()
                .map(|(&id, mirror)| {
                    (
                        id,
                        RemotePane {
                            id,
                            epoch,
                            mirror: mirror.clone(),
                            input: Arc::clone(input),
                        },
                    )
                })
                .collect();
            self.emit(DisplayEvent::Layout(View {
                session: layout.session,
                active: layout.active,
                tabs: layout.tabs.clone(),
                panes,
                confirm_close: frames.confirm_close.take(),
                raise: frames.raise,
                tab_target: frames.tab_target,
                tab_controls: frames.controls,
            }))?;
        }
        for (id, text) in frames.typing.drain(..) {
            self.emit(DisplayEvent::Type(id, text))?;
        }
        if let Some(error) = frames.error.take() {
            self.emit(DisplayEvent::Error(error))?;
        }
        self.notify();
        Ok(())
    }
}

/// A live, addressable terminal. Writes always target this ID, never a mutable index.
pub struct RemotePane {
    id: PaneId,
    epoch: u64,
    mirror: Mirror,
    input: Arc<Outbox>,
}

impl RemotePane {
    pub fn is_network(&self) -> bool {
        self.input.remote
    }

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
            self.input.error("Input exceeds 16 MiB; nothing was sent");
            return;
        }
        let mut buf = Vec::with_capacity(payload.len() + 5);
        buf.push(tag);
        wire::number(&mut buf, self.id);
        buf.extend(payload);
        self.input.send(self.epoch, buf);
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
        if self.input.remote {
            return;
        }
        let mut bytes = vec![selection, u8::from(data.is_some())];
        bytes.extend(data.unwrap_or_default());
        self.send(CLIPBOARD, &bytes);
    }

    pub fn font(&self, family: &str, size: f32) {
        if self.input.remote {
            return;
        }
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
