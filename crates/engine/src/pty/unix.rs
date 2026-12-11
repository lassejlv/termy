//! Unix pseudo-terminals.
//!
//! [`Pty::spawn`] opens a master/slave pair with `posix_openpt`, starts the child with the
//! slave as its controlling terminal and stdio, and keeps the master for I/O. Forking and
//! exec go through `std::process::Command` (argv/envp are built before the fork, exec
//! failures are reported back); the post-fork hook only makes raw async-signal-safe calls.

use std::ffi::{CStr, c_char, c_int};
use std::fs::File;
use std::io::{self, Read, Write};
use std::mem::ManuallyDrop;
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};

use super::unix_exit::ExitWatch;
pub use super::unix_shell::default_shell;
use super::{PtyOptions, unix_sys as sys};

/// A child process attached to a pseudo-terminal. All methods take `&self`, so a `Pty` can
/// be shared between a reader thread and a writer. Dropping it sends `SIGHUP`, closes the
/// master and reaps the child (on a short-lived thread if it has not exited yet).
#[derive(Debug)]
pub struct Pty {
    master: File,
    pid: c_int,
    exit: ManuallyDrop<ExitWatch>,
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
        let mut child = cmd.spawn()?;
        let pid = child.id() as c_int;
        let exit = ExitWatch::open(pid).inspect_err(|_| {
            let _ = child.kill();
            let _ = child.wait();
        })?;

        Ok(Pty {
            master: File::from(master),
            pid,
            exit: ManuallyDrop::new(exit),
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

    /// Reaps the child if it has exited. Concurrent waiters share its status.
    pub fn try_wait(&self) -> io::Result<Option<ExitStatus>> {
        self.exit.reap(self.pid, false)
    }

    /// Blocks until the child exits.
    pub fn wait(&self) -> io::Result<ExitStatus> {
        self.exit.reap(self.pid, true).and_then(|status| {
            status.ok_or_else(|| io::Error::other("exit notification without status"))
        })
    }

    /// Sends `SIGKILL` to the child unless it has already been reaped.
    pub fn kill(&self) -> io::Result<()> {
        self.signal(sys::SIGKILL)
    }

    pub fn pid(&self) -> u32 {
        self.pid as u32
    }

    /// The process group in the foreground of the terminal (`tcgetpgrp`): the shell's own
    /// while it waits at a prompt, a job's while one runs. None when it can't be read.
    pub fn foreground_pid(&self) -> Option<u32> {
        // SAFETY: tcgetpgrp only reads the terminal's foreground process group.
        let pgrp = unsafe { sys::tcgetpgrp(self.master.as_raw_fd()) };
        u32::try_from(pgrp).ok().filter(|&p| p > 0)
    }

    pub fn raw_fd(&self) -> RawFd {
        self.master.as_raw_fd()
    }

    /// An fd that becomes readable when the child exits, for use with `poll`: a pidfd on
    /// Linux, a kqueue with `EVFILT_PROC`/`NOTE_EXIT` on macOS, else a pipe closed by a helper
    /// thread that observes the exit without reaping the child.
    pub fn exit_fd(&self) -> BorrowedFd<'_> {
        self.exit.fd()
    }

    fn signal(&self, sig: c_int) -> io::Result<()> {
        self.exit.signal(self.pid, sig)
    }
}

impl Drop for Pty {
    /// Sends `SIGHUP`; a detached reaper allows three seconds for exit before
    /// killing the process group. If spawning fails, cleanup is synchronous.
    fn drop(&mut self) {
        let _ = self.signal(sys::SIGHUP);
        let exited = matches!(self.try_wait(), Ok(Some(_)));
        // SAFETY: `exit` is not used again.
        let exit = unsafe { ManuallyDrop::take(&mut self.exit) };
        if !exited {
            exit.reap_in_background(self.pid);
        }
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
        .envs(opts.env.iter().map(|(k, v)| (k, v)))
        .envs(super::IDENTITY);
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

/// The name of process `pid`, as the system reports it: `/proc/<pid>/comm` on Linux,
/// `proc_name` on macOS. None when it can't be read (or elsewhere).
pub fn process_name(pid: u32) -> Option<String> {
    #[cfg(target_os = "linux")]
    let name = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    #[cfg(target_os = "macos")]
    let name = {
        let mut buf = [0u8; 256];
        // SAFETY: proc_name writes at most `size` bytes into the buffer.
        let n = unsafe {
            sys::proc_name(
                c_int::try_from(pid).ok()?,
                buf.as_mut_ptr().cast(),
                buf.len() as u32,
            )
        };
        String::from_utf8_lossy(&buf[..usize::try_from(n).ok()?]).into_owned()
    };
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let name = {
        let _ = pid;
        String::new()
    };
    Some(name.trim().to_owned()).filter(|name| !name.is_empty())
}
