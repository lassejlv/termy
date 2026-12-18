use std::ffi::OsString;
use std::fs::{self, File, OpenOptions, Permissions, TryLockError};
use std::io::{self, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub use std::os::unix::net::UnixStream as Stream;

use super::Access;
use super::private::{self, denied, uid};

fn directory(access: Access) -> io::Result<PathBuf> {
    let path = if let Some(dir) = std::env::var_os("TERMY_RUNTIME_DIR") {
        PathBuf::from(dir)
    } else if let Some(base) = private::absolute("XDG_RUNTIME_DIR")
        && base.try_exists()?
    {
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
    let mut reader = (&record).take(4096);
    let mut pid = [0; 4];
    let mut id = [0; 16];
    reader.read_exact(&mut pid)?;
    reader.read_exact(&mut id)?;
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes)?;
    let dir = PathBuf::from(OsString::from_vec(bytes));
    let result = private::directory(&dir, Access::Inspect)
        .and_then(|dir| connect_bound(&dir.join("server.sock"), id));
    if !held(&record)? {
        return Err(io::ErrorKind::ConnectionAborted.into());
    }
    match result {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Err(io::Error::other(format!(
            "Termy server (pid {}) lost its private socket; refusing to use a replacement",
            u32::from_le_bytes(pid)
        ))),
        other => other,
    }
}

fn legacy_in(dir: &Path) -> io::Result<Stream> {
    let absent = || io::Error::from(io::ErrorKind::NotFound);
    let skip_untrusted = |e: io::Error| match e.kind() {
        io::ErrorKind::PermissionDenied | io::ErrorKind::NotADirectory => absent(),
        _ => e,
    };
    let dir = private::directory(dir, Access::Inspect).map_err(skip_untrusted)?;
    let lock = private::file(&dir.join("server.lock"), OpenOptions::new().read(true))
        .map_err(skip_untrusted)?;
    if !held(&lock)? {
        return Err(absent());
    }
    let path = dir.join("server.sock");
    let meta = fs::symlink_metadata(&path)?;
    if !meta.file_type().is_socket() || meta.uid() != uid() || meta.mode() & 0o777 != 0o600 {
        return Err(absent());
    }
    connect_bound(&path, socket_id(&meta))
}

fn legacy() -> io::Result<Stream> {
    #[cfg(target_os = "linux")]
    match legacy_in(&PathBuf::from(format!("/run/user/{}/termy", uid()))) {
        Err(e) if super::absent(&e) => {}
        other => return other,
    }
    legacy_in(&PathBuf::from(format!("/tmp/termy-{}", uid())))
}

pub fn connect() -> io::Result<Stream> {
    let isolated = std::env::var_os("TERMY_RUNTIME_DIR").is_some();
    if !isolated {
        match registered() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            other => return other,
        }
    }
    let primary = directory(Access::Inspect).and_then(|dir| {
        let socket = dir.join("server.sock");
        existing_socket(&socket)?;
        Stream::connect(socket)
    });
    match primary {
        Err(e) if !isolated && super::absent(&e) => legacy(),
        other => other,
    }
}

#[cfg(not(target_os = "macos"))]
pub fn detach(command: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;

    unsafe extern "C" {
        fn setsid() -> i32;
    }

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
    active: Option<File>,
    election: Option<File>,
    path: PathBuf,
    id: [u8; 16],
}

fn socket_id(meta: &fs::Metadata) -> [u8; 16] {
    let mut id = [0; 16];
    id[..8].copy_from_slice(&meta.dev().to_le_bytes());
    id[8..].copy_from_slice(&meta.ino().to_le_bytes());
    id
}

fn still_bound(path: &Path, id: [u8; 16]) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|m| m.file_type().is_socket() && m.uid() == uid() && socket_id(&m) == id)
}

fn connect_bound(path: &Path, id: [u8; 16]) -> io::Result<Stream> {
    if !still_bound(path, id) {
        return Err(io::ErrorKind::NotFound.into());
    }
    let stream = Stream::connect(path)?;
    if !still_bound(path, id) {
        return Err(io::ErrorKind::NotFound.into());
    }
    Ok(stream)
}

fn elect() -> io::Result<Option<File>> {
    if std::env::var_os("TERMY_RUNTIME_DIR").is_some() {
        return Ok(None);
    }
    let state = private::state(Access::Create)?;
    let election = File::open(&state)?;
    acquire(&election)?;
    match legacy() {
        Ok(_) => return Err(io::ErrorKind::AddrInUse.into()),
        Err(e) if super::absent(&e) => {}
        Err(e) => return Err(e),
    }
    Ok(Some(election))
}

fn publish(dir: &Path, id: [u8; 16]) -> io::Result<File> {
    let pid = std::process::id().to_le_bytes();
    let path = dir.as_os_str().as_bytes();
    if (pid.len() + id.len() + path.len()) as u64 > private::file_size_limit()? {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    let state = private::state(Access::Inspect)?;
    let pending = state.join("server.endpoint.next");
    let mut active = private::file(&pending, OpenOptions::new().write(true).create(true))?;
    acquire(&active)?;
    active.set_len(0)?;
    active.write_all(&pid)?;
    active.write_all(&id)?;
    active.write_all(path)?;
    fs::rename(pending, state.join("server.endpoint"))?;
    Ok(active)
}

impl Drop for Guard {
    fn drop(&mut self) {
        drop(self.active.take());
        if still_bound(&self.path, self.id) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub fn wake_listener(guard: &Guard) -> io::Result<()> {
    connect_bound(&guard.path, guard.id).map(drop)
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
        let election = elect()?;
        let lock = private::runtime_lock(&dir.join("server.lock"))?;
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
            active: None,
            election,
            path,
            id: socket_id(&meta),
        };
        fs::set_permissions(&guard.path, Permissions::from_mode(0o600))?;
        if guard.election.is_some() {
            guard.active = Some(publish(&dir, guard.id)?);
        }
        Ok((Self(listener), guard))
    }

    pub fn accept(&mut self) -> io::Result<Stream> {
        self.0.accept().map(|(stream, _)| stream)
    }
}
