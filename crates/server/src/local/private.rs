use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

use super::Access;

unsafe extern "C" {
    fn geteuid() -> u32;
    fn getrlimit(resource: i32, limits: *mut [u64; 2]) -> i32;
}

pub fn file_size_limit() -> io::Result<u64> {
    const RLIMIT_FSIZE: i32 = 1;
    let mut limits = [0; 2];
    // SAFETY: sys/resource.h on supported 64-bit Unix targets uses two u64 rlim_t values.
    if unsafe { getrlimit(RLIMIT_FSIZE, &mut limits) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(limits[0])
}

pub fn uid() -> u32 {
    // SAFETY: geteuid takes no arguments and cannot fail.
    unsafe { geteuid() }
}

pub fn denied(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!("unsafe Termy path: {}", path.display()),
    )
}

pub fn absolute(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

fn mkdir(path: &Path) -> io::Result<()> {
    match DirBuilder::new().mode(0o700).create(path) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        other => other,
    }
}

fn parent(path: &Path, access: Access) -> io::Result<PathBuf> {
    let mut base = path;
    while !base.try_exists()? {
        base = base.parent().ok_or_else(|| denied(path))?;
    }
    let mut parent = base.canonicalize()?;
    let user = uid();
    for ancestor in parent.ancestors() {
        let meta = ancestor.metadata()?;
        if !meta.is_dir()
            || ![user, 0].contains(&meta.uid())
            || meta.mode() & 0o022 != 0 && meta.mode() & 0o1000 == 0
        {
            return Err(denied(ancestor));
        }
    }
    if access == Access::Inspect && base != path {
        return Err(io::ErrorKind::NotFound.into());
    }
    for component in path
        .strip_prefix(base)
        .map_err(|_| denied(path))?
        .components()
    {
        let Component::Normal(name) = component else {
            return Err(denied(path));
        };
        parent.push(name);
        mkdir(&parent)?;
        let meta = fs::symlink_metadata(&parent)?;
        if !meta.is_dir() || meta.uid() != user || meta.mode() & 0o077 != 0 {
            return Err(denied(&parent));
        }
    }
    Ok(parent)
}

fn owned(path: &Path, access: Access) -> io::Result<(PathBuf, u32)> {
    if !path.is_absolute() {
        return Err(denied(path));
    }
    let parent = parent(path.parent().ok_or_else(|| denied(path))?, access)?;
    let path = parent.join(path.file_name().ok_or_else(|| denied(path))?);
    if access == Access::Create {
        mkdir(&path)?;
    }
    let meta = fs::symlink_metadata(&path)?;
    if !meta.is_dir() || meta.uid() != uid() || meta.mode() & 0o022 != 0 {
        return Err(denied(&path));
    }
    Ok((path, meta.mode() & 0o777))
}

pub fn directory(path: &Path, access: Access) -> io::Result<PathBuf> {
    let (path, mode) = owned(path, access)?;
    if mode != 0o700 {
        return Err(denied(&path));
    }
    Ok(path)
}

pub fn state(access: Access) -> io::Result<PathBuf> {
    let base = absolute("XDG_STATE_HOME")
        .or_else(|| absolute("HOME").map(|home| home.join(".local/state")))
        .ok_or_else(|| match access {
            Access::Inspect => io::ErrorKind::NotFound.into(),
            Access::Create => io::Error::other("set HOME or XDG_STATE_HOME to an absolute path"),
        })?;
    let (path, mode) = owned(&base.join("termy"), access)?;
    if mode & 0o700 != 0o700 {
        return Err(denied(&path));
    }
    if access == Access::Create && mode != 0o700 {
        fs::set_permissions(&path, Permissions::from_mode(0o700))?;
    }
    Ok(path)
}

pub fn file(path: &Path, options: &mut OpenOptions) -> io::Result<File> {
    checked_file(path, options, 0o077)
}

pub fn runtime_lock(path: &Path) -> io::Result<File> {
    checked_file(path, OpenOptions::new().write(true).create(true), 0o022)
}

fn checked_file(path: &Path, options: &mut OpenOptions, forbidden: u32) -> io::Result<File> {
    let check = |meta: &fs::Metadata| {
        if meta.is_file()
            && meta.uid() == uid()
            && meta.nlink() == 1
            && meta.mode() & forbidden == 0
        {
            Ok(())
        } else {
            Err(denied(path))
        }
    };
    for _ in 0..2 {
        match fs::symlink_metadata(path) {
            Ok(meta) => check(&meta)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let file = options.mode(0o600).open(path)?;
        let meta = file.metadata()?;
        if meta.nlink() == 0 {
            continue;
        }
        check(&meta)?;
        return Ok(file);
    }
    Err(denied(path))
}
