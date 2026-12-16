//! The listener and each connection block independently. The world lock orders control
//! requests with child exits; no socket IO runs under it.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};
use std::thread;
use std::time::Instant;

use termy_engine::{Case, Config, Direction, Point, Query, Terminal};

use crate::command::{INPUT_LIMIT, Kind, Op, Request};
use crate::input::Stroke;
use crate::layout::PaneId;
use crate::local::{self, Listener, Mode, Stream};
use crate::logs::{self, Event};
use crate::model::{Place, World};
use crate::output::{Failure, Output, Reply, Result, capture, exit_code, quote};
use crate::{cli, desktop, tabs, wire};

pub enum Signal {
    Output(PaneId),
    Sessions(usize),
    IdleChanged,
    Shutdown(Stream, bool),
    Failed(io::Error),
}

pub enum Shutdown {
    IfEmpty,
    Confirmed,
}

struct ScreenWait {
    query: Query,
    overlap: u64,
    first_unchecked: [Option<u64>; 2],
}

impl ScreenWait {
    fn new(text: &str) -> Result<Self> {
        let query =
            Query::new(text, Case::Sensitive).ok_or_else(|| Failure::invalid("empty query"))?;
        Ok(Self {
            query,
            overlap: (text.len() - 1) as u64,
            first_unchecked: [None; 2],
        })
    }

    fn matched(&mut self, t: &Terminal) -> bool {
        let top = t.viewport_line(0);
        let next = &mut self.first_unchecked[usize::from(t.is_alt_screen())];
        let first = next.unwrap_or(top).min(top);
        *next = Some(first.max(top.saturating_sub(self.overlap)));
        let from = first.checked_sub(1).map(|line| Point {
            line,
            col: u16::MAX,
        });
        t.search(&self.query, from, Direction::Forward).is_some()
    }
}

pub struct Server {
    world: Mutex<World>,
    changed: Condvar,
    signals: mpsc::Sender<Signal>,
    stopping: AtomicBool,
    #[cfg(target_os = "linux")]
    pub sharing: Mutex<crate::remote::sharing::Connector>,
}

struct Connection(Arc<Server>);

impl Drop for Connection {
    fn drop(&mut self) {
        self.0.world().disconnected(Instant::now());
    }
}

pub fn serve(mode: Mode) -> io::Result<()> {
    let (listener, guard) = Listener::bind()?;
    local::report_bound()?;
    let _ = logs::record(Event::Started(mode));
    let (signals, receive) = mpsc::channel();
    let server = Arc::new(Server {
        world: Mutex::new(World::new(signals.clone(), mode, Config::load().0)),
        changed: Condvar::new(),
        signals,
        stopping: AtomicBool::new(false),
        #[cfg(target_os = "linux")]
        sharing: Mutex::default(),
    });
    let incoming = Arc::clone(&server);
    let listener = thread::Builder::new()
        .name("termy-listen".into())
        .spawn(move || {
            if let Err(e) = incoming.listen(listener) {
                let _ = incoming.signals.send(Signal::Failed(e));
            }
        })?;
    let mut reply = None;
    let mut error = None;
    let mut deadline = server.world().idle_deadline;
    loop {
        let signal = match deadline {
            Some(end) => receive
                .recv_timeout(end.saturating_duration_since(Instant::now()))
                .unwrap_or(Signal::IdleChanged),
            None => receive.recv().expect("server holds a sender"),
        };
        match signal {
            Signal::Output(id) => server.output(id),
            Signal::Sessions(count) => {
                let _ = logs::record(Event::Sessions(count));
            }
            Signal::IdleChanged => {
                let world = server.world();
                deadline = world.idle_deadline;
                if deadline.is_some_and(|end| end <= Instant::now()) {
                    server.stopping.store(true, Ordering::Release);
                    break;
                }
            }
            Signal::Shutdown(socket, json) => {
                reply = Some((socket, json));
                break;
            }
            Signal::Failed(e) => {
                error = Some(e);
                break;
            }
        }
    }
    server.stopping.store(true, Ordering::Release);
    #[cfg(target_os = "linux")]
    server.unshare();
    if error.is_some() || local::wake_listener(&guard).is_ok() {
        let _ = listener.join();
    }
    {
        let mut world = server.world();
        world.sessions.clear();
        world.panes.clear();
        server.changed.notify_all();
    }
    #[cfg(unix)]
    if !termy_engine::pty::wait_for_reapers(std::time::Duration::from_secs(5)) {
        error = Some(io::Error::other("timed out waiting for PTY cleanup"));
    }
    let _ = logs::record(if error.is_some() {
        Event::Failed
    } else if reply.is_some() {
        Event::Stopped
    } else {
        Event::Idle
    });
    #[cfg(unix)]
    drop(guard);
    #[cfg(windows)]
    let () = guard;
    if let Some((mut socket, json)) = reply {
        let status = error.as_ref().map_or_else(
            || Ok(Output::done()),
            |e| Err(Failure::new("shutdown_failed", e.to_string())),
        );
        cli::respond(&mut socket, Reply::render(status, json))?;
    }
    error.map_or(Ok(()), Err)
}

impl Server {
    pub fn world(&self) -> MutexGuard<'_, World> {
        self.world.lock().expect("session registry")
    }

    pub fn close(&self, world: &mut World, kind: Kind, at: Place) {
        world.close(kind, at);
        self.changed.notify_all();
    }

    fn listen(self: &Arc<Self>, mut listener: Listener) -> io::Result<()> {
        while !self.stopping() {
            let socket = match listener.accept() {
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::Interrupted | io::ErrorKind::ConnectionAborted
                    ) =>
                {
                    continue;
                }
                Err(e) if local::resource_limit(&e) => {
                    thread::sleep(std::time::Duration::from_millis(100));
                    continue;
                }
                other => other?,
            };
            if Arc::strong_count(self) >= 128 {
                continue;
            }
            let mut world = self.world();
            if self.stopping() {
                drop(world);
                drop(listener);
                return Ok(());
            }
            world.connected();
            drop(world);
            let client = Connection(Arc::clone(self));
            let _ = thread::Builder::new()
                .name("termy-client".into())
                .spawn(move || {
                    let _ = client.0.connection(socket);
                });
        }
        Ok(())
    }

    fn connection(self: &Arc<Self>, mut socket: Stream) -> io::Result<()> {
        local::accept(&mut socket)?;
        let mut buf = Vec::new();
        wire::receive(&mut socket, &mut buf, wire::REQUEST_LIMIT)?;
        let mut request = wire::Reader(&buf);
        match request.byte()? {
            wire::CONTROL => cli::handle(socket, request, self),
            wire::ATTACH => desktop::serve(socket, request, self),
            wire::NEW_TAB => tabs::forward(socket, self),
            #[cfg(target_os = "linux")]
            op @ (wire::SHARE | wire::UNSHARE) => {
                let json = request.byte()? != 0;
                let policy = if op == wire::SHARE && !request.0.is_empty() {
                    Some(request.text()?)
                } else {
                    None
                };
                request.end()?;
                let result = if op == wire::SHARE {
                    self.share(policy)
                } else {
                    self.unshare();
                    Ok(Output::done())
                };
                cli::respond(&mut socket, Reply::render(result, json))
            }
            op @ (wire::SERVER_STATUS | wire::STOP_IF_EMPTY) => {
                let json = request.byte()? != 0;
                request.end()?;
                if op == wire::STOP_IF_EMPTY {
                    return self.shutdown(socket, json, Shutdown::IfEmpty);
                }
                #[cfg(target_os = "linux")]
                let status = self.local_status();
                #[cfg(not(target_os = "linux"))]
                let status = Output::server_status(Some(&self.world()), None);
                cli::respond(&mut socket, Reply::render(Ok(status), json))
            }
            _ => Err(wire::invalid()),
        }
    }

    pub fn stopping(&self) -> bool {
        self.stopping.load(Ordering::Acquire)
    }

    pub fn shutdown(&self, mut socket: Stream, json: bool, policy: Shutdown) -> io::Result<()> {
        let world = self.world();
        if matches!(policy, Shutdown::IfEmpty) && !world.sessions.is_empty() {
            let count = world.sessions.len();
            drop(world);
            let sessions = if count == 1 { "session" } else { "sessions" };
            let warning = Failure::new(
                "confirmation_required",
                format!(
                    "refusing to stop: {count} {sessions} would end, including detached ones. Save your work, then run termy server stop --yes to end all sessions"
                ),
            );
            return cli::respond(&mut socket, Reply::render(Err(warning), json));
        }
        self.stopping.store(true, Ordering::Release);
        drop(world);
        self.signals
            .send(Signal::Shutdown(socket, json))
            .map_err(|_| io::ErrorKind::BrokenPipe.into())
    }

    pub fn cancel(&self, cancelled: &AtomicBool) {
        let _world = self.world();
        cancelled.store(true, Ordering::Relaxed);
        self.changed.notify_all();
    }

    #[cfg(target_os = "linux")]
    pub fn sharing_stopped(&self) {
        let mut world = self.world();
        for index in 0..world.sessions.len() {
            if world.sessions[index]
                .viewer
                .as_ref()
                .is_some_and(|v| v.remote())
            {
                world.detach(index);
            }
        }
        world.disconnected(Instant::now());
        self.changed.notify_all();
    }

    fn output(&self, id: PaneId) {
        let mut world = self.world();
        let Some(pane) = world.panes.get(&id) else {
            return;
        };
        let viewer = world
            .session_index(pane.session)
            .and_then(|i| world.sessions[i].viewer.as_ref());
        pane.process.with_terminal(|t| {
            if viewer.is_none_or(|v| v.remote()) {
                pane.unattended(t);
            }
            if !viewer.is_some_and(|v| v.remote()) {
                t.clear_damage();
            }
        });
        let exited = !pane.process.is_alive();
        if exited && !pane.keep && pane.readers == 0 {
            if let Ok(at) = world.find(None, Some(id)) {
                world.close(Kind::Pane, at);
            }
        } else {
            if let Some(viewer) = viewer {
                viewer.wake();
            }
            if exited {
                world.finish_job(id);
            }
        }
        self.changed.notify_all();
    }

    pub fn execute(
        &self,
        request: Request,
        stdin: &[u8],
        cancelled: &AtomicBool,
        valid_until: Option<Instant>,
    ) -> Result<Output> {
        let Request {
            source, target, op, ..
        } = request;
        if !stdin.is_empty() && !matches!(op, Op::Send { text: None, .. }) {
            return Err(Failure::invalid("unexpected standard input"));
        }
        let mut world = self.world();
        if valid_until.is_some_and(|end| Instant::now() >= end || cancelled.load(Ordering::Acquire))
        {
            return Err(Failure::new(
                "server_unavailable",
                "remote authorization expired",
            ));
        }
        if self.stopping() {
            return Err(Failure::new(
                "server_unavailable",
                "server is shutting down",
            ));
        }
        let place = || world.find(target, source);
        match op {
            Op::Start | Op::Status => Ok(Output::status(true)),
            Op::Shutdown => Ok(Output::done()),
            Op::List(None) => Ok(world.sessions_output(true)),
            Op::List(Some(Kind::Session)) => Ok(world.sessions_output(false)),
            Op::List(Some(kind)) => {
                let at = place()?;
                let s = &world.sessions[at.session];
                if kind == Kind::Tab {
                    Ok(world.tabs_output(s.id, &s.tabs, s.active, false))
                } else {
                    Ok(world.panes_output(&s.tabs[at.tab], ""))
                }
            }
            Op::Whoami => {
                let at = place()?;
                let mut out = world.identity(at, Kind::Pane);
                let s = &world.sessions[at.session];
                out.plain = format!("s{} t{} p{}", s.id, s.tabs[at.tab].id, at.pane);
                Ok(out)
            }
            Op::Create(kind, open) => {
                let base = if kind == Kind::Session && world.sessions.is_empty() {
                    None
                } else {
                    Some(place()?)
                };
                let wait = open.wait;
                let select = open.select || world.active == 0;
                let return_to = source.filter(|_| select && open.keep);
                let from = world.find(None, source).ok().map(|p| p.session);
                let result_kind = if open.keep { Kind::Pane } else { kind };
                if world.sessions.iter().all(|s| s.viewer.is_none()) {
                    world.configure(None);
                }
                let at = world.create(kind, base, open)?;
                world
                    .panes
                    .get_mut(&at.pane)
                    .expect("created pane")
                    .return_to = return_to;
                if select {
                    world.select(at, from);
                }
                let mut result = world.identity(at, result_kind);
                if wait {
                    loop {
                        if cancelled.load(Ordering::Relaxed) {
                            return Err(Failure::new("cancelled", "client disconnected"));
                        }
                        let pane = world
                            .panes
                            .get(&at.pane)
                            .ok_or_else(|| Failure::missing("pane closed while waiting"))?;
                        if let Some(exit) = pane.process.exit_status() {
                            world.finish_job(at.pane);
                            let code = exit_code(exit);
                            result.exit = u8::try_from(code).unwrap_or(1);
                            result.json.pop();
                            result.json.push_str(&format!(r#","exit_code":{code}}}"#));
                            break;
                        }
                        world = self.changed.wait(world).expect("session registry");
                    }
                }
                Ok(result)
            }
            Op::Switch(kind, step) => {
                let at = world.step(kind, place()?, step)?;
                let from = world.find(None, source).ok().map(|p| p.session);
                world.select(at, from);
                Ok(world.identity(at, kind))
            }
            Op::Rename(kind, name) => {
                let at = place()?;
                let s = &mut world.sessions[at.session];
                if kind == Kind::Session {
                    s.name = name;
                } else {
                    s.tabs[at.tab].name = Some(name);
                }
                s.changed();
                Ok(world.identity(at, kind))
            }
            Op::Close(kind) => {
                let at = place()?;
                let result = world.identity(at, kind);
                self.close(&mut world, kind, at);
                Ok(result)
            }
            Op::Resize(axis, percent) => {
                let at = place()?;
                world.resize(at, axis, percent)?;
                Ok(world.identity(at, Kind::Pane))
            }
            Op::Send { text, enter } => {
                let at = place()?;
                let pane = &world.panes[&at.pane];
                let mut bytes = text.map_or_else(|| stdin.to_vec(), String::into_bytes);
                if bytes.len() > INPUT_LIMIT {
                    return Err(Failure::invalid("input exceeds 1 MiB"));
                }
                if enter {
                    pane.process
                        .with_terminal(|t| Stroke::ENTER.encode(t, &mut bytes));
                }
                pane.write(&bytes)?;
                Ok(world.identity(at, Kind::Pane))
            }
            Op::Key(keys) => {
                let at = place()?;
                let pane = &world.panes[&at.pane];
                let mut bytes = Vec::new();
                pane.process.with_terminal(|t| {
                    for key in keys {
                        let start = bytes.len();
                        key.encode(t, &mut bytes);
                        if start == bytes.len() {
                            return Err(Failure::invalid(
                                "key is unavailable in this pane's keyboard mode",
                            ));
                        }
                        if bytes.len() > INPUT_LIMIT {
                            return Err(Failure::invalid("keys expand to more than 1 MiB"));
                        }
                    }
                    Ok(())
                })?;
                pane.write(&bytes)?;
                Ok(world.identity(at, Kind::Pane))
            }
            Op::Capture(history) => {
                let id = place()?.pane;
                let (text, cols, rows, cursor, alt) = world.panes[&id].process.with_terminal(|t| {
                    (
                        capture(t, history),
                        t.cols(),
                        t.rows(),
                        t.cursor(),
                        t.is_alt_screen(),
                    )
                });
                drop(world);
                let text = text?;
                let json = format!(
                    r#"{{"pane":"p{id}","cols":{cols},"rows":{rows},"cursor":{{"row":{},"col":{}}},"alternate_screen":{alt},"text":{}}}"#,
                    cursor.y,
                    cursor.x,
                    quote(&text)
                );
                Ok(Output::new(text, json))
            }
            Op::Wait(text, timeout) => {
                let id = place()?.pane;
                let mut wait = ScreenWait::new(&text)?;
                let deadline = Instant::now() + timeout;
                world.panes.get_mut(&id).expect("resolved pane").readers += 1;
                let result = loop {
                    if cancelled.load(Ordering::Relaxed) {
                        break Err(Failure::new("cancelled", "client disconnected"));
                    }
                    let Some(pane) = world.panes.get(&id) else {
                        break Err(Failure::missing("pane closed while waiting"));
                    };
                    let alive = pane.process.is_alive();
                    if pane.process.with_terminal(|t| wait.matched(t)) {
                        break Ok(Output::new(
                            "matched",
                            format!(r#"{{"pane":"p{id}","matched":true}}"#),
                        ));
                    }
                    if !alive {
                        break Err(Failure::new("exited", "pane exited before text appeared"));
                    }
                    let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                        break Err(Failure::new("timeout", "timed out waiting for text"));
                    };
                    (world, _) = self
                        .changed
                        .wait_timeout(world, left)
                        .expect("session registry");
                };
                if let Some(pane) = world.panes.get_mut(&id) {
                    pane.readers -= 1;
                    if pane.readers == 0 && !pane.process.is_alive() && !pane.keep {
                        let at = world.find(None, Some(id))?;
                        world.close(Kind::Pane, at);
                    }
                }
                result
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use termy_engine::TerminalOptions;

    fn screen() -> Terminal {
        Terminal::new(TerminalOptions {
            cols: 5,
            rows: 2,
            ..Default::default()
        })
    }

    #[test]
    fn leaving_an_alternate_screen_does_not_match_preexisting_scrollback() {
        let mut t = screen();
        t.feed(b"old\r\none\r\ntwo\r\n\x1b[?1049h");
        let mut wait = ScreenWait::new("old").unwrap();
        assert!(!wait.matched(&t));
        t.feed(b"\x1b[?1049l");
        assert!(!wait.matched(&t));
        t.feed(b"old");
        assert!(wait.matched(&t));
    }

    #[test]
    fn waits_follow_wrapped_output_across_wakes_and_scrolled_off_rows() {
        let mut t = screen();
        let mut wait = ScreenWait::new("start-middle-finish").unwrap();
        t.feed(b"start-");
        assert!(!wait.matched(&t));
        t.feed(b"middle-");
        assert!(!wait.matched(&t));
        t.feed(b"finish\r\none\r\ntwo\r\n");
        assert!(wait.matched(&t));
    }
}
