use std::io::{self, Write};
use std::net::Shutdown;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Instant;

use rustls::{ServerConnection, StreamOwned};

use super::{
    ACCEPTED, Attachment, BUSY, DRAINING, FAILED, HELLO_LIMIT, LIMIT, MISSING, RESTARTED, Request,
    frames,
};
use crate::command::{INPUT_LIMIT, Kind, Open};
use crate::desktop;
use crate::host::Server;
use crate::model::{MAX_REMOTE_PANES, Viewer, World};
use crate::output::Result;
use crate::remote::stream::{self, Grant};
use crate::remote::{tls, unavailable};
use crate::wire::{self, Reader};

fn claim(
    world: &mut World,
    request: Request,
    instance: [u8; 16],
    home: &Path,
    notify: mpsc::SyncSender<()>,
) -> std::result::Result<(u32, Attachment), u8> {
    let owner = if let Request::Resume(at) = request {
        if at.instance != instance {
            return Err(RESTARTED);
        }
        at.owner
    } else {
        let mut nonce = [0; 16];
        aws_lc_rs::rand::fill(&mut nonce).map_err(|_| FAILED)?;
        nonce
    };
    let (viewer, at) = match request {
        Request::New(grid) => {
            let viewer = world.allocate().map_err(|_| LIMIT)?;
            let open = Open {
                cwd: Some(home.to_owned()),
                grid: Some(grid),
                ..Open::default()
            };
            let at = world
                .create(Kind::Session, None, open)
                .map_err(|_| FAILED)?;
            (viewer, at)
        }
        Request::Exact(session) | Request::Resume(Attachment { session, .. }) => {
            let index = world.session_index(session).ok_or(MISSING)?;
            if let Some(active) = &world.sessions[index].viewer {
                if matches!(request, Request::Resume(_)) && active.remote_owner == Some(owner) {
                    return Err(DRAINING);
                }
                return Err(BUSY);
            }
            if world
                .panes
                .values()
                .filter(|p| p.session == session)
                .count()
                > MAX_REMOTE_PANES
            {
                return Err(LIMIT);
            }
            let viewer = world.allocate().map_err(|_| LIMIT)?;
            world.detach(index);
            (viewer, world.current(index))
        }
    };
    let session = &mut world.sessions[at.session];
    let attachment = Attachment {
        instance,
        session: session.id,
        owner,
    };
    session.viewer = Some(Viewer {
        id: viewer,
        remote_owner: Some(owner),
        focused: true,
        notify,
        dirty: true,
        typing: Vec::new(),
        controls: Some(Default::default()),
        error: None,
    });
    world.select(at, Some(at.session));
    Ok((viewer, attachment))
}

struct Subscription<'a> {
    server: &'a Server,
    viewer: u32,
    revoked: &'a AtomicBool,
}

impl Drop for Subscription<'_> {
    fn drop(&mut self) {
        let mut world = self.server.world();
        if let Some(i) = world.viewing(self.viewer) {
            world.detach(i);
        }
    }
}

impl Subscription<'_> {
    fn input(&self, reader: &mut stream::Reader, grant: &Grant<'_>) -> io::Result<()> {
        let mut buf = Vec::new();
        loop {
            reader.receive(&mut buf, INPUT_LIMIT + 5)?;
            let valid_until = grant.check()?;
            let mut world = self.server.world();
            if self.revoked.load(Ordering::Acquire)
                || self.server.stopping()
                || Instant::now() >= valid_until
            {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            let Some(index) = world.viewing(self.viewer) else {
                break;
            };
            if let Err(error) = desktop::remote_input(self.server, &mut world, index, &buf)
                && let Some(viewer) = &mut world.sessions[index].viewer
            {
                viewer.error = Some(error.message);
                viewer.wake();
            }
        }
        Ok(())
    }
}

pub(in crate::remote) fn serve(
    server: &Server,
    mut stream: StreamOwned<ServerConnection, tls::Transport>,
    instance: [u8; 16],
    home: &Path,
    revoked: &AtomicBool,
    refresh: &(dyn Fn() -> Result<Instant> + Sync),
) -> Result<()> {
    let mut request = Vec::new();
    wire::receive(&mut stream, &mut request, HELLO_LIMIT)?;
    let valid_until = refresh()?;
    let request = Request::read(Reader(&request))?;
    let (notify, changes) = mpsc::sync_channel(1);
    let claim = {
        let mut world = server.world();
        if revoked.load(Ordering::Acquire) || server.stopping() || Instant::now() >= valid_until {
            return Err(unavailable("remote authorization expired"));
        }
        claim(&mut world, request, instance, home, notify)
    };
    let grant = Grant::new(valid_until, refresh);
    let (viewer, attachment) = match claim {
        Ok(accepted) => accepted,
        Err(code) => {
            grant.check()?;
            stream.sock.start_frame();
            wire::send(&mut stream, &[code])?;
            stream.flush()?;
            return Ok(());
        }
    };
    let subscription = Subscription {
        server,
        viewer,
        revoked,
    };
    let mut response = vec![ACCEPTED];
    attachment.write(&mut response);
    grant.check()?;
    stream.sock.start_frame();
    wire::send(&mut stream, &response)?;
    stream.flush()?;
    let tcp = stream.sock.tcp.try_clone()?;
    let (mut reader, mut writer) = stream::split(stream.conn.into(), stream.sock)?;
    thread::scope(|scope| -> io::Result<()> {
        let grant = &grant;
        let tcp = &tcp;
        let display = thread::Builder::new()
            .name("termy-project".into())
            .spawn_scoped(scope, move || {
                let mut sender = frames::Sender::default();
                loop {
                    let closed = changes.recv().is_err();
                    if revoked.load(Ordering::Acquire) || grant.check().is_err() {
                        break;
                    }
                    let data = if closed {
                        &[frames::CLOSED][..]
                    } else {
                        sender
                            .prepare(&mut server.world(), viewer)
                            .unwrap_or(&[frames::TOO_LARGE])
                    };
                    if writer.send(data, grant).is_err() || data.len() == 1 {
                        break;
                    }
                }
                let _ = tcp.shutdown(Shutdown::Both);
            })?;
        let result = subscription.input(&mut reader, grant);
        let _ = tcp.shutdown(Shutdown::Both);
        drop(subscription);
        let _ = display.join();
        result
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local::Mode;

    #[test]
    fn a_resume_can_wait_out_only_its_own_subscription_and_never_displaces_it() {
        let mut world = World::new(mpsc::channel().0, Mode::Persistent, Default::default());
        let at = world
            .create(
                Kind::Session,
                None,
                Open {
                    command: vec!["/bin/cat".into()],
                    ..Open::default()
                },
            )
            .unwrap();
        let exact = Request::Exact(world.sessions[at.session].id);
        let open = |world: &mut World, request, instance| {
            claim(
                world,
                request,
                instance,
                Path::new("/"),
                mpsc::sync_channel(1).0,
            )
        };
        let (viewer, identity) = open(&mut world, exact, [4; 16]).unwrap();
        let resume = Request::Resume(identity);
        assert_eq!(open(&mut world, resume, [4; 16]), Err(DRAINING));
        assert_eq!(open(&mut world, exact, [4; 16]), Err(BUSY));
        assert_eq!(open(&mut world, resume, [5; 16]), Err(RESTARTED));
        assert_eq!(world.viewing(viewer), Some(at.session));
        world.detach(at.session);
        assert_eq!(open(&mut world, resume, [4; 16]).unwrap().1, identity);
        world.detach(at.session);
        let (other, _) = open(&mut world, exact, [4; 16]).unwrap();
        assert_eq!(open(&mut world, resume, [4; 16]), Err(BUSY));
        assert_eq!(world.viewing(other), Some(at.session));
    }
}
