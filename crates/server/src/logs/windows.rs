use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::RawHandle;
use std::path::{Path, PathBuf};

use crate::local::Access;

pub(super) fn state(access: Access) -> io::Result<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| io::Error::other("no local application data folder"))?;
    let path = base.join("Termy").join("Logs");
    if access == Access::Create {
        fs::create_dir_all(&path)?;
    }
    Ok(path)
}

pub(super) fn file(path: &Path, options: &mut OpenOptions) -> io::Result<File> {
    if let Ok(meta) = fs::symlink_metadata(path)
        && !meta.is_file()
    {
        return Err(io::Error::other("unsafe Termy log path"));
    }
    options.open(path)
}

unsafe extern "system" {
    fn FindFirstChangeNotificationW(path: *const u16, subtree: i32, filter: u32) -> RawHandle;
    fn FindNextChangeNotification(handle: RawHandle) -> i32;
    fn FindCloseChangeNotification(handle: RawHandle) -> i32;
    fn WaitForSingleObject(handle: RawHandle, milliseconds: u32) -> u32;
}

pub(super) struct Watch(RawHandle);

impl Watch {
    pub(super) fn new(path: &Path) -> io::Result<Self> {
        let dir: Vec<u16> = path
            .parent()
            .expect("log directory")
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect();
        const NAME_SIZE_WRITE: u32 = 0x01 | 0x08 | 0x10;
        // SAFETY: dir is NUL-terminated and live until the call returns.
        let handle = unsafe { FindFirstChangeNotificationW(dir.as_ptr(), 0, NAME_SIZE_WRITE) };
        if handle.addr() == usize::MAX {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(handle))
    }

    pub(super) fn wait(&self) -> io::Result<()> {
        // SAFETY: we own this live notification and re-arm it only after a signaled wait.
        unsafe {
            if WaitForSingleObject(self.0, u32::MAX) != 0 || FindNextChangeNotification(self.0) == 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        // SAFETY: the sole owner closes this change notification once.
        unsafe { FindCloseChangeNotification(self.0) };
    }
}
