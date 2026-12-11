//! Unix pseudo-terminals.
//!
//! [`Pty::spawn`] opens a master/slave pair with `posix_openpt`, starts the child with the
//! slave as its controlling terminal and stdio, and keeps the master for I/O. Forking and
//! exec go through `std::process::Command` (argv/envp are built before the fork, exec
//! failures are reported back); the post-fork hook only makes raw async-signal-safe calls.

use std::ffi::{CStr, c_char, c_int};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::OnceLock;
use std::thread;

pub use super::unix_shell::default_shell;
use super::{PtyOptions, unix_sys as sys};

/// A child process attached to a pseudo-terminal. All methods take `&self`, so a `Pty` can
/// be shared between a reader thread and a writer. Dropping it sends `SIGHUP`, closes the
/// master and reaps the child (on a short-lived thread if it has not exited yet).
#[derive(Debug)]
pub struct Pty {
    master: File,
    pid: c_int,
    status: OnceLock<ExitStatus>,
    exit_fd: Option<OwnedFd>,
}

impl Pty {
    pub fn spawn(opts: &PtyOptions) -> io::Result<Pty> {
        let master = open_master()?;
        let slave = open_slave(&master)?;
        set_winsize(slave.as_raw_fd(), opts.cols, opts.rows, 0, 0)?;

        let mut cmd = command(opts);
        cmd.stdin(Stdio::from(slave.try_clone()?))
            .stdout(Stdio::from(slave.try_clone()?))
            .stderr(Stdio::from(slave));
        // SAFETY: the hook runs between fork and exec and only makes async-signal-safe
        // syscalls; it allocates nothing and touches no locks.
        unsafe {
            cmd.pre_exec(|| {
                sys::cvt(sys::setsid())?;
                sys::cvt(sys::ioctl(0, sys::TIOCSCTTY, 0))?;
                for sig in sys::RESET_SIGNALS {
                    sys::signal(sig, sys::SIG_DFL);
                }
                Ok(())
            });
        }
        let pid = cmd.spawn()?.id() as c_int;

        Ok(Pty {
            master: File::from(master),
            pid,
            status: OnceLock::new(),
            exit_fd: open_exit_fd(pid),
        })
    }

    /// Reads child output. Returns `Ok(0)` once the child side is closed (EIO on Linux).
    pub fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            match (&self.master).read(buf) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.raw_os_error() == Some(sys::EIO) => return Ok(0),
                other => return other,
            }
        }
    }

    pub fn write(&self, bytes: &[u8]) -> io::Result<usize> {
        loop {
            match (&self.master).write(bytes) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                other => return other,
            }
        }
    }

    /// Writes all of `bytes`, blocking as needed. Only for a blocking master.
    pub fn write_all(&self, mut bytes: &[u8]) -> io::Result<()> {
        while !bytes.is_empty() {
            match self.write(bytes)? {
                0 => return Err(io::ErrorKind::WriteZero.into()),
                n => bytes = &bytes[n..],
            }
        }
        Ok(())
    }

    /// Sets the window size; the kernel delivers `SIGWINCH` to the foreground process group.
    pub fn resize(&self, cols: u16, rows: u16, px_w: u16, px_h: u16) -> io::Result<()> {
        set_winsize(self.master.as_raw_fd(), cols, rows, px_w, px_h)
    }

    /// Switches the master between blocking and non-blocking I/O.
    pub fn set_nonblocking(&self, nonblocking: bool) -> io::Result<()> {
        let fd = self.master.as_raw_fd();
        // SAFETY: F_GETFL/F_SETFL on an fd we own.
        unsafe {
            let flags = sys::cvt(sys::fcntl(fd, sys::F_GETFL))?;
            let flags = if nonblocking {
                flags | sys::O_NONBLOCK
            } else {
                flags & !sys::O_NONBLOCK
            };
            sys::cvt(sys::fcntl(fd, sys::F_SETFL, flags))?;
        }
        Ok(())
    }

    /// Reaps the child if it has exited. Not meant to race with [`Pty::wait`] on another thread.
    pub fn try_wait(&self) -> io::Result<Option<ExitStatus>> {
        self.reap(sys::WNOHANG)
    }

    /// Blocks until the child exits.
    pub fn wait(&self) -> io::Result<ExitStatus> {
        self.reap(0)
            .map(|status| status.expect("blocking waitpid returned no status"))
    }

    /// Sends `SIGKILL` to the child unless it has already been reaped.
    pub fn kill(&self) -> io::Result<()> {
        self.signal(sys::SIGKILL)
    }

    pub fn pid(&self) -> u32 {
        self.pid as u32
    }

    pub fn raw_fd(&self) -> RawFd {
        self.master.as_raw_fd()
    }

    /// An fd that becomes readable when the child exits, for use with `poll`: a pidfd on
    /// Linux, a kqueue with `EVFILT_PROC`/`NOTE_EXIT` on macOS. `None` where unsupported (or
    /// if the child exited before registration); then child exit shows up as EOF.
    pub fn exit_fd(&self) -> Option<BorrowedFd<'_>> {
        use std::os::fd::AsFd;
        self.exit_fd.as_ref().map(|fd| fd.as_fd())
    }

    fn signal(&self, sig: c_int) -> io::Result<()> {
        if self.status.get().is_some() {
            return Ok(());
        }
        // SAFETY: plain syscall; the pid is our unreaped child, so it cannot have been reused.
        sys::cvt(unsafe { sys::kill(self.pid, sig) }).map(drop)
    }

    fn reap(&self, options: c_int) -> io::Result<Option<ExitStatus>> {
        if let Some(status) = self.status.get() {
            return Ok(Some(*status));
        }
        let mut raw = 0;
        loop {
            // SAFETY: plain syscall with a valid out-pointer.
            match unsafe { sys::waitpid(self.pid, &mut raw, options) } {
                0 => return Ok(None),
                -1 => {
                    let err = io::Error::last_os_error();
                    if err.kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    return match self.status.get() {
                        Some(status) => Ok(Some(*status)),
                        None => Err(err),
                    };
                }
                _ => return Ok(Some(*self.status.get_or_init(|| ExitStatus::from_raw(raw)))),
            }
        }
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        let _ = self.signal(sys::SIGHUP);
        if let Ok(Some(_)) | Err(_) = self.try_wait() {
            return;
        }
        let pid = self.pid;
        let reaper = thread::Builder::new()
            .name("termy-reaper".into())
            .stack_size(16 * 1024);
        let _ = reaper.spawn(move || {
            let mut raw = 0;
            // SAFETY: plain syscall; blocks until the child exits, retrying on EINTR.
            while unsafe { sys::waitpid(pid, &mut raw, 0) } == -1
                && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted
            {}
        });
    }
}

fn command(opts: &PtyOptions) -> Command {
    let mut cmd = match &opts.program {
        Some(program) => Command::new(program),
        None => {
            let shell = default_shell();
            let mut cmd = Command::new(&shell);
            let name = shell.file_name().unwrap_or(shell.as_os_str());
            let mut arg0 = std::ffi::OsString::from("-");
            arg0.push(name);
            cmd.arg0(arg0);
            cmd
        }
    };
    cmd.args(&opts.args)
        .env_remove("LINES")
        .env_remove("COLUMNS")
        .env("TERM", "xterm-256color")
        .env("COLORTERM", "truecolor")
        .env("TERMY", "1")
        .envs(opts.env.iter().map(|(k, v)| (k, v)));
    match &opts.cwd {
        Some(cwd) => {
            cmd.current_dir(cwd);
        }
        None => {
            if let Some(home) = std::env::var_os("HOME").filter(|h| Path::new(h).is_dir()) {
                cmd.current_dir(home);
            }
        }
    }
    cmd
}

fn open_master() -> io::Result<OwnedFd> {
    // SAFETY: plain syscalls; the returned fd is owned immediately.
    unsafe {
        let fd = sys::cvt(sys::posix_openpt(
            sys::O_RDWR | sys::O_NOCTTY | open_cloexec(),
        ))?;
        let master = OwnedFd::from_raw_fd(fd);
        sys::cvt(sys::fcntl(fd, sys::F_SETFD, sys::FD_CLOEXEC))?;
        sys::cvt(sys::grantpt(fd))?;
        sys::cvt(sys::unlockpt(fd))?;
        Ok(master)
    }
}

/// macOS `posix_openpt` rejects `O_CLOEXEC`; it is set with `fcntl` right after instead.
const fn open_cloexec() -> c_int {
    if cfg!(target_os = "linux") {
        sys::O_CLOEXEC
    } else {
        0
    }
}

fn open_slave(master: &OwnedFd) -> io::Result<OwnedFd> {
    let mut name = [0 as c_char; 128];
    let fd = master.as_raw_fd();
    // SAFETY: `name` is a writable buffer of the advertised length (128 bytes on macOS).
    #[cfg(target_os = "linux")]
    let rc = unsafe { sys::ptsname_r(fd, name.as_mut_ptr(), name.len()) };
    #[cfg(target_os = "macos")]
    let rc = unsafe { sys::ioctl(fd, sys::TIOCPTYGNAME, name.as_mut_ptr()) };
    if rc != 0 {
        return Err(if rc == -1 {
            io::Error::last_os_error()
        } else {
            io::Error::from_raw_os_error(rc)
        });
    }
    // SAFETY: on success `name` holds a NUL-terminated path; `open` returns a new fd we own.
    unsafe {
        let path = CStr::from_ptr(name.as_ptr());
        let fd = sys::cvt(sys::open(
            path.as_ptr(),
            sys::O_RDWR | sys::O_NOCTTY | sys::O_CLOEXEC,
        ))?;
        Ok(OwnedFd::from_raw_fd(fd))
    }
}

fn set_winsize(fd: RawFd, cols: u16, rows: u16, px_w: u16, px_h: u16) -> io::Result<()> {
    let ws = sys::Winsize {
        ws_row: rows.max(1),
        ws_col: cols.max(1),
        ws_xpixel: px_w,
        ws_ypixel: px_h,
    };
    // SAFETY: TIOCSWINSZ reads one `Winsize` through the pointer.
    sys::cvt(unsafe { sys::ioctl(fd, sys::TIOCSWINSZ, &ws as *const sys::Winsize) }).map(drop)
}

#[cfg(target_os = "linux")]
fn open_exit_fd(pid: c_int) -> Option<OwnedFd> {
    // SAFETY: pidfd_open takes a pid and flags and returns a new fd or -1.
    let fd = unsafe { sys::syscall(sys::SYS_PIDFD_OPEN, pid, 0) };
    // SAFETY: a non-negative return is a fresh fd we own; pidfds are always close-on-exec.
    (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd as RawFd) })
}

/// A kqueue watching the child for `NOTE_EXIT`. A kqueue fd is readable while it has pending
/// events, so it works with `poll` like a pidfd (xnu implements `select`/`poll` on kqueues
/// through `kqueue_select`/the `EVFILT_READ` filter on the kqueue itself).
#[cfg(target_os = "macos")]
fn open_exit_fd(pid: c_int) -> Option<OwnedFd> {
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
fn open_exit_fd(_pid: c_int) -> Option<OwnedFd> {
    None
}
