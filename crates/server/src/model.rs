//! The server is the sole writer of the layout. IDs never depend on a vector position.

use std::collections::BTreeMap;
use std::sync::mpsc::{Sender, SyncSender};
use std::time::{Duration, Instant};

use termy_engine::config::Side;
use termy_engine::{ColorScheme, Config};

use crate::command::{Kind, Open, Step, Target};
use crate::host::Signal;
use crate::layout::{self, Axis, Node, PaneId};
use crate::local::Mode;
use crate::output::{Failure, Result};
use crate::pane::Pane;

const MAX_PANES: usize = 256;
pub(crate) const MAX_REMOTE_PANES: usize = 16;
const MAX_PER_TAB: usize = 64;
const IDLE_GRACE: Duration = Duration::from_secs(10);

#[derive(Clone, Debug)]
pub struct Tab {
    pub id: u32,
    pub name: Option<String>,
    pub root: Node,
    pub focus: PaneId,
}

impl Tab {
    pub fn panes(&self) -> Vec<PaneId> {
        let mut ids = Vec::new();
        self.root.panes(&mut ids);
        ids
    }
}

pub struct Viewer {
    pub id: u32,
    pub remote_owner: Option<[u8; 16]>,
    pub focused: bool,
    pub notify: SyncSender<()>,
    pub dirty: bool,
    pub typing: Vec<(PaneId, String)>,
    pub controls: Option<crate::tabs::Controls>,
    pub error: Option<String>,
}

impl Viewer {
    pub fn remote(&self) -> bool {
        self.remote_owner.is_some()
    }

    pub fn wake(&self) {
        let _ = self.notify.try_send(());
    }
}

pub struct Session {
    pub id: u32,
    pub name: String,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub viewer: Option<Viewer>,
    pub grid: (u16, u16),
}

impl Session {
    fn pinned(&self) -> bool {
        self.viewer.as_ref().is_some_and(Viewer::remote)
    }

    pub fn changed(&mut self) {
        if let Some(viewer) = &mut self.viewer {
            viewer.dirty = true;
            viewer.wake();
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Place {
    pub session: usize,
    pub tab: usize,
    pub pane: PaneId,
}

pub struct World {
    pub sessions: Vec<Session>,
    pub panes: BTreeMap<PaneId, Pane>,
    pub active: u32,
    pub config: Config,
    appearance: Option<(bool, ColorScheme)>,
    next: u32,
    wake: Sender<Signal>,
    pub mode: Mode,
    pub clients: usize,
    pub idle_deadline: Option<Instant>,
}

impl World {
    pub fn new(wake: Sender<Signal>, mode: Mode, config: Config) -> Self {
        Self {
            sessions: Vec::new(),
            panes: BTreeMap::new(),
            active: 0,
            next: 1,
            wake,
            config,
            appearance: None,
            mode,
            clients: 0,
            idle_deadline: (mode == Mode::Automatic).then(|| Instant::now() + IDLE_GRACE),
        }
    }

    pub fn connected(&mut self) {
        self.clients += 1;
        if self.idle_deadline.take().is_some() {
            let _ = self.wake.send(Signal::IdleChanged);
        }
    }

    pub fn disconnected(&mut self, now: Instant) {
        self.clients -= 1;
        self.arm_if_idle(now);
    }

    fn arm_if_idle(&mut self, now: Instant) {
        if self.mode == Mode::Automatic && self.clients == 0 && self.sessions.is_empty() {
            self.idle_deadline = Some(now + IDLE_GRACE);
            let _ = self.wake.send(Signal::IdleChanged);
        }
    }

    pub fn allocate(&mut self) -> Result<u32> {
        let id = self.next;
        self.next = id
            .checked_add(1)
            .ok_or_else(|| Failure::new("limit", "server ID limit reached"))?;
        Ok(id)
    }

    pub fn session_index(&self, id: u32) -> Option<usize> {
        self.sessions.iter().position(|s| s.id == id)
    }

    pub fn viewing(&self, viewer: u32) -> Option<usize> {
        self.sessions
            .iter()
            .position(|s| s.viewer.as_ref().is_some_and(|v| v.id == viewer))
    }

    pub fn current(&self, session: usize) -> Place {
        let s = &self.sessions[session];
        Place {
            session,
            tab: s.active,
            pane: s.tabs[s.active].focus,
        }
    }

    pub fn configure(&mut self, appearance: Option<(bool, ColorScheme)>) {
        let (mut config, _) = Config::load();
        let appearance = appearance.or(self.appearance);
        if matches!(appearance, Some((false, _)))
            && let Some(light) = config.light_theme.take()
        {
            config.theme = light;
        }
        if self.appearance == appearance && config == self.config {
            return;
        }
        let old = std::mem::replace(&mut self.config, config);
        let config = &self.config;
        self.appearance = appearance;
        for p in self.panes.values() {
            p.process.with_terminal(|t| {
                if old.theme != config.theme {
                    t.set_palette(config.theme.terminal_palette());
                }
                if let Some((_, scheme)) = appearance {
                    t.set_color_scheme(scheme);
                }
                t.set_clipboard_policy(config.clipboard);
                t.set_security_policy(config.security);
                if config.terminal.utf8 != old.terminal.utf8 {
                    t.set_utf8(config.terminal.utf8);
                }
                t.set_default_cursor(config.cursor.shape, config.cursor.blink);
                if config.font != old.font {
                    t.set_font(&config.font.family, config.font.size);
                }
                if config.selection != old.selection {
                    t.set_word_separators(&config.selection.word_separators);
                }
            });
        }
        if old.scrollback != config.scrollback {
            for i in 0..self.sessions.len() {
                self.fit_history(i);
            }
        }
    }

    fn fit_history(&mut self, index: usize) {
        let session = &self.sessions[index];
        let selected = session.tabs[session.active].id;
        let history = self.config.scrollback;
        let away = history
            .inactive_tab_lines
            .unwrap_or(history.lines)
            .min(history.lines);
        for pane in self.panes.values_mut().filter(|p| p.session == session.id) {
            let lines = if pane.tab == selected {
                history.lines
            } else {
                away
            };
            pane.history_limit(lines);
        }
        if let Some(viewer) = &session.viewer {
            viewer.wake();
        }
    }

    pub fn find(&self, target: Option<Target>, caller: Option<PaneId>) -> Result<Place> {
        let target = target.or_else(|| {
            caller.map(|id| Target {
                kind: Kind::Pane,
                id,
            })
        });
        let Some(Target { kind, id }) = target else {
            return self
                .session_index(self.active)
                .map(|i| self.current(i))
                .ok_or_else(|| {
                    Failure::missing("no sessions; open Termy or run termy ctl session new")
                });
        };
        let missing =
            || Failure::missing(format!("no such {}: {}{id}", kind.name(), kind.prefix()));
        match kind {
            Kind::Session => self
                .session_index(id)
                .map(|i| self.current(i))
                .ok_or_else(missing),
            Kind::Tab => self
                .sessions
                .iter()
                .enumerate()
                .find_map(|(session, s)| {
                    let tab = s.tabs.iter().position(|t| t.id == id)?;
                    Some(Place {
                        session,
                        tab,
                        pane: s.tabs[tab].focus,
                    })
                })
                .ok_or_else(missing),
            Kind::Pane => {
                let p = self.panes.get(&id).ok_or_else(missing)?;
                let session = self.session_index(p.session).ok_or_else(missing)?;
                let tab = self.sessions[session]
                    .tabs
                    .iter()
                    .position(|t| t.id == p.tab)
                    .ok_or_else(missing)?;
                Ok(Place {
                    session,
                    tab,
                    pane: id,
                })
            }
        }
    }

    pub fn create(&mut self, kind: Kind, base: Option<Place>, mut open: Open) -> Result<Place> {
        if self.panes.len() >= MAX_PANES {
            return Err(Failure::new("limit", "server pane limit reached"));
        }
        let (session, tab, size) = if kind == Kind::Session {
            let grid = open
                .grid
                .or_else(|| base.map(|at| self.sessions[at.session].grid));
            (self.allocate()?, self.allocate()?, grid.unwrap_or((80, 24)))
        } else {
            let at = base.ok_or_else(|| Failure::missing("no current session"))?;
            let s = &self.sessions[at.session];
            if s.pinned()
                && self.panes.values().filter(|p| p.session == s.id).count() >= MAX_REMOTE_PANES
            {
                return Err(Failure::new("limit", "remote window pane limit reached"));
            }
            let t = &s.tabs[at.tab];
            if kind == Kind::Pane && t.panes().len() >= MAX_PER_TAB {
                return Err(Failure::new("limit", "tab pane limit reached"));
            }
            let pane = &self.panes[&at.pane];
            if open.cwd.is_none() {
                open.cwd = pane.directory().filter(|path| path.is_dir());
            }
            let size = s.grid;
            let (session, tab) = (s.id, t.id);
            (
                session,
                if kind == Kind::Tab {
                    self.allocate()?
                } else {
                    tab
                },
                size,
            )
        };
        let id = self.allocate()?;
        let initial = if let (Kind::Pane, Some(at)) = (kind, base) {
            let (cols, rows) = self.panes[&at.pane].grid;
            let share = |n: u16| {
                let room = n.saturating_sub(1).max(2);
                ((f32::from(room) * f32::from(open.percent) / 100.).round() as u16)
                    .clamp(1, room - 1)
            };
            match open.side {
                Side::Left | Side::Right => (share(cols), rows),
                Side::Up | Side::Down => (cols, share(rows)),
            }
        } else {
            size
        };
        let mut config = self.config.clone();
        if let Some((program, args)) = open.command.split_first() {
            config.shell.program = Some(program.clone());
            config.shell.args = args.to_vec();
            config.shell.integration = false;
            if let Some(path) = open.search_path.take() {
                config.shell.env.insert(0, ("PATH".to_owned(), path));
            }
        }
        let scheme = self.appearance.map(|(_, scheme)| scheme);
        let pane = Pane::spawn(
            (session, tab, id),
            &open,
            initial,
            &config,
            scheme,
            self.wake.clone(),
        )?;
        self.panes.insert(id, pane);
        let mut new_tab = Tab {
            id: tab,
            name: None,
            root: Node::Pane(id),
            focus: id,
        };
        let place = match kind {
            Kind::Session => {
                self.sessions.push(Session {
                    id: session,
                    name: open.name.unwrap_or_else(|| format!("session-{session}")),
                    tabs: vec![new_tab],
                    active: 0,
                    viewer: None,
                    grid: size,
                });
                let _ = self.wake.send(Signal::Sessions(self.sessions.len()));
                self.current(self.sessions.len() - 1)
            }
            Kind::Tab => {
                let at = base.expect("tab creation checked the session");
                new_tab.name = open.name;
                let s = &mut self.sessions[at.session];
                let pos = at.tab + 1;
                s.tabs.insert(pos, new_tab);
                if pos <= s.active {
                    s.active += 1;
                }
                s.changed();
                Place {
                    session: at.session,
                    tab: pos,
                    pane: id,
                }
            }
            Kind::Pane => {
                let at = base.expect("split checked the target pane");
                let s = &mut self.sessions[at.session];
                let axis = match open.side {
                    Side::Left | Side::Right => Axis::Row,
                    Side::Up | Side::Down => Axis::Column,
                };
                let before = matches!(open.side, Side::Left | Side::Up);
                s.tabs[at.tab].root.divide(
                    at.pane,
                    id,
                    axis,
                    f32::from(open.percent) / 100.0,
                    before,
                );
                self.fit(at);
                Place { pane: id, ..at }
            }
        };
        if !open.select && kind != Kind::Session {
            self.fit_history(place.session);
        }
        Ok(place)
    }

    pub fn step(&self, kind: Kind, at: Place, step: Step) -> Result<Place> {
        let next = |index: usize, len: usize| match step {
            Step::Next => (index + 1) % len,
            Step::Previous => (index + len - 1) % len,
            _ => index,
        };
        let s = &self.sessions[at.session];
        let t = &s.tabs[at.tab];
        Ok(match kind {
            Kind::Session => self.current(next(at.session, self.sessions.len())),
            Kind::Tab => {
                let tab = next(at.tab, s.tabs.len());
                Place {
                    tab,
                    pane: s.tabs[tab].focus,
                    ..at
                }
            }
            Kind::Pane => {
                let pane = match step {
                    Step::Toward(side) => {
                        let mut rects = Vec::new();
                        t.root
                            .lay_out([0., 0., 4096., 4096.], &mut rects, &mut Vec::new());
                        layout::neighbor(&rects, at.pane, side)
                            .ok_or_else(|| Failure::missing("no pane in that direction"))?
                    }
                    Step::Exact => at.pane,
                    _ => {
                        let ids = t.panes();
                        let i = ids
                            .iter()
                            .position(|&p| p == at.pane)
                            .expect("pane in its tab");
                        ids[next(i, ids.len())]
                    }
                };
                Place { pane, ..at }
            }
        })
    }

    pub fn select(&mut self, to: Place, from: Option<usize>) {
        let attached = |&i: &usize| self.sessions[i].viewer.is_some();
        if let Some(from) = from
            .filter(attached)
            .or_else(|| self.session_index(self.active).filter(attached))
            && from != to.session
            && !self.sessions[from].pinned()
            && !self.sessions[to.session].pinned()
        {
            let original = self.detach(from);
            let other = self.detach(to.session);
            self.sessions[from].viewer = other;
            self.sessions[from].changed();
            self.sessions[to.session].viewer = original;
        }
        let session = &mut self.sessions[to.session];
        self.active = session.id;
        session.active = to.tab;
        session.tabs[to.tab].focus = to.pane;
        session.changed();
        self.fit_history(to.session);
    }

    pub fn finish_job(&mut self, id: PaneId) {
        if let Some(caller) = self.panes.get_mut(&id).and_then(|p| p.return_to.take())
            && let Some(active) = self.session_index(self.active)
            && self.current(active).pane == id
            && let Ok(to) = self.find(None, Some(caller))
        {
            self.select(to, Some(active));
        }
    }

    pub fn detach(&mut self, index: usize) -> Option<Viewer> {
        let s = &mut self.sessions[index];
        let viewer = s.viewer.take();
        if viewer.as_ref().is_some_and(|v| v.focused) {
            let old = &self.panes[&s.tabs[s.active].focus];
            let mut report = Vec::new();
            old.process.with_terminal(|t| {
                termy_engine::encode_focus(false, &t.input_modes(), &mut report)
            });
            let _ = old.write(&report);
        }
        for p in self.panes.values().filter(|p| p.session == s.id) {
            p.process.with_terminal(|t| {
                p.changes.lock().expect("change buffer").stop();
                p.unattended(t);
            });
        }
        viewer
    }

    pub fn resize(&mut self, at: Place, axis: Option<Axis>, percent: u8) -> Result<()> {
        let t = &mut self.sessions[at.session].tabs[at.tab];
        if t.root.set_share(at.pane, axis, f32::from(percent) / 100.) != Some(true) {
            return Err(Failure::invalid("pane has no split along that axis"));
        }
        self.fit(at);
        Ok(())
    }

    fn fit(&mut self, at: Place) {
        let s = &mut self.sessions[at.session];
        if s.viewer.is_none() || s.active != at.tab {
            let mut rects = Vec::new();
            let area = [0., 0., f32::from(s.grid.0), f32::from(s.grid.1)];
            s.tabs[at.tab]
                .root
                .lay_out(area, &mut rects, &mut Vec::new());
            for (id, [_, _, width, height]) in rects {
                let pane = self.panes.get_mut(&id).expect("pane in split");
                let _ = pane.resize(width.max(1.) as u16, height.max(1.) as u16, 0, 0);
            }
        }
        s.changed();
    }

    pub fn close(&mut self, kind: Kind, at: Place) {
        let session = &mut self.sessions[at.session];
        let tab = &mut session.tabs[at.tab];
        if kind == Kind::Pane && tab.root != Node::Pane(at.pane) {
            tab.root.remove(at.pane);
            if tab.focus == at.pane {
                tab.focus = tab.panes()[0];
            }
            self.panes.remove(&at.pane);
            self.fit(at);
        } else if kind != Kind::Session && session.tabs.len() > 1 {
            for id in session.tabs.remove(at.tab).panes() {
                self.panes.remove(&id);
            }
            if session.active > at.tab || session.active == session.tabs.len() {
                session.active -= 1;
            }
            session.changed();
            self.fit_history(at.session);
        } else {
            let removed = self.sessions.remove(at.session);
            let _ = self.wake.send(Signal::Sessions(self.sessions.len()));
            self.panes.retain(|_, p| p.session != removed.id);
            let next = self.sessions.iter().rposition(|s| s.viewer.is_none());
            if kind == Kind::Session
                && !removed.pinned()
                && let Some(viewer) = removed.viewer
                && let Some(index) = next
            {
                self.detach(index);
                self.sessions[index].viewer = Some(viewer);
                self.sessions[index].changed();
                if self.active == removed.id {
                    self.active = self.sessions[index].id;
                }
            }
            if self.active == removed.id {
                self.active = self
                    .sessions
                    .iter()
                    .rev()
                    .find(|s| s.viewer.is_some())
                    .or_else(|| self.sessions.last())
                    .map_or(0, |s| s.id);
            }
            self.arm_if_idle(Instant::now());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn an_automatic_host_waits_for_ten_continuously_empty_seconds() {
        let (wake, signals) = mpsc::channel();
        let grace = Duration::from_secs(10);
        let start = Instant::now();
        let mut world = World::new(wake, Mode::Automatic, Config::default());
        let first = world.idle_deadline.unwrap();
        assert!((start + grace..=Instant::now() + grace).contains(&first));

        world.connected();
        assert!(matches!(signals.try_recv(), Ok(Signal::IdleChanged)));
        world.connected();
        world.disconnected(first);
        assert_eq!(world.idle_deadline, None);

        world.disconnected(first);
        assert!(matches!(signals.try_recv(), Ok(Signal::IdleChanged)));
        assert_eq!(world.idle_deadline, Some(first + grace));
        world.connected();
        assert_eq!(world.idle_deadline, None);
        let later = first + Duration::from_secs(9);
        world.disconnected(later);
        assert_eq!(world.idle_deadline, Some(later + grace));
    }

    #[test]
    fn explicit_start_never_arms_an_idle_deadline() {
        let (wake, _) = mpsc::channel();
        let mut world = World::new(wake, Mode::Persistent, Config::default());
        assert_eq!(world.idle_deadline, None);
        world.connected();
        world.disconnected(Instant::now());
        assert_eq!(world.idle_deadline, None);
    }

    #[cfg(unix)]
    #[test]
    fn pinned_windows_neither_swap_with_local_viewers_nor_follow_a_closed_session() {
        let (wake, _signals) = mpsc::channel();
        let mut world = World::new(wake, Mode::Persistent, Config::default());
        let mut create = || {
            world
                .create(
                    Kind::Session,
                    None,
                    Open {
                        command: vec!["/bin/cat".into()],
                        ..Open::default()
                    },
                )
                .unwrap()
        };
        let local = create();
        let pinned = create();
        let detached = create();
        for (at, id, remote) in [(local, 51, false), (pinned, 52, true)] {
            world.sessions[at.session].viewer = Some(Viewer {
                id,
                remote_owner: remote.then_some([1; 16]),
                focused: false,
                notify: mpsc::sync_channel(1).0,
                dirty: true,
                typing: Vec::new(),
                controls: None,
                error: None,
            });
        }
        world.select(pinned, Some(local.session));
        world.select(detached, Some(pinned.session));
        assert_eq!(world.viewing(51), Some(local.session));
        assert_eq!(world.viewing(52), Some(pinned.session));
        world.close(Kind::Session, pinned);
        assert_eq!(world.viewing(52), None);
        assert_eq!(world.viewing(51), Some(local.session));
    }

    #[cfg(unix)]
    #[test]
    fn the_last_detached_session_keeps_the_host_alive_without_clients() {
        use crate::command::Open;

        let (wake, _signals) = mpsc::channel();
        let mut world = World::new(wake, Mode::Automatic, Config::default());
        world.connected();
        let open = Open {
            command: vec!["/bin/cat".into()],
            ..Open::default()
        };
        let at = world.create(Kind::Session, None, open).unwrap();
        world.disconnected(Instant::now());
        assert_eq!(world.idle_deadline, None);
        world.close(Kind::Session, at);
        assert!(world.idle_deadline.is_some());
    }
}
