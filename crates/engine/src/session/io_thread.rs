//! The session's IO thread: poll, read, feed, reply, wake.

use std::io::{self, Read};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::process::ExitStatus;
use std::sync::atomic::Ordering;

use super::{Shared, lock, write_some};
use crate::pty::{Pty, sys};

/// Bytes read and fed per terminal lock.
const CHUNK: usize = 64 * 1024;

pub(super) fn run(shared: &Shared, pty: &Pty, wakee: &UnixStream, wake: &dyn Fn()) {
    let mut buf = vec![0u8; CHUNK];
    let exit_fd = pty.exit_fd().map(|fd| fd.as_raw_fd());
    let mut master_open = true;
    loop {
        let want_write = !lock(&shared.pending).is_empty();
        let mut fds = [
            poll_fd(
                master_open.then(|| pty.raw_fd()),
                sys::POLLIN | if want_write { sys::POLLOUT } else { 0 },
            ),
            poll_fd(Some(wakee.as_raw_fd()), sys::POLLIN),
            poll_fd(exit_fd, sys::POLLIN),
        ];
        if poll(&mut fds).is_err() {
            break;
        }

        if fds[1].revents != 0 {
            drain(wakee);
            if shared.shutdown.load(Ordering::Acquire) {
                return;
            }
        }
        if fds[0].revents & sys::POLLOUT != 0 {
            flush(shared, pty);
        }
        if fds[0].revents & (sys::POLLIN | sys::POLLHUP | sys::POLLERR) != 0 {
            match pty.read(&mut buf) {
                Ok(0) => master_open = false,
                Ok(n) => feed(shared, pty, &buf[..n], wake),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(_) => master_open = false,
            }
        }
        let exited = fds[2].revents != 0 || (!master_open && exit_fd.is_none());
        if exited {
            break;
        }
    }
    finish(shared, pty, &mut buf, wake);
}

/// The child is gone (or the pty broke): feed its last output, reap it, wake one last time.
fn finish(shared: &Shared, pty: &Pty, buf: &mut [u8], wake: &dyn Fn()) {
    while let Ok(n @ 1..) = pty.read(buf) {
        feed(shared, pty, &buf[..n], wake);
    }
    let status = pty.wait().unwrap_or_else(|_| {
        use std::os::unix::process::ExitStatusExt;
        ExitStatus::from_raw(0)
    });
    let _ = shared.exit.set(status);
    lock(&shared.pending).clear();
    shared.woken.store(true, Ordering::Release);
    wake();
}

fn feed(shared: &Shared, pty: &Pty, bytes: &[u8], wake: &dyn Fn()) {
    let reply = {
        let mut terminal = lock(&shared.terminal);
        terminal.feed(bytes);
        terminal.take_output()
    };
    if let Some(reply) = reply {
        lock(&shared.pending).extend_from_slice(&reply);
        flush(shared, pty);
    }
    if !shared.woken.swap(true, Ordering::AcqRel) {
        wake();
    }
}

fn flush(shared: &Shared, pty: &Pty) {
    let mut pending = lock(&shared.pending);
    let n = write_some(pty, &pending);
    pending.drain(..n);
}

fn drain(wakee: &UnixStream) {
    let mut sink = [0u8; 64];
    while matches!((&*wakee).read(&mut sink), Ok(1..)) {}
}

fn poll_fd(fd: Option<RawFd>, events: i16) -> sys::PollFd {
    sys::PollFd {
        fd: fd.unwrap_or(-1),
        events,
        revents: 0,
    }
}

/// Blocks until one of `fds` is ready. Negative fds are ignored by `poll`.
fn poll(fds: &mut [sys::PollFd; 3]) -> io::Result<()> {
    loop {
        // SAFETY: `fds` is a valid array of three pollfd structs.
        if unsafe { sys::poll(fds.as_mut_ptr(), fds.len() as sys::NFds, -1) } >= 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::Interrupted {
            return Err(err);
        }
    }
}
