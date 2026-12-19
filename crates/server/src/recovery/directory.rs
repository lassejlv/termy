use std::path::{Path, PathBuf};

use crate::pane::Pane;

pub(super) fn verified(pane: &Pane) -> Option<PathBuf> {
    if !pane.process.is_alive() {
        return None;
    }
    #[cfg(target_os = "linux")]
    let path = std::fs::read_link(format!("/proc/{}/cwd", pane.process.pid())).ok()?;
    #[cfg(target_os = "linux")]
    if path.as_os_str().as_encoded_bytes().ends_with(b" (deleted)") {
        return None;
    }
    #[cfg(target_os = "macos")]
    let path = process_directory(pane.process.pid())?;
    #[cfg(windows)]
    let path = pane.cwd.as_ref().filter(|p| p.is_dir())?.clone();
    valid(&path).then_some(path)
}

pub(super) fn available(path: &Path) -> bool {
    #[cfg(unix)]
    if !path.canonicalize().is_ok_and(|current| current == path) {
        return false;
    }
    path.is_dir()
}

pub(super) fn valid(path: &Path) -> bool {
    #[cfg(windows)]
    if !matches!(path.components().next(), Some(std::path::Component::Prefix(p))
        if matches!(p.kind(), std::path::Prefix::Disk(_)))
    {
        return false;
    }
    path.is_absolute()
        && path
            .to_str()
            .is_some_and(|s| s.len() <= 4096 && !s.contains('\0'))
}

#[cfg(target_os = "macos")]
fn process_directory(pid: u32) -> Option<PathBuf> {
    use std::ffi::{CStr, OsStr};
    use std::os::unix::ffi::OsStrExt;

    const PROC_PIDVNODEPATHINFO: i32 = 9;
    #[repr(C)]
    struct VnodeInfoPath {
        info: [u64; 19],
        path: [u8; 1024],
    }
    unsafe extern "C" {
        fn proc_pidinfo(
            pid: i32,
            flavor: i32,
            arg: u64,
            buffer: *mut std::ffi::c_void,
            size: i32,
        ) -> i32;
    }
    let mut paths = [const {
        VnodeInfoPath {
            info: [0; 19],
            path: [0; 1024],
        }
    }; 2];
    let size = size_of_val(&paths) as i32;
    // SAFETY: proc_vnodepathinfo contains the current and root vnode_info_path, each a
    // 152-byte vnode_info followed by MAXPATHLEN bytes. The whole buffer is writable.
    let read = unsafe {
        proc_pidinfo(
            pid.try_into().ok()?,
            PROC_PIDVNODEPATHINFO,
            0,
            paths.as_mut_ptr().cast(),
            size,
        )
    };
    if read != size {
        return None;
    }
    let path = CStr::from_bytes_until_nul(&paths[0].path).ok()?;
    Some(OsStr::from_bytes(path.to_bytes()).into())
}
