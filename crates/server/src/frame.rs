//! A frame publishes a whole layout change together with all its new panes. The
//! first update for a pane is a checkpoint, later ones are ordered PTY and size deltas.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use termy_engine::Terminal;

use crate::effects;
use crate::layout::{Axis, Node, PaneId};
use crate::model::{Tab, World};
use crate::wire::{self, Reader};

const CLOSED: u8 = 0;
const FRAME: u8 = 1;
const FAILED: u8 = 2;
const TAB_FRAME: u8 = 3;
/// A native tab window's frame: a tab frame and the tabs to open windows for.
const NATIVE_FRAME: u8 = 4;

fn node(buf: &mut Vec<u8>, tree: &Node) {
    match tree {
        Node::Pane(id) => {
            buf.push(0);
            wire::number(buf, *id);
        }
        Node::Split {
            axis,
            ratio,
            children,
        } => {
            buf.push(if *axis == Axis::Row { 1 } else { 2 });
            wire::number(buf, ratio.to_bits());
            for child in children.iter() {
                node(buf, child);
            }
        }
    }
}

fn read_node(
    reader: &mut Reader<'_>,
    ids: &mut BTreeSet<PaneId>,
    depth: usize,
) -> io::Result<Node> {
    if depth > 64 {
        return Err(wire::invalid());
    }
    let axis = match reader.byte()? {
        0 => {
            let id = reader.number()?;
            if !ids.insert(id) {
                return Err(wire::invalid());
            }
            return Ok(Node::Pane(id));
        }
        1 => Axis::Row,
        2 => Axis::Column,
        _ => return Err(wire::invalid()),
    };
    let ratio = f32::from_bits(reader.number()?);
    if !(0.0..1.0).contains(&ratio) {
        return Err(wire::invalid());
    }
    Ok(Node::Split {
        axis,
        ratio,
        children: Box::new([
            read_node(reader, ids, depth + 1)?,
            read_node(reader, ids, depth + 1)?,
        ]),
    })
}

#[derive(Default)]
pub struct Frame {
    header: Vec<u8>,
    buffers: Vec<Buffers>,
    count: usize,
}

#[derive(Default)]
struct Buffers {
    data: Vec<u8>,
    events: Vec<u8>,
}

impl Frame {
    pub fn prepare(&mut self, world: &mut World, viewer: u32) -> bool {
        let Some(index) = world.viewing(viewer) else {
            return false;
        };
        let session = &world.sessions[index];
        if session.native() && session.viewers.iter().any(|v| v.id == viewer && v.dirty) {
            world.open_windows(index, index);
        }
        let session = &mut world.sessions[index];
        let id = session.id;
        let at = session
            .viewers
            .iter()
            .position(|v| v.id == viewer)
            .expect("attached window");
        let view = &mut session.viewers[at];
        let pinned = match view.tab {
            Some(tab) => match session.tabs.iter().position(|t| t.id == tab) {
                Some(index) => Some(index),
                None => return false,
            },
            None => None,
        };
        self.count = 0;
        self.header.clear();
        let header = &mut self.header;
        if let Some(controls) = &mut view.controls
            && (view.dirty || controls.target.is_some() || !view.windows.is_empty())
        {
            header.push(if pinned.is_some() {
                NATIVE_FRAME
            } else {
                TAB_FRAME
            });
            wire::number(header, controls.target.take().unwrap_or(u32::MAX));
            let raise = u8::from(std::mem::take(&mut controls.raise));
            header.push(if std::mem::take(&mut controls.focus) {
                2
            } else {
                raise
            });
            let (tab, program) = controls.confirm.take().unwrap_or_default();
            wire::number(header, tab);
            wire::text(header, &program);
            if pinned.is_some() {
                wire::number(header, view.windows.len() as u32);
                for (session, tab) in view.windows.drain(..) {
                    wire::number(header, session);
                    wire::number(header, tab);
                }
            }
        } else {
            header.push(FRAME);
        }
        wire::text(header, view.error.take().as_deref().unwrap_or_default());
        wire::number(header, view.typing.len() as u32);
        for (id, text) in view.typing.drain(..) {
            wire::number(header, id);
            wire::text(header, &text);
        }
        let shown = match pinned {
            Some(tab) => tab..tab + 1,
            None => 0..session.tabs.len(),
        };
        if std::mem::take(&mut view.dirty) {
            wire::number(header, shown.len() as u32);
            wire::number(header, id);
            wire::number(header, pinned.map_or(session.active, |_| 0) as u32);
            for tab in &session.tabs[shown.clone()] {
                wire::number(header, tab.id);
                wire::text(header, tab.name.as_deref().unwrap_or_default());
                wire::number(header, tab.focus);
                node(header, &tab.root);
            }
        } else {
            wire::number(header, 0);
        }
        let shown = &session.tabs[shown];
        let mut cwd_changed = false;
        for (&id, pane) in &world.panes {
            if pane.session != session.id
                || !shown.iter().any(|t| t.id == pane.tab)
                || !pane.changes.lock().expect("change buffer").pending()
            {
                continue;
            }
            if self.buffers.len() == self.count {
                self.buffers.push(Buffers::default());
            }
            let buffers = &mut self.buffers[self.count];
            let full = pane.process.with_terminal(|t| {
                cwd_changed |= effects::take(t, &mut buffers.events);
                pane.changes
                    .lock()
                    .expect("change buffer")
                    .take(t, &mut buffers.data)
            });
            wire::number(header, id);
            header.push(u8::from(full));
            header.push(u8::from(!buffers.events.is_empty()));
            if full {
                let cwd = pane.cwd.as_ref().map(|path| path.to_string_lossy());
                wire::text(header, cwd.as_deref().unwrap_or_default());
            }
            self.count += 1;
        }
        if cwd_changed {
            world.workspace_changed(id);
        }
        true
    }

    pub fn send(&mut self, mut socket: impl Write) -> io::Result<()> {
        wire::send(&mut socket, &self.header)?;
        for buffers in &mut self.buffers[..self.count] {
            wire::send(&mut socket, &buffers.data)?;
            if !buffers.events.is_empty() {
                wire::send(&mut socket, &buffers.events)?;
            }
            if buffers.data.capacity() > wire::DELTA_LIMIT || buffers.events.capacity() > 64 << 10 {
                *buffers = Buffers::default();
            }
        }
        Ok(())
    }
}

pub fn closed(socket: impl Write) -> io::Result<()> {
    wire::send(socket, &[CLOSED])
}

pub fn failed(socket: impl Write, msg: &str) -> io::Result<()> {
    let mut bytes = vec![FAILED];
    wire::text(&mut bytes, msg);
    wire::send(socket, &bytes)
}

#[derive(Clone)]
pub struct Mirror {
    pub terminal: Arc<Mutex<Terminal>>,
    pub cwd: Option<PathBuf>,
}

#[derive(Default, Clone)]
pub struct Layout {
    pub session: u32,
    pub active: usize,
    pub tabs: Vec<Tab>,
    pub panes: BTreeMap<PaneId, Mirror>,
}

#[derive(Default)]
pub struct Receiver {
    pub layout: Layout,
    pub changed: bool,
    pub typing: Vec<(PaneId, String)>,
    pub error: Option<String>,
    pub controls: bool,
    pub tab_target: Option<PaneId>,
    pub raise: bool,
    /// Raising also activates the app and takes the keyboard.
    pub focus: bool,
    pub confirm_close: Option<(u32, String)>,
    /// The window is a native tab's, showing one tab.
    pub native: bool,
    /// Tabs, by session and tab ID, to open native tab windows for.
    pub windows: Vec<(u32, u32)>,
    header: Vec<u8>,
    data: Vec<u8>,
    events: Vec<u8>,
}

impl Receiver {
    pub fn read(&mut self, mut socket: impl Read) -> io::Result<bool> {
        wire::receive(&mut socket, &mut self.header, wire::REQUEST_LIMIT)?;
        let mut reader = Reader(&self.header);
        self.tab_target = None;
        self.raise = false;
        self.focus = false;
        match reader.byte()? {
            CLOSED => return Ok(false),
            FAILED => return Err(io::Error::other(reader.text()?.to_owned())),
            FRAME => {}
            tag @ (TAB_FRAME | NATIVE_FRAME) => {
                self.controls = true;
                let target = reader.number()?;
                self.tab_target = (target != u32::MAX).then_some(target);
                let raise = reader.byte()?;
                self.raise = raise != 0;
                self.focus = raise == 2;
                let tab = reader.number()?;
                let program = reader.text()?;
                self.confirm_close = (tab != 0).then(|| (tab, program.to_owned()));
                if tag == NATIVE_FRAME {
                    self.native = true;
                    for _ in 0..reader.number()? {
                        self.windows.push((reader.number()?, reader.number()?));
                    }
                }
            }
            _ => return Err(wire::invalid()),
        }
        let error = reader.text()?;
        self.error = (!error.is_empty()).then(|| error.to_owned());
        for _ in 0..reader.number()? {
            self.typing
                .push((reader.number()?, reader.text()?.to_owned()));
        }
        let count = reader.number()?;
        self.changed = count > 0 || self.tab_target.is_some();
        if count > 0 {
            self.layout.session = reader.number()?;
            self.layout.active = reader.number()? as usize;
            if self.layout.active >= count as usize {
                return Err(wire::invalid());
            }
            let mut ids = BTreeSet::new();
            self.layout.tabs.clear();
            for _ in 0..count {
                let id = reader.number()?;
                let label = reader.text()?;
                let name = (!label.is_empty()).then(|| label.to_owned());
                let focus = reader.number()?;
                let root = read_node(&mut reader, &mut ids, 0)?;
                let tab = Tab {
                    id,
                    name,
                    focus,
                    root,
                };
                if !tab.panes().contains(&focus) {
                    return Err(wire::invalid());
                }
                self.layout.tabs.push(tab);
            }
            self.layout.panes.retain(|id, _| ids.contains(id));
        }
        while !reader.0.is_empty() {
            let id = reader.number()?;
            let full = reader.byte()? != 0;
            let events = reader.byte()? != 0;
            let max = if full {
                wire::SNAPSHOT_LIMIT
            } else {
                wire::DELTA_LIMIT
            };
            wire::receive(&mut socket, &mut self.data, max)?;
            self.events.clear();
            if events {
                wire::receive(&mut socket, &mut self.events, wire::REPLY_LIMIT)?;
            }
            if full {
                let cwd = reader.text()?;
                let mut t = Terminal::decode_snapshot(&self.data).map_err(io::Error::other)?;
                t.set_mirror();
                if let Some(old) = self.layout.panes.get(&id) {
                    let mut old = old.terminal.lock().expect("display terminal");
                    preserve_view(&old, &mut t);
                    for event in old.drain_events() {
                        t.deliver_view_event(event);
                    }
                    effects::deliver(&mut t, &self.events)?;
                    *old = t;
                } else {
                    effects::deliver(&mut t, &self.events)?;
                    self.layout.panes.insert(
                        id,
                        Mirror {
                            terminal: Arc::new(Mutex::new(t)),
                            cwd: (!cwd.is_empty()).then(|| PathBuf::from(cwd)),
                        },
                    );
                }
                self.changed = true;
                if self.data.capacity() > wire::DELTA_LIMIT {
                    self.data = Vec::new();
                }
            } else {
                let mirror = self.layout.panes.get(&id).ok_or_else(wire::invalid)?;
                let mut t = mirror.terminal.lock().expect("display terminal");
                let pack = apply(&mut t, Reader(&self.data))?;
                effects::deliver(&mut t, &self.events)?;
                drop(t);
                if pack {
                    while mirror
                        .terminal
                        .lock()
                        .expect("display terminal")
                        .compact(1024)
                    {}
                }
            }
        }
        if self.changed
            && self
                .layout
                .tabs
                .iter()
                .flat_map(Tab::panes)
                .any(|id| !self.layout.panes.contains_key(&id))
        {
            return Err(wire::invalid());
        }
        Ok(true)
    }
}

fn preserve_view(old: &Terminal, next: &mut Terminal) {
    if old.is_alt_screen() != next.is_alt_screen() {
        return;
    }
    if old.display_offset() != 0 {
        next.scroll_to_line(old.viewport_line(0));
    }
    if old.cols() == next.cols()
        && let Some(selection) = old.selection()
        && let Some((start, end)) = selection.range()
        && next.lines().contains(&start.line)
        && next.lines().contains(&end.line)
    {
        next.select(start, selection.mode());
        next.select_to(end);
        if old.selection_text() != next.selection_text() {
            next.clear_selection();
        }
    }
}

fn apply(t: &mut Terminal, mut reader: Reader<'_>) -> io::Result<bool> {
    let mut pack = false;
    while !reader.0.is_empty() {
        match reader.number()? {
            wire::COMPACT => pack = true,
            wire::HISTORY => t.set_scrollback_lines(reader.number()? as usize),
            0 => {
                let size = reader.number()?;
                if size == 0 {
                    t.flush_sync();
                } else {
                    t.resize(size as u16, (size >> 16) as u16);
                }
            }
            n => t.feed(reader.take(n as usize)?),
        }
        t.take_output();
    }
    Ok(pack)
}
