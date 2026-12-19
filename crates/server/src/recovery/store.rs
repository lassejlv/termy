use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use crate::local::{self, Access};

const LIMIT: u64 = 1 << 20;

fn path(access: Access) -> io::Result<PathBuf> {
    #[cfg(unix)]
    let dir = local::private::state(access)?;
    #[cfg(windows)]
    let dir = {
        let dir = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or_else(|| io::Error::other("no local application data folder"))?
            .join("Termy");
        if access == Access::Create {
            fs::create_dir_all(&dir)?;
        }
        dir
    };
    Ok(dir.join(local::state_name("workspace", "bin")))
}

pub(super) fn clear() {
    if let Ok(path) = path(Access::Inspect) {
        let _ = fs::remove_file(path.with_extension("next"));
        let _ = fs::remove_file(path);
    }
}

fn open(path: &Path) -> io::Result<File> {
    #[cfg(unix)]
    {
        local::private::file(path, fs::OpenOptions::new().read(true))
    }
    #[cfg(windows)]
    {
        if !path.symlink_metadata()?.is_file() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let file = File::open(path)?;
        local::verify_file(&file)?;
        Ok(file)
    }
}

pub(super) fn load() -> io::Result<Vec<u8>> {
    let file = open(&path(Access::Inspect)?)?;
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}

pub(super) fn write(bytes: &[u8]) -> io::Result<()> {
    let path = path(Access::Create)?;
    let next = path.with_extension("next");
    let _ = fs::remove_file(&next);
    #[cfg(unix)]
    let mut file = {
        if bytes.len() as u64 > local::private::file_size_limit()? {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        local::private::file(&next, fs::OpenOptions::new().write(true).create_new(true))?
    };
    #[cfg(windows)]
    let mut file = local::create_private(&next)?;
    let result = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = result.and_then(|()| fs::rename(&next, path));
    if result.is_err() {
        let _ = fs::remove_file(next);
    }
    result
}
