use std::ffi::OsString;
use std::fs::{self, File, OpenOptions, Permissions, TryLockError};
use std::io::{self, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

pub use std::os::unix::net::UnixStream as Stream;

use super::Access;
use super::private::{self, denied, uid};

unsafe extern "C" {
    fn setsid() -> i32;
}

fn directory(access: Access) -> io::Result<PathBuf> {
    let path = if let Some(dir) = std::env::var_os("TERMY_RUNTIME_DIR") {
        PathBuf::from(dir)
    } else if let Some(base) = private::absolute("XDG_RUNTIME_DIR") {
        base.join("termy")
    } else {
        private::state(access)?.join("run")
    };
    private::directory(&path, access)
}

fn existing_socket(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_socket() && m.uid() == uid() => Ok(true),
        Ok(_) => Err(denied(path)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn connect_in(dir: PathBuf) -> io::Result<Stream> {
    let socket = dir.join("server.sock");
    existing_socket(&socket)?;
    Stream::connect(socket)
}

fn held(file: &File) -> io::Result<bool> {
    match file.try_lock_shared() {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

fn registered() -> io::Result<Stream> {
    let path = private::state(Access::Inspect)?.join("server.endpoint");
    let record = private::file(&path, OpenOptions::new().read(true))?;
    if !held(&record)? {
        return Err(io::ErrorKind::NotFound.into());
    }
    let mut bytes = Vec::new();
    record.take(4096).read_to_end(&mut bytes)?;
    if bytes.is_empty() {
        return Err(io::ErrorKind::NotFound.into());
    }
    let dir = PathBuf::from(OsString::from_vec(bytes));
    connect_in(private::directory(&dir, Access::Inspect)?)
}

fn legacy() -> io::Result<Stream> {
    let dir = PathBuf::from(format!("/tmp/termy-{}", uid()));
    let absent = || io::Error::from(io::ErrorKind::NotFound);
    let dir = private::directory(&dir, Access::Inspect).map_err(|_| absent())?;
    let lock = private::file(&dir.join("server.lock"), OpenOptions::new().read(true))
        .map_err(|_| absent())?;
    if !held(&lock)? {
        return Err(absent());
    }
    let path = dir.join("server.sock");
    let meta = fs::symlink_metadata(&path)?;
    if !meta.file_type().is_socket() || meta.uid() != uid() || meta.mode() & 0o777 != 0o600 {
        return Err(absent());
    }
    Stream::connect(path)
}

pub fn connect() -> io::Result<Stream> {
    let primary = directory(Access::Inspect).and_then(connect_in);
    if std::env::var_os("TERMY_RUNTIME_DIR").is_some()
        || !primary.as_ref().is_err_and(super::absent)
    {
        return primary;
    }
    match registered() {
        Err(e) if super::absent(&e) => legacy(),
        other => other,
    }
}

pub fn detach(command: &mut Command) {
    // SAFETY: setsid is async-signal-safe; the hook touches only the forked child.
    unsafe {
        command.pre_exec(|| {
            if setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        })
    };
}

pub fn timeout(stream: &Stream, duration: Option<Duration>) -> io::Result<()> {
    stream.set_read_timeout(duration)?;
    stream.set_write_timeout(duration)
}

pub fn disconnect(stream: &Stream) {
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

pub struct Listener(UnixListener);

pub struct Guard {
    _lock: File,
    record: Option<File>,
    path: PathBuf,
    device: u64,
    inode: u64,
}

impl Guard {
    fn still_bound(&self) -> bool {
        fs::symlink_metadata(&self.path).is_ok_and(|m| {
            m.file_type().is_socket() && m.dev() == self.device && m.ino() == self.inode
        })
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        if self.still_bound() {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub fn wake_listener(guard: &Guard) -> io::Result<()> {
    if !guard.still_bound() {
        return Err(io::ErrorKind::NotFound.into());
    }
    Stream::connect(&guard.path).map(drop)
}

fn acquire(lock: &File) -> io::Result<()> {
    let deadline = Instant::now() + super::START_TIMEOUT;
    let mut delay = Duration::from_millis(2);
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(()),
            Err(TryLockError::WouldBlock) => {
                if Instant::now() >= deadline || !connect().is_err_and(|e| super::absent(&e)) {
                    return Err(io::ErrorKind::AddrInUse.into());
                }
                std::thread::sleep(delay);
                delay = (delay * 2).min(Duration::from_millis(50));
            }
            Err(TryLockError::Error(e)) => return Err(e),
        }
    }
}

impl Listener {
    pub fn bind() -> io::Result<(Self, Guard)> {
        let dir = directory(Access::Create)?;
        let record = if std::env::var_os("TERMY_RUNTIME_DIR").is_none() {
            let path = private::state(Access::Create)?.join("server.endpoint");
            let record = private::file(&path, OpenOptions::new().write(true).create(true))?;
            acquire(&record)?;
            match legacy() {
                Ok(_) => return Err(io::ErrorKind::AddrInUse.into()),
                Err(e) if super::absent(&e) => {}
                Err(e) => return Err(e),
            }
            Some(record)
        } else {
            None
        };
        let lock_path = dir.join("server.lock");
        if let Ok(m) = fs::symlink_metadata(&lock_path)
            && (!m.is_file() || m.uid() != uid() || m.nlink() != 1 || m.mode() & 0o022 != 0)
        {
            return Err(denied(&lock_path));
        }
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(lock_path)?;
        acquire(&lock)?;
        let path = dir.join("server.sock");
        if existing_socket(&path)? {
            match Stream::connect(&path) {
                Err(e) if super::absent(&e) => fs::remove_file(&path)?,
                Err(e) => return Err(e),
                Ok(_) => return Err(io::ErrorKind::AddrInUse.into()),
            }
        }
        let listener = UnixListener::bind(&path)?;
        let meta = fs::symlink_metadata(&path)?;
        let mut guard = Guard {
            _lock: lock,
            record,
            path,
            device: meta.dev(),
            inode: meta.ino(),
        };
        fs::set_permissions(&guard.path, Permissions::from_mode(0o600))?;
        if let Some(record) = &mut guard.record {
            record.set_len(0)?;
            record.write_all(dir.as_os_str().as_bytes())?;
        }
        Ok((Self(listener), guard))
    }

    pub fn accept(&mut self) -> io::Result<Stream> {
        self.0.accept().map(|(stream, _)| stream)
    }
}
