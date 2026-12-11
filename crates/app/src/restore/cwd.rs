use std::path::{Path, PathBuf};

use crate::backend::Backend;
use crate::pane::Pane;

pub(super) fn local(value: &str) -> Option<PathBuf> {
    let path = Path::new(value);
    if value.len() > 4096
        || !path.is_absolute()
        || value.starts_with("//")
        || value.starts_with("\\\\")
        || value.contains("://")
        || value.chars().any(char::is_control)
        || path
            .components()
            .any(|p| p == std::path::Component::ParentDir)
    {
        return None;
    }
    #[cfg(windows)]
    if !local_drive(path) {
        return None;
    }
    path.is_dir().then(|| path.to_owned())
}

pub(super) fn directory(pane: &Pane) -> Option<PathBuf> {
    let path = match &pane.backend {
        #[cfg(unix)]
        Backend::Live(session) => shell_dir(session.pid())?,
        #[cfg(windows)]
        Backend::Live(_) => pane.cwd.clone()?,
        Backend::Pending => pane.cwd.clone()?,
        Backend::Local(_) => return None,
    };
    local(path.to_str()?)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn shell_dir(pid: u32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

#[cfg(target_os = "macos")]
fn shell_dir(pid: u32) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;

    #[link(name = "proc")]
    unsafe extern "C" {
        fn proc_pidinfo(pid: i32, flavor: i32, arg: u64, buf: *mut u8, size: i32) -> i32;
    }
    const PROC_PIDVNODEPATHINFO: i32 = 9;
    let mut info = [0u8; 2352];
    let len = info.len() as i32;
    // SAFETY: sys/proc_info.h's proc_vnodepathinfo holds two 1176-byte vnode_info_path records.
    if unsafe { proc_pidinfo(pid as i32, PROC_PIDVNODEPATHINFO, 0, info.as_mut_ptr(), len) } != len
    {
        return None;
    }
    let path = std::ffi::CStr::from_bytes_until_nul(&info[152..1176]).ok()?;
    Some(std::ffi::OsStr::from_bytes(path.to_bytes()).into())
}

#[cfg(windows)]
fn local_drive(path: &Path) -> bool {
    use std::path::{Component, Prefix};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDriveTypeW(root: *const u16) -> u32;
    }
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return false;
    };
    let root = [letter as u16, 58, 92, 0];
    // SAFETY: a NUL-terminated drive root. Exclude network and unknown drives.
    matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3 | 6)
}
