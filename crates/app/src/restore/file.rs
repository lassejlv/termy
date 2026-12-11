use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;
use std::time::Duration;

use super::MAX_BYTES;

#[cfg(unix)]
fn private(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    unsafe extern "C" {
        fn geteuid() -> u32;
    }
    // SAFETY: geteuid takes no arguments.
    meta.uid() == unsafe { geteuid() } && meta.mode() & 0o077 == 0
}

#[cfg(windows)]
fn private(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    meta.file_attributes() & 0x400 == 0
}

fn directory(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() || !private(&meta) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

pub(super) fn consume(path: &Path) -> Option<String> {
    directory(path.parent()?).ok()?;
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || !private(&meta) {
        return None;
    }
    let file = File::open(path).ok()?;
    fs::remove_file(path).ok()?;
    if meta.len() > MAX_BYTES as u64
        || meta.modified().ok()?.elapsed().ok()? > Duration::from_secs(30 * 86400)
    {
        return None;
    }
    let mut text = String::new();
    file.take(MAX_BYTES as u64 + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() <= MAX_BYTES).then_some(text)
}

pub(super) fn write(path: &Path, text: &str) -> io::Result<()> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let mut dirs = fs::DirBuilder::new();
    let mut file = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        dirs.mode(0o700);
        file.mode(0o600);
    }
    dirs.recursive(true).create(parent)?;
    directory(parent)?;
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut out = file.write(true).create_new(true).open(&tmp)?;
    let result = (|| {
        out.write_all(text.as_bytes())?;
        out.sync_all()?;
        drop(out);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}
