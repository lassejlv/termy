use std::io::{self, Write};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use super::{HELLO_LIMIT, Request, frames};
use crate::desktop::{DisplayEvent, Events, Outbox, Remote};
use crate::remote::stream::{self, Grant};
use crate::remote::tailscale::{AUTH_WINDOW, Network};
use crate::remote::{ConnectError, Profile, connect, tls, unavailable};
use crate::wire::{self, Reader};

const FIRST_RETRY: Duration = Duration::from_millis(250);
const MAX_RETRY: Duration = Duration::from_secs(8);

struct Window<'a> {
    target: Remote,
    request: Request,
    input: &'a Arc<Outbox>,
    events: &'a Events,
    delay: Duration,
}

impl Window<'_> {
    fn attach(&mut self) -> io::Result<()> {
        let target = &self.target;
        if !Profile::load(&target.alias).is_ok_and(|p| p == target.profile) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Remote profile changed or was removed",
            ));
        }
        let (mut stream, peer, local) =
            connect(&target.profile, tls::VIEW).map_err(|e| match e {
                ConnectError::Unavailable(e) => io::Error::other(e.message),
                ConnectError::Refused(message) => {
                    io::Error::new(io::ErrorKind::PermissionDenied, message)
                }
            })?;
        let tcp = stream.sock.tcp.try_clone()?;
        let refresh = || {
            let deadline = Instant::now() + AUTH_WINDOW;
            let net = Network::read_by(deadline)?;
            let addr = tcp.peer_addr()?;
            let host = target.profile.resolve(&net)?;
            if net.local.node() != local
                || net.local.source_for(addr.ip())? != tcp.local_addr()?.ip()
                || host.address()? != addr.ip()
                || host.peer_identity(addr, deadline)? != peer
                || Profile::load(&target.alias)? != target.profile
            {
                return Err(unavailable("Tailscale connection or saved profile changed"));
            }
            Ok(deadline)
        };
        let epoch = self.input.begin(&tcp)?;
        let result = (|| {
            stream.sock.start_frame();
            let mut reply = Vec::new();
            wire::send(&mut stream, &self.request.encode())
                .and_then(|_| stream.flush())
                .and_then(|_| wire::receive(&mut stream, &mut reply, HELLO_LIMIT))
                .map_err(|e| match self.request {
                    Request::New(_) => io::Error::other(
                        "Connection lost while opening a session. Check ctl before retrying.",
                    ),
                    _ => e,
                })?;
            let at = self.request.accept(Reader(&reply))?;
            self.request = Request::Resume(at);
            let (mut reader, mut writer) = stream::split(stream.conn.into(), stream.sock)?;
            let grant = Grant::new(Instant::now(), &refresh);
            let mut frames = frames::Receiver::new(at.session);
            thread::scope(|scope| {
                let output = thread::Builder::new()
                    .name("termy-remote-input".into())
                    .spawn_scoped(scope, || {
                        while let Some(data) = self.input.next(epoch) {
                            if writer.send(&data, &grant).is_err() {
                                break;
                            }
                        }
                        self.input.pause(epoch);
                    })?;
                let result = (|| {
                    loop {
                        reader.receive(&mut reply, frames::FRAME_LIMIT)?;
                        grant.check().map_err(|_| io::ErrorKind::ConnectionReset)?;
                        if !frames.apply(&reply)? {
                            return Ok(());
                        }
                        if frames.more() {
                            reader.expect_frame();
                        } else {
                            self.events.publish(&mut frames.frame, self.input, epoch)?;
                            self.delay = FIRST_RETRY;
                        }
                        if reply.capacity() > wire::DELTA_LIMIT {
                            reply = Vec::new();
                        }
                    }
                })();
                self.input.pause(epoch);
                let _ = output.join();
                result
            })
        })();
        self.input.pause(epoch);
        result
    }
}

pub(crate) fn run(
    target: Remote,
    grid: (u16, u16),
    input: &Arc<Outbox>,
    events: &Events,
) -> io::Result<()> {
    let mut window = Window {
        request: target.session.map_or(Request::New(grid), Request::Exact),
        target,
        input,
        events,
        delay: FIRST_RETRY,
    };
    loop {
        match window.attach() {
            Ok(()) => return events.emit(DisplayEvent::Closed),
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                return Err(io::Error::other(
                    "Invalid or oversized remote display. Input paused.",
                ));
            }
            Err(e)
                if !matches!(window.request, Request::Resume(_))
                    || matches!(
                        e.kind(),
                        io::ErrorKind::ConnectionRefused | io::ErrorKind::PermissionDenied
                    ) =>
            {
                return Err(e);
            }
            Err(error) => {
                if window.delay == FIRST_RETRY {
                    events.emit(DisplayEvent::Disconnected(
                        "Reconnecting… Input paused.".into(),
                    ))?;
                } else if window.delay == Duration::from_secs(2) {
                    events.emit(DisplayEvent::Disconnected(format!(
                        "Input paused. Retrying: {error}"
                    )))?;
                }
                if !input.retry_after(window.delay) {
                    return Ok(());
                }
                window.delay = (window.delay * 2).min(MAX_RETRY);
            }
        }
    }
}
