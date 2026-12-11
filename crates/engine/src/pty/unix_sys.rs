//! Raw libc declarations for the pty, session and config watch modules. The C library is
//! already linked by std; only the symbols and constants we use are declared, per OS.

use std::ffi::{c_char, c_int, c_ulong};
use std::io;

#[repr(C)]
pub struct Winsize {
    pub ws_row: u16,
    pub ws_col: u16,
    pub ws_xpixel: u16,
    pub ws_ypixel: u16,
}

#[repr(C)]
pub struct PollFd {
    pub fd: c_int,
    pub events: i16,
    pub revents: i16,
}

pub const POLLIN: i16 = 0x1;
pub const POLLOUT: i16 = 0x4;
pub const POLLERR: i16 = 0x8;
pub const POLLHUP: i16 = 0x10;

pub const O_RDWR: c_int = 2;
pub const F_GETFL: c_int = 3;
pub const F_SETFL: c_int = 4;
pub const F_SETFD: c_int = 2;
pub const FD_CLOEXEC: c_int = 1;
pub const EIO: c_int = 5;
pub const ERANGE: c_int = 34;
pub const WNOHANG: c_int = 1;
pub const SIGHUP: c_int = 1;
pub const SIGKILL: c_int = 9;
pub const SIG_DFL: usize = 0;
/// Signals reset to their default disposition in the child before exec.
pub const RESET_SIGNALS: std::ops::RangeInclusive<c_int> = 1..=31;

#[cfg(target_os = "linux")]
mod os {
    use std::ffi::{c_char, c_int, c_ulong};

    pub const O_NOCTTY: c_int = 0o400;
    pub const O_NONBLOCK: c_int = 0o4000;
    pub const O_CLOEXEC: c_int = 0o2000000;
    pub const TIOCSWINSZ: c_ulong = 0x5414;
    pub const TIOCSCTTY: c_ulong = 0x540E;
    pub type NFds = c_ulong;
    pub const SYS_PIDFD_OPEN: std::ffi::c_long = 434;

    #[repr(C)]
    pub struct Passwd {
        pub pw_name: *mut c_char,
        pub pw_passwd: *mut c_char,
        pub pw_uid: u32,
        pub pw_gid: u32,
        pub pw_gecos: *mut c_char,
        pub pw_dir: *mut c_char,
        pub pw_shell: *mut c_char,
    }
}

#[cfg(target_os = "macos")]
mod os {
    use std::ffi::{c_char, c_int, c_ulong};

    pub const O_NOCTTY: c_int = 0x20000;
    pub const O_NONBLOCK: c_int = 0x4;
    pub const O_CLOEXEC: c_int = 0x1000000;
    pub const TIOCSWINSZ: c_ulong = 0x8008_7467;
    pub const TIOCSCTTY: c_ulong = 0x2000_7461;
    pub const TIOCPTYGNAME: c_ulong = 0x4080_7453;
    pub type NFds = std::ffi::c_uint;

    /// `struct kevent` (sys/event.h).
    #[repr(C)]
    pub struct Kevent {
        pub ident: usize,
        pub filter: i16,
        pub flags: u16,
        pub fflags: u32,
        pub data: isize,
        pub udata: *mut std::ffi::c_void,
    }

    /// `#define EVFILT_PROC (-5)` (sys/event.h)
    pub const EVFILT_PROC: i16 = -5;
    /// `#define EV_ADD 0x0001` (sys/event.h)
    pub const EV_ADD: u16 = 0x0001;
    /// `#define NOTE_EXIT 0x80000000` (sys/event.h)
    pub const NOTE_EXIT: u32 = 0x8000_0000;

    unsafe extern "C" {
        pub fn kqueue() -> c_int;
        pub fn kevent(
            kq: c_int,
            changelist: *const Kevent,
            nchanges: c_int,
            eventlist: *mut Kevent,
            nevents: c_int,
            timeout: *const std::ffi::c_void,
        ) -> c_int;
    }

    #[repr(C)]
    pub struct Passwd {
        pub pw_name: *mut c_char,
        pub pw_passwd: *mut c_char,
        pub pw_uid: u32,
        pub pw_gid: u32,
        pub pw_change: i64,
        pub pw_class: *mut c_char,
        pub pw_gecos: *mut c_char,
        pub pw_dir: *mut c_char,
        pub pw_shell: *mut c_char,
        pub pw_expire: i64,
    }
}

pub use os::*;

unsafe extern "C" {
    pub fn posix_openpt(flags: c_int) -> c_int;
    pub fn grantpt(fd: c_int) -> c_int;
    pub fn unlockpt(fd: c_int) -> c_int;
    #[cfg(target_os = "linux")]
    pub fn ptsname_r(fd: c_int, buf: *mut c_char, len: usize) -> c_int;
    pub fn open(path: *const c_char, flags: c_int, ...) -> c_int;
    pub fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
    pub fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
    pub fn poll(fds: *mut PollFd, nfds: NFds, timeout: c_int) -> c_int;
    pub fn setsid() -> c_int;
    pub fn tcgetpgrp(fd: c_int) -> c_int;
    #[cfg(target_os = "macos")]
    pub fn proc_name(pid: c_int, buffer: *mut std::ffi::c_void, size: u32) -> c_int;
    pub fn signal(sig: c_int, handler: usize) -> usize;
    pub fn waitpid(pid: c_int, status: *mut c_int, options: c_int) -> c_int;
    // Darwin sys/socket.h, SOL_SOCKET / SO_NOSIGPIPE.
    #[cfg(target_os = "macos")]
    pub fn setsockopt(fd: c_int, level: c_int, name: c_int, value: *const c_int, len: u32)
    -> c_int;
    pub fn waitid(kind: c_int, id: u32, info: *mut std::ffi::c_void, options: c_int) -> c_int;
    pub fn kill(pid: c_int, sig: c_int) -> c_int;
    pub fn getuid() -> u32;
    pub fn getpwuid_r(
        uid: u32,
        pwd: *mut Passwd,
        buf: *mut c_char,
        len: usize,
        result: *mut *mut Passwd,
    ) -> c_int;
    #[cfg(target_os = "linux")]
    pub fn syscall(num: std::ffi::c_long, ...) -> std::ffi::c_long;
}

/// Turns a `-1` return into the current `errno`.
pub fn cvt(ret: c_int) -> io::Result<c_int> {
    if ret == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(ret)
    }
}
