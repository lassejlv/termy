use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

pub use std::os::unix::net::UnixStream as Stream;

unsafe extern "C" {
    fn geteuid() -> u32;
    fn setsid() -> i32;
}

fn uid() -> u32 {
    // SAFETY: geteuid takes no arguments and cannot fail.
    unsafe { geteuid() }
}

fn denied(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!("unsafe Termy runtime path: {}", path.display()),
    )
}

fn directory() -> io::Result<PathBuf> {
    let user = uid();
    let path = if let Some(dir) = std::env::var_os("TERMY_RUNTIME_DIR") {
        PathBuf::from(dir)
    } else if let Some(base) = std::env::var_os("XDG_RUNTIME_DIR").filter(|s| !s.is_empty()) {
        PathBuf::from(base).join("termy")
    } else {
        PathBuf::from(format!("/tmp/termy-{user}"))
    };
    if !path.is_absolute() {
        return Err(denied(&path));
    }
    let parent = path.parent().ok_or_else(|| denied(&path))?.canonicalize()?;
    for ancestor in parent.ancestors() {
        let meta = ancestor.metadata()?;
        if ![user, 0].contains(&meta.uid()) || meta.mode() & 0o022 != 0 && meta.mode() & 0o1000 == 0
        {
            return Err(denied(ancestor));
        }
    }
    let path = parent.join(path.file_name().ok_or_else(|| denied(&path))?);
    if let Err(e) = DirBuilder::new().mode(0o700).create(&path)
        && e.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(e);
    }
    let meta = fs::symlink_metadata(&path)?;
    if !meta.is_dir() || meta.uid() != user || meta.mode() & 0o777 != 0o700 {
        return Err(denied(&path));
    }
    Ok(path)
}

fn existing_socket(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_socket() && m.uid() == uid() => Ok(true),
        Ok(_) => Err(denied(path)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

pub fn connect() -> io::Result<Stream> {
    let socket = directory()?.join("server.sock");
    existing_socket(&socket)?;
    Stream::connect(socket)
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
    path: PathBuf,
}

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

impl Listener {
    pub fn bind() -> io::Result<(Self, Guard)> {
        let dir = directory()?;
        let lock_path = dir.join("server.lock");
        if let Ok(m) = fs::symlink_metadata(&lock_path)
            && (!m.is_file() || m.uid() != uid())
        {
            return Err(denied(&lock_path));
        }
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(lock_path)?;
        let deadline = Instant::now() + super::START_TIMEOUT;
        let mut delay = Duration::from_millis(2);
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(std::fs::TryLockError::WouldBlock) => {
                    if Instant::now() >= deadline || !connect().is_err_and(|e| super::absent(&e)) {
                        return Err(io::ErrorKind::AddrInUse.into());
                    }
                    std::thread::sleep(delay);
                    delay = (delay * 2).min(Duration::from_millis(50));
                }
                Err(std::fs::TryLockError::Error(e)) => return Err(e),
            }
        }
        let path = dir.join("server.sock");
        if existing_socket(&path)? {
            match Stream::connect(&path) {
                Err(e) if super::absent(&e) => fs::remove_file(&path)?,
                Err(e) => return Err(e),
                Ok(_) => return Err(io::ErrorKind::AddrInUse.into()),
            }
        }
        let listener = UnixListener::bind(&path)?;
        let guard = Guard { _lock: lock, path };
        fs::set_permissions(&guard.path, Permissions::from_mode(0o600))?;
        Ok((Self(listener), guard))
    }

    pub fn accept(&mut self) -> io::Result<Stream> {
        self.0.accept().map(|(stream, _)| stream)
    }
}
