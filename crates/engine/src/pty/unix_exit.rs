//! Child-exit notification and reaping for Unix ptys.
//!
//! Every [`Pty`](super::Pty) gets a pollable fd that becomes readable when its child exits:
//! a pidfd on Linux, a kqueue with `EVFILT_PROC`/`NOTE_EXIT` on macOS, or, where neither is
//! available (pidfd blocked by a sandbox, a kernel before 5.3), a pipe closed by a helper
//! thread blocked in `waitpid`. Dropping a pty never blocks and never leaks a thread forever:
//! after `SIGHUP` the child gets [`GRACE`] to exit before its process group is killed.

use std::ffi::c_int;
use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::process::ExitStatusExt;
use std::process::ExitStatus;
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::Duration;

use super::unix_sys as sys;

/// How long a dropped pty's child may take to exit after `SIGHUP` before it is killed.
pub(super) const GRACE: Duration = Duration::from_secs(3);

#[derive(Debug)]
pub(super) struct ExitWatch {
    fd: OwnedFd,
    /// A helper thread reaps the child (`fd` is its pipe); otherwise the owner calls `waitpid`.
    helper: bool,
    status: Arc<OnceLock<ExitStatus>>,
}

impl ExitWatch {
    pub(super) fn open(pid: c_int) -> io::Result<ExitWatch> {
        let status = Arc::new(OnceLock::new());
        if let Some(fd) = kernel_exit_fd(pid).filter(|_| use_kernel_exit_fd()) {
            return Ok(ExitWatch {
                fd,
                helper: false,
                status,
            });
        }
        let (reader, writer) = io::pipe()?;
        let reaped = Arc::clone(&status);
        thread::Builder::new()
            .name("termy-wait".into())
            .stack_size(16 * 1024)
            .spawn(move || {
                if let Some(raw) = waitpid(pid, 0) {
                    let _ = reaped.set(ExitStatus::from_raw(raw));
                }
                drop(writer);
            })?;
        Ok(ExitWatch {
            fd: OwnedFd::from(reader),
            helper: true,
            status,
        })
    }

    pub(super) fn fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }

    pub(super) fn status(&self) -> Option<ExitStatus> {
        self.status.get().copied()
    }

    /// Reaps the child if it has exited, or blocks until it does when `block` is set.
    pub(super) fn reap(&self, pid: c_int, block: bool) -> io::Result<Option<ExitStatus>> {
        if let Some(status) = self.status() {
            return Ok(Some(status));
        }
        if self.helper {
            if block {
                wait_readable(self.fd.as_raw_fd(), None)?;
            }
            return match self.status() {
                None if block => Err(io::Error::other("the child was reaped elsewhere")),
                status => Ok(status),
            };
        }
        let options = if block { 0 } else { sys::WNOHANG };
        let mut raw = 0;
        loop {
            // SAFETY: plain syscall with a valid out-pointer.
            match unsafe { sys::waitpid(pid, &mut raw, options) } {
                0 => return Ok(None),
                -1 if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted => {}
                -1 => return self.status().map(Some).ok_or_else(io::Error::last_os_error),
                _ => return Ok(Some(*self.status.get_or_init(|| ExitStatus::from_raw(raw)))),
            }
        }
    }

    /// For a child that got `SIGHUP` and has not exited: on a detached thread, wait up to
    /// [`GRACE`], then `SIGKILL` its process group (the child is a session leader, so the
    /// group id is its pid) and reap it.
    pub(super) fn reap_in_background(self, pid: c_int) {
        let reaper = thread::Builder::new()
            .name("termy-reaper".into())
            .stack_size(16 * 1024);
        let spawned = reaper.spawn(move || self.escalate(pid, GRACE));
        if spawned.is_err() {
            kill_group(pid);
        }
    }

    fn escalate(self, pid: c_int, grace: Duration) {
        let exited = wait_readable(self.fd.as_raw_fd(), Some(grace)).unwrap_or(false);
        if !exited && self.status().is_none() {
            kill_group(pid);
        }
        if !self.helper {
            let _ = self.reap(pid, true);
        }
    }
}

/// `SIGKILL` to the child's process group and the child itself.
fn kill_group(pid: c_int) {
    // SAFETY: plain syscalls; the child is unreaped, so neither id can have been reused.
    unsafe {
        sys::kill(-pid, sys::SIGKILL);
        sys::kill(pid, sys::SIGKILL);
    }
}

/// Blocking `waitpid`, retrying EINTR; the raw status, or `None` on error.
fn waitpid(pid: c_int, options: c_int) -> Option<c_int> {
    let mut raw = 0;
    loop {
        // SAFETY: plain syscall with a valid out-pointer.
        match unsafe { sys::waitpid(pid, &mut raw, options) } {
            -1 if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted => {}
            -1 | 0 => return None,
            _ => return Some(raw),
        }
    }
}

/// Waits until `fd` is readable (or hung up), at most `timeout`. Returns whether it is.
fn wait_readable(fd: RawFd, timeout: Option<Duration>) -> io::Result<bool> {
    let ms = timeout.map_or(-1, |t| t.as_millis().min(i32::MAX as u128) as c_int);
    let mut pfd = sys::PollFd {
        fd,
        events: sys::POLLIN,
        revents: 0,
    };
    loop {
        // SAFETY: one valid pollfd.
        match unsafe { sys::poll(&mut pfd, 1, ms) } {
            -1 if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted => {}
            -1 => return Err(io::Error::last_os_error()),
            n => return Ok(n > 0),
        }
    }
}

#[cfg(not(test))]
fn use_kernel_exit_fd() -> bool {
    true
}

#[cfg(test)]
thread_local! {
    static KERNEL_EXIT_FD: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

#[cfg(test)]
fn use_kernel_exit_fd() -> bool {
    KERNEL_EXIT_FD.with(std::cell::Cell::get)
}

/// Runs `f` with ptys spawned on this thread using the helper-thread exit fd, as on systems
/// without pidfd or kqueue.
#[cfg(test)]
pub(crate) fn without_kernel_exit_fd<R>(f: impl FnOnce() -> R) -> R {
    KERNEL_EXIT_FD.with(|k| k.set(false));
    let result = f();
    KERNEL_EXIT_FD.with(|k| k.set(true));
    result
}

#[cfg(target_os = "linux")]
fn kernel_exit_fd(pid: c_int) -> Option<OwnedFd> {
    // SAFETY: pidfd_open takes a pid and flags and returns a new fd or -1.
    let fd = unsafe { sys::syscall(sys::SYS_PIDFD_OPEN, pid, 0) };
    // SAFETY: a non-negative return is a fresh fd we own; pidfds are always close-on-exec.
    (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd as RawFd) })
}

/// A kqueue watching the child for `NOTE_EXIT`. A kqueue fd is readable while it has pending
/// events, so it works with `poll` like a pidfd (xnu implements `select`/`poll` on kqueues
/// through `kqueue_select`/the `EVFILT_READ` filter on the kqueue itself).
#[cfg(target_os = "macos")]
fn kernel_exit_fd(pid: c_int) -> Option<OwnedFd> {
    // SAFETY: kqueue takes no arguments and returns a new fd or -1.
    let fd = unsafe { sys::kqueue() };
    if fd < 0 {
        return None;
    }
    // SAFETY: a non-negative return is a fresh fd we own.
    let kq = unsafe { OwnedFd::from_raw_fd(fd) };
    let change = sys::Kevent {
        ident: pid as usize,
        filter: sys::EVFILT_PROC,
        flags: sys::EV_ADD,
        fflags: sys::NOTE_EXIT,
        data: 0,
        udata: std::ptr::null_mut(),
    };
    // SAFETY: one valid change, no event list, no timeout; F_SETFD on an fd we own.
    unsafe {
        let registered =
            sys::kevent(fd, &change, 1, std::ptr::null_mut(), 0, std::ptr::null()) == 0;
        let cloexec = sys::fcntl(fd, sys::F_SETFD, sys::FD_CLOEXEC) == 0;
        (registered && cloexec).then_some(kq)
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn kernel_exit_fd(_pid: c_int) -> Option<OwnedFd> {
    None
}
