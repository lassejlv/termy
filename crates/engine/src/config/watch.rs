//! Watches the config file without polling: inotify on Linux, kqueue on macOS. The file's
//! directory is watched too, so an editor that saves by writing a new file and renaming it over
//! the old one is seen, and so is a file created after the watch began. A burst of changes (an
//! editor's write, rename and chmod) reports once, after it settles.

use std::io::{self, PipeWriter, Write};
use std::path::Path;
use std::thread::JoinHandle;
use std::time::Duration;

/// How long a burst of changes must stay quiet before it is reported.
const SETTLE: Duration = Duration::from_millis(40);

/// What woke a watcher: a change to the file, another change in its directory, the end of a
/// settling wait, or the watch being dropped.
#[cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]
enum Wake {
    Changed,
    Other,
    Timeout,
    Stop,
}

/// A running watch. Dropping it stops the watching thread.
pub struct Watch {
    stop: Option<PipeWriter>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        if let Some(mut stop) = self.stop.take() {
            let _ = stop.write_all(&[1]);
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Calls `on_change` on a background thread each time the file at `path` is written, replaced,
/// created or removed. The file need not exist yet; its directory must.
pub fn watch(path: &Path, on_change: impl FnMut() + Send + 'static) -> io::Result<Watch> {
    let (dir, name) = match (path.parent(), path.file_name()) {
        (Some(dir), Some(name)) if !dir.as_os_str().is_empty() => (dir.to_owned(), name.to_owned()),
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a file path",
            ));
        }
    };
    let (stop_read, stop) = io::pipe()?;
    let watcher = sys::Watcher::new(&dir, path, stop_read)?;
    let file = path.to_owned();
    let thread = std::thread::Builder::new()
        .name("termy-config-watch".into())
        .spawn(move || run(watcher, &file, &name, on_change))?;
    Ok(Watch {
        stop: Some(stop),
        thread: Some(thread),
    })
}

/// Waits for changes to `name` (in the watched directory) or to the file itself, settles each
/// burst, and reports it, until the stop pipe is written or closed.
fn run(
    mut watcher: sys::Watcher,
    file: &Path,
    name: &std::ffi::OsStr,
    mut on_change: impl FnMut(),
) {
    loop {
        match watcher.wait(None, name) {
            Ok(Wake::Changed) => {}
            Ok(Wake::Other | Wake::Timeout) => continue,
            Ok(Wake::Stop) | Err(_) => return,
        }
        let start = std::time::Instant::now();
        let limit = start + SETTLE * 10;
        let mut deadline = start + SETTLE;
        while let Some(left) = deadline.checked_duration_since(std::time::Instant::now()) {
            match watcher.wait(Some(left), name) {
                Ok(Wake::Changed) => deadline = limit.min(std::time::Instant::now() + SETTLE),
                Ok(Wake::Other) => continue,
                Ok(Wake::Timeout) => break,
                Ok(Wake::Stop) | Err(_) => return,
            }
        }
        watcher.rewatch_file(file);
        on_change();
    }
}

#[cfg(target_os = "linux")]
mod sys {
    use super::Wake;
    use std::ffi::{CString, OsStr, c_char, c_int};
    use std::fs::File;
    use std::io::{self, PipeReader, Read};
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;
    use std::time::Duration;

    use crate::pty::unix_sys::{POLLIN, PollFd, poll};

    const IN_CLOEXEC: c_int = 0o2000000;
    const IN_MODIFY: u32 = 0x2;
    const IN_ATTRIB: u32 = 0x4;
    const IN_CLOSE_WRITE: u32 = 0x8;
    const IN_MOVED_FROM: u32 = 0x40;
    const IN_MOVED_TO: u32 = 0x80;
    const IN_CREATE: u32 = 0x100;
    const IN_DELETE: u32 = 0x200;
    const IN_DELETE_SELF: u32 = 0x400;
    const IN_MOVE_SELF: u32 = 0x800;
    const IN_IGNORED: u32 = 0x8000;
    /// `struct inotify_event` before its name: wd, mask, cookie, len.
    const HEADER: usize = 16;

    unsafe extern "C" {
        fn inotify_init1(flags: c_int) -> c_int;
        fn inotify_add_watch(fd: c_int, path: *const c_char, mask: u32) -> c_int;
        fn inotify_rm_watch(fd: c_int, wd: c_int) -> c_int;
    }

    pub struct Watcher {
        inotify: File,
        stop: PipeReader,
        /// The file's own watch descriptor, when it exists (edits through a symlink).
        file_wd: Option<c_int>,
        buf: Vec<u8>,
    }

    impl Watcher {
        pub fn new(dir: &Path, file: &Path, stop: PipeReader) -> io::Result<Watcher> {
            // SAFETY: inotify_init1 takes flags only; a valid fd is owned by the File below.
            let fd = unsafe { inotify_init1(IN_CLOEXEC) };
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: `fd` is a fresh descriptor nothing else owns.
            let inotify = unsafe { File::from_raw_fd(fd) };
            let mut w = Watcher {
                inotify,
                stop,
                file_wd: None,
                buf: vec![0; 4096],
            };
            let dir_mask = IN_CLOSE_WRITE | IN_MOVED_TO | IN_MOVED_FROM | IN_CREATE | IN_DELETE;
            w.add(dir, dir_mask)?;
            w.rewatch_file(file);
            Ok(w)
        }

        fn add(&self, path: &Path, mask: u32) -> io::Result<c_int> {
            let path = CString::new(path.as_os_str().as_bytes())
                .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
            // SAFETY: both pointers are valid for the call; the kernel copies the path.
            let wd = unsafe { inotify_add_watch(self.inotify.as_raw_fd(), path.as_ptr(), mask) };
            if wd < 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(wd)
            }
        }

        /// Watches the file itself (through a symlink, its target), as it is now. The previous
        /// file watch is removed first: after a rename-save it would otherwise stay on the old
        /// inode for as long as that inode lives (a backup file), one more per save.
        pub fn rewatch_file(&mut self, file: &Path) {
            if let Some(old) = self.file_wd.take() {
                // SAFETY: plain syscall; EINVAL (the kernel already dropped it) is harmless.
                unsafe { inotify_rm_watch(self.inotify.as_raw_fd(), old) };
            }
            let mask = IN_CLOSE_WRITE | IN_MODIFY | IN_ATTRIB | IN_DELETE_SELF | IN_MOVE_SELF;
            self.file_wd = self.add(file, mask).ok();
        }

        pub fn wait(&mut self, timeout: Option<Duration>, name: &OsStr) -> io::Result<Wake> {
            let mut fds = [
                PollFd {
                    fd: self.inotify.as_raw_fd(),
                    events: POLLIN,
                    revents: 0,
                },
                PollFd {
                    fd: self.stop.as_raw_fd(),
                    events: POLLIN,
                    revents: 0,
                },
            ];
            let ms = timeout.map_or(-1, |t| t.as_millis().min(i32::MAX as u128) as c_int);
            // SAFETY: `fds` is a valid array of two pollfds for the call.
            let n = unsafe { poll(fds.as_mut_ptr(), 2, ms) };
            if n < 0 {
                let err = io::Error::last_os_error();
                return if err.kind() == io::ErrorKind::Interrupted {
                    Ok(Wake::Other)
                } else {
                    Err(err)
                };
            }
            if n == 0 {
                return Ok(Wake::Timeout);
            }
            if fds[1].revents != 0 {
                return Ok(Wake::Stop);
            }
            let len = self.inotify.read(&mut self.buf)?;
            let mut changed = false;
            let mut at = 0;
            while at + HEADER <= len {
                let field = |i: usize| {
                    let b = &self.buf[at + i..at + i + 4];
                    u32::from_ne_bytes([b[0], b[1], b[2], b[3]])
                };
                let (wd, mask, name_len) = (field(0) as c_int, field(4), field(12) as usize);
                let raw = &self.buf[at + HEADER..(at + HEADER + name_len).min(len)];
                let event_name = &raw[..raw.iter().position(|&b| b == 0).unwrap_or(raw.len())];
                if mask & IN_IGNORED == 0 {
                    changed |= Some(wd) == self.file_wd || event_name == name.as_bytes();
                }
                at += HEADER + name_len;
            }
            Ok(if changed { Wake::Changed } else { Wake::Other })
        }
    }
}

#[cfg(target_os = "macos")]
mod sys {
    use super::Wake;
    use std::ffi::{CString, OsStr, c_int, c_void};
    use std::fs::File;
    use std::io::{self, PipeReader, Read};
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;
    use std::time::Duration;

    use crate::pty::unix_sys::{Kevent, O_CLOEXEC, kevent, kqueue, open};

    #[repr(C)]
    struct Timespec {
        tv_sec: i64,
        tv_nsec: i64,
    }

    const EVFILT_READ: i16 = -1;
    const EVFILT_VNODE: i16 = -4;
    const EV_ADD: u16 = 0x1;
    const EV_CLEAR: u16 = 0x20;
    const NOTE_DELETE: u32 = 0x1;
    const NOTE_WRITE: u32 = 0x2;
    const NOTE_EXTEND: u32 = 0x4;
    const NOTE_ATTRIB: u32 = 0x8;
    const NOTE_RENAME: u32 = 0x20;
    const O_EVTONLY: c_int = 0x8000;

    pub struct Watcher {
        kq: File,
        stop: PipeReader,
        dir: File,
        /// The file, opened for events only, when it exists.
        file: Option<File>,
    }

    fn open_events(path: &Path) -> io::Result<File> {
        let path = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        // SAFETY: `path` is a valid C string; the returned fd is owned by the File below.
        let fd = unsafe { open(path.as_ptr(), O_EVTONLY | O_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fd` is a fresh descriptor nothing else owns.
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    impl Watcher {
        pub fn new(dir: &Path, file: &Path, stop: PipeReader) -> io::Result<Watcher> {
            // SAFETY: kqueue takes no arguments; a valid fd is owned by the File below.
            let kq = unsafe { kqueue() };
            if kq < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: `kq` is a fresh descriptor nothing else owns.
            let kq = unsafe { File::from_raw_fd(kq) };
            let mut w = Watcher {
                kq,
                stop,
                dir: open_events(dir)?,
                file: None,
            };
            w.register(
                w.dir.as_raw_fd(),
                EVFILT_VNODE,
                NOTE_WRITE | NOTE_DELETE | NOTE_RENAME,
            )?;
            w.register(w.stop.as_raw_fd(), EVFILT_READ, 0)?;
            w.rewatch_file(file);
            Ok(w)
        }

        fn register(&self, fd: c_int, filter: i16, fflags: u32) -> io::Result<()> {
            let change = Kevent {
                ident: fd as usize,
                filter,
                flags: EV_ADD | EV_CLEAR,
                fflags,
                data: 0,
                udata: std::ptr::null_mut(),
            };
            // SAFETY: one valid change, no event list.
            let r = unsafe {
                kevent(
                    self.kq.as_raw_fd(),
                    &change,
                    1,
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null(),
                )
            };
            if r < 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        }

        /// Watches the file as it is now; closing the old descriptor drops its registration.
        pub fn rewatch_file(&mut self, file: &Path) {
            self.file = open_events(file).ok();
            if let Some(f) = &self.file {
                let flags = NOTE_WRITE | NOTE_EXTEND | NOTE_ATTRIB | NOTE_DELETE | NOTE_RENAME;
                if self.register(f.as_raw_fd(), EVFILT_VNODE, flags).is_err() {
                    self.file = None;
                }
            }
        }

        pub fn wait(&mut self, timeout: Option<Duration>, _name: &OsStr) -> io::Result<Wake> {
            let mut events: [Kevent; 4] = std::array::from_fn(|_| Kevent {
                ident: 0,
                filter: 0,
                flags: 0,
                fflags: 0,
                data: 0,
                udata: std::ptr::null_mut(),
            });
            let ts = timeout.map(|t| Timespec {
                tv_sec: t.as_secs() as i64,
                tv_nsec: i64::from(t.subsec_nanos()),
            });
            let ts_ptr = ts.as_ref().map_or(std::ptr::null(), |t| {
                (t as *const Timespec).cast::<c_void>()
            });
            // SAFETY: `events` has room for 4 events; `ts_ptr` is null or valid for the call.
            let n = unsafe {
                kevent(
                    self.kq.as_raw_fd(),
                    std::ptr::null(),
                    0,
                    events.as_mut_ptr(),
                    4,
                    ts_ptr,
                )
            };
            if n < 0 {
                let err = io::Error::last_os_error();
                return if err.kind() == io::ErrorKind::Interrupted {
                    Ok(Wake::Other)
                } else {
                    Err(err)
                };
            }
            if n == 0 {
                return Ok(Wake::Timeout);
            }
            let stop = self.stop.as_raw_fd() as usize;
            if events[..n as usize].iter().any(|e| e.ident == stop) {
                let _ = self.stop.read(&mut [0; 1]);
                return Ok(Wake::Stop);
            }
            // A directory write is any entry changing; the next reload reads the file as it is.
            Ok(Wake::Changed)
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod sys {
    use super::Wake;
    use std::ffi::OsStr;
    use std::io::{self, PipeReader};
    use std::path::Path;
    use std::time::Duration;

    pub struct Watcher;

    impl Watcher {
        pub fn new(_dir: &Path, _file: &Path, _stop: PipeReader) -> io::Result<Watcher> {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "config watching is not implemented on this platform",
            ))
        }

        pub fn rewatch_file(&mut self, _file: &Path) {}

        pub fn wait(&mut self, _timeout: Option<Duration>, _name: &OsStr) -> io::Result<Wake> {
            Ok(Wake::Stop)
        }
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
#[path = "watch_tests.rs"]
mod tests;
