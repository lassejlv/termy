//! The Unix IO thread: poll, read, feed, reply, wake.

use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::ExitStatusExt;
use std::process::ExitStatus;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::{Shared, Wake, commit_sync, feed as feed_terminal, finish, io_timeout, lock, quiet};
use crate::pty::{Pty, unix_sys as sys};

/// Bytes read and fed per terminal lock.
const CHUNK: usize = 64 * 1024;
/// How long output may keep arriving after the child exits while some other process (a
/// background job) still holds the pty open; such jobs must not keep the session alive.
const EXIT_LINGER: Duration = Duration::from_millis(100);

/// The session's IO thread and the socket that wakes it.
pub(super) struct Io {
    waker: UnixStream,
    thread: Option<JoinHandle<()>>,
}

impl Io {
    pub(super) fn start(shared: &Arc<Shared>, pty: &Arc<Pty>, wake: Wake) -> io::Result<Io> {
        pty.set_nonblocking(true)?;
        let (waker, wakee) = UnixStream::pair()?;
        // A C host may use the default SIGPIPE disposition. The peer can already
        // be gone when stop() pokes; suppress the signal on this socket only.
        #[cfg(target_os = "macos")]
        {
            let enabled = 1i32;
            // SAFETY: a live socket and a pointer to a socket-option-sized int.
            sys::cvt(unsafe { sys::setsockopt(waker.as_raw_fd(), 0xffff, 0x1022, &enabled, 4) })?;
        }
        waker.set_nonblocking(true)?;
        wakee.set_nonblocking(true)?;
        let (shared, pty) = (Arc::clone(shared), Arc::clone(pty));
        let thread = thread::Builder::new()
            .name("termy-io".into())
            .spawn(move || run(&shared, &pty, &wakee, &*wake))?;
        Ok(Io {
            waker,
            thread: Some(thread),
        })
    }

    /// Writes what the non-blocking master takes right now.
    pub(super) fn write_now(&self, pty: &Pty, bytes: &[u8]) -> usize {
        write_some(pty, bytes)
    }

    /// Makes the IO thread re-check pending input and the shutdown flag.
    pub(super) fn poke(&self) {
        // A full socket already holds an unconsumed poke, so errors are harmless.
        let _ = (&self.waker).write(&[0]);
    }

    /// Stops the IO thread; `shutdown` is already set.
    pub(super) fn stop(&mut self, _pty: &Pty) {
        self.poke();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(super) fn thread(&self) -> &JoinHandle<()> {
        self.thread.as_ref().expect("running")
    }
}

fn run(shared: &Shared, pty: &Pty, wakee: &UnixStream, wake: &dyn Fn()) {
    let mut buf = vec![0u8; CHUNK];
    let exit_fd = pty.exit_fd().as_raw_fd();
    let mut master_open = true;
    loop {
        let want_write = !lock(&shared.pending).is_empty();
        let mut fds = [
            poll_fd(
                master_open.then(|| pty.raw_fd()),
                sys::POLLIN | if want_write { sys::POLLOUT } else { 0 },
            ),
            poll_fd(Some(wakee.as_raw_fd()), sys::POLLIN),
            poll_fd(Some(exit_fd), sys::POLLIN),
        ];
        if poll(&mut fds, io_timeout(shared)).is_err() {
            return;
        }
        if commit_sync(shared, wake) {
            flush(shared, pty);
        }
        if fds.iter().all(|fd| fd.revents == 0) {
            quiet(shared, wake);
            continue;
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
        if fds[2].revents != 0 {
            break;
        }
    }
    if master_open {
        drain_after_exit(shared, pty, wakee, &mut buf, wake);
    }
    // The child has exited: reap it and wake one last time.
    let status = pty.wait().unwrap_or_else(|_| ExitStatus::from_raw(0));
    finish(shared, status, wake);
}

/// Feeds output still in flight when the child exited. Linux moves pty output to the master
/// asynchronously, so the child's last write can land after its exit is observed. Once every
/// slave fd is closed the master reports `POLLHUP`, and the kernel delivers all pending
/// output before EOF, so we read to EOF. Otherwise another process holds the pty and we stop
/// after [`EXIT_LINGER`].
fn drain_after_exit(
    shared: &Shared,
    pty: &Pty,
    wakee: &UnixStream,
    buf: &mut [u8],
    wake: &dyn Fn(),
) {
    let mut deadline = Some(Instant::now() + EXIT_LINGER);
    while !shared.shutdown.load(Ordering::Acquire) {
        if deadline.is_some_and(|d| Instant::now() >= d) {
            // Keep draining finite data after HUP, but never let a background
            // writer extend the deadline by keeping the master readable.
            let mut fds = [
                poll_fd(Some(pty.raw_fd()), sys::POLLIN),
                poll_fd(None, 0),
                poll_fd(None, 0),
            ];
            if poll(&mut fds, Some(Duration::ZERO)).is_err() || fds[0].revents & sys::POLLHUP == 0 {
                return;
            }
            deadline = None;
        }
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
                    poll_fd(Some(wakee.as_raw_fd()), sys::POLLIN),
                    poll_fd(None, 0),
                ];
                if poll(&mut fds, timeout).is_err() {
                    return;
                }
                if fds[1].revents != 0 {
                    drain(wakee);
                } else if fds[0].revents == 0 {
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

fn feed(shared: &Shared, pty: &Pty, bytes: &[u8], wake: &dyn Fn()) {
    if feed_terminal(shared, bytes, wake) {
        flush(shared, pty);
    }
}

/// Writes as much of `bytes` as the non-blocking master takes right now.
fn write_some(pty: &Pty, mut bytes: &[u8]) -> usize {
    let total = bytes.len();
    while !bytes.is_empty() {
        match pty.write(bytes) {
            Ok(0) | Err(_) => break,
            Ok(n) => bytes = &bytes[n..],
        }
    }
    total - bytes.len()
}

fn flush(shared: &Shared, pty: &Pty) {
    let mut pending = lock(&shared.pending);
    let n = write_some(pty, pending.as_slices().0);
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
