//! Resolution of the user's login shell.

use std::env;
use std::ffi::{CStr, OsStr, c_char};
use std::mem::MaybeUninit;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::ptr;

use super::unix_sys as sys;

/// `$SHELL`, else the shell in the user's passwd entry, else `/bin/sh`.
pub fn default_shell() -> PathBuf {
    match env::var_os("SHELL") {
        Some(shell) if !shell.is_empty() => PathBuf::from(shell),
        _ => passwd_shell().unwrap_or_else(|| PathBuf::from("/bin/sh")),
    }
}

fn passwd_shell() -> Option<PathBuf> {
    let mut buf: Vec<c_char> = vec![0; 1024];
    loop {
        let mut pwd = MaybeUninit::<sys::Passwd>::uninit();
        let mut result: *mut sys::Passwd = ptr::null_mut();
        // SAFETY: every pointer is valid for the call and `buf.len()` is its true length.
        let rc = unsafe {
            sys::getpwuid_r(
                sys::getuid(),
                pwd.as_mut_ptr(),
                buf.as_mut_ptr(),
                buf.len(),
                &mut result,
            )
        };
        if rc == sys::ERANGE && buf.len() < 1 << 20 {
            buf.resize(buf.len() * 4, 0);
            continue;
        }
        if rc != 0 || result.is_null() {
            return None;
        }
        // SAFETY: getpwuid_r succeeded, so `pwd` is initialised and its strings point into `buf`.
        let shell = unsafe { pwd.assume_init_ref().pw_shell };
        if shell.is_null() {
            return None;
        }
        // SAFETY: `pw_shell` is a NUL-terminated string inside `buf`, which outlives this borrow.
        let bytes = unsafe { CStr::from_ptr(shell) }.to_bytes();
        return (!bytes.is_empty()).then(|| PathBuf::from(OsStr::from_bytes(bytes)));
    }
}
