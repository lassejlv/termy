//! The session's IO thread: poll, read, feed, reply, wake.

use std::io::{self, Read};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::process::ExitStatus;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use super::{Shared, lock, write_some};
use crate::pty::{Pty, sys};

/// Bytes read and fed per terminal lock.
const CHUNK: usize = 64 * 1024;
/// How long output may keep arriving after the child exits while some other process (a
/// background job) still holds the pty open; such jobs must not keep the session alive.
const EXIT_LINGER: Duration = Duration::from_millis(100);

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
        if poll(&mut fds, None).is_err() {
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
    if master_open {
        drain_after_exit(shared, pty, &mut buf, wake);
    }
    finish(shared, pty, wake);
}

/// Feeds output still in flight when the child exited. Linux moves pty output to the master
/// asynchronously, so the child's last write can land after its exit is observed. Once every
/// slave fd is closed the master reports `POLLHUP`, and the kernel delivers all pending
/// output before EOF, so we read to EOF. Otherwise another process holds the pty and we stop
/// after [`EXIT_LINGER`].
fn drain_after_exit(shared: &Shared, pty: &Pty, buf: &mut [u8], wake: &dyn Fn()) {
    let mut deadline = Some(Instant::now() + EXIT_LINGER);
    loop {
        match pty.read(buf) {
            Ok(0) => return,
            Ok(n) => feed(shared, pty, &buf[..n], wake),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                let timeout = match deadline {
                    Some(d) => match d.saturating_duration_since(Instant::now()) {
                        Duration::ZERO => return,
                        left => Some(left),
                    },
                    None => None,
                };
                let mut fds = [
                    poll_fd(Some(pty.raw_fd()), sys::POLLIN),
                    poll_fd(None, 0),
                    poll_fd(None, 0),
                ];
                if poll(&mut fds, timeout).is_err() || fds[0].revents == 0 {
                    return;
                }
                if fds[0].revents & sys::POLLHUP != 0 {
                    deadline = None;
                }
            }
            Err(_) => return,
        }
    }
}

/// The child is gone (or the pty broke): reap it and wake one last time.
fn finish(shared: &Shared, pty: &Pty, wake: &dyn Fn()) {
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

/// Waits until one of `fds` is ready or `timeout` passes. Negative fds are ignored.
fn poll(fds: &mut [sys::PollFd; 3], timeout: Option<Duration>) -> io::Result<()> {
    let timeout = timeout.map_or(-1, |t| t.as_millis().clamp(1, i32::MAX as u128) as i32);
    loop {
        // SAFETY: `fds` is a valid array of three pollfd structs.
        if unsafe { sys::poll(fds.as_mut_ptr(), fds.len() as sys::NFds, timeout) } >= 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::Interrupted {
            return Err(err);
        }
    }
}
