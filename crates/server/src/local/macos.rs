//! The host's launch on macOS. TCC, which runs the privacy prompts and keeps their grants, charges
//! a process's requests to its responsible process. A child inherits that from its parent unless
//! its spawn disclaims it. Every pane is forked from the host, so the host must be responsible for
//! itself. Otherwise programs in Termy get the permissions of whatever started the host (another
//! terminal running `termy ctl`) or of an app process that has since quit or restarted to update.
//! When disclaimed, the host is Termy.app's own executable, so TCC names Termy, shows its usage
//! strings and applies its grants, Full Disk Access included, to every pane. Outside a bundle (a
//! development build) the host keeps its parent's responsibility, as before.
//!
//! Disclaiming needs `posix_spawn` (`std::process::Command` forks once a pre-exec hook such as
//! `setsid` is set), with the same private libSystem call iTerm2 and LLDB use.

use std::ffi::{CString, OsStr, c_char, c_int, c_short, c_void};
use std::io::{self, PipeReader};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;
use std::ptr;

const POSIX_SPAWN_SETSIGDEF: c_short = 0x0004;
const POSIX_SPAWN_SETSIGMASK: c_short = 0x0008;
const POSIX_SPAWN_SETSID: c_short = 0x0400;
const POSIX_SPAWN_CLOEXEC_DEFAULT: c_short = 0x4000;
const O_RDONLY: c_int = 0;
const O_WRONLY: c_int = 1;
const DEV_NULL: &std::ffi::CStr = c"/dev/null";

type RawAttr = *mut c_void;
type RawActions = *mut c_void;

unsafe extern "C" {
    fn posix_spawnattr_init(attr: *mut RawAttr) -> c_int;
    fn posix_spawnattr_destroy(attr: *mut RawAttr) -> c_int;
    fn posix_spawnattr_setflags(attr: *mut RawAttr, flags: c_short) -> c_int;
    fn posix_spawnattr_setsigmask(attr: *mut RawAttr, mask: *const u32) -> c_int;
    fn posix_spawnattr_setsigdefault(attr: *mut RawAttr, set: *const u32) -> c_int;
    fn responsibility_spawnattrs_setdisclaim(attr: *mut RawAttr, disclaim: c_int) -> c_int;
    fn posix_spawn_file_actions_init(actions: *mut RawActions) -> c_int;
    fn posix_spawn_file_actions_destroy(actions: *mut RawActions) -> c_int;
    fn posix_spawn_file_actions_addopen(
        actions: *mut RawActions,
        fd: c_int,
        path: *const c_char,
        flags: c_int,
        mode: u16,
    ) -> c_int;
    fn posix_spawn_file_actions_adddup2(actions: *mut RawActions, fd: c_int, to: c_int) -> c_int;
    fn posix_spawn(
        pid: *mut c_int,
        path: *const c_char,
        actions: *const RawActions,
        attr: *const RawAttr,
        argv: *const *mut c_char,
        envp: *const *mut c_char,
    ) -> c_int;
    fn waitpid(pid: c_int, status: *mut c_int, options: c_int) -> c_int;
}

fn check(code: c_int) -> io::Result<()> {
    match code {
        0 => Ok(()),
        code => Err(io::Error::from_raw_os_error(code)),
    }
}

struct Attr(RawAttr);

impl Attr {
    fn new() -> io::Result<Self> {
        let mut raw = ptr::null_mut();
        // SAFETY: init fills in the pointer it is given.
        check(unsafe { posix_spawnattr_init(&mut raw) })?;
        Ok(Self(raw))
    }
}

impl Drop for Attr {
    fn drop(&mut self) {
        // SAFETY: initialized by `Attr::new` and destroyed once.
        unsafe { posix_spawnattr_destroy(&mut self.0) };
    }
}

struct Actions(RawActions);

impl Actions {
    fn new() -> io::Result<Self> {
        let mut raw = ptr::null_mut();
        // SAFETY: init fills in the pointer it is given.
        check(unsafe { posix_spawn_file_actions_init(&mut raw) })?;
        Ok(Self(raw))
    }
}

impl Drop for Actions {
    fn drop(&mut self) {
        // SAFETY: initialized by `Actions::new` and destroyed once.
        unsafe { posix_spawn_file_actions_destroy(&mut self.0) };
    }
}

/// Starts `termy ARGS` in a new session with stdin and stderr on /dev/null, returning its stdout
/// and a call that reaps it and reports whether it exited with status 0.
pub fn start(args: &[&str]) -> io::Result<(PipeReader, impl FnOnce() -> bool + Send + 'static)> {
    // Resolved so the CLI linked at ~/.local/bin/termy starts the host from inside the bundle.
    let exe = std::env::current_exe()?.canonicalize()?;
    let path = CString::new(exe.as_os_str().as_bytes())?;
    let mut argv = vec![path.clone()];
    for arg in args {
        argv.push(CString::new(*arg)?);
    }
    let mut env = Vec::new();
    for (key, value) in std::env::vars_os() {
        let mut entry = key.into_vec();
        entry.push(b'=');
        entry.extend_from_slice(value.as_bytes());
        env.push(CString::new(entry)?);
    }
    let argv = pointers(&argv);
    let env = pointers(&env);

    let (reader, writer) = io::pipe()?;
    let mut attr = Attr::new()?;
    let mut actions = Actions::new()?;
    let none = 0u32;
    let all = u32::MAX;
    // SAFETY: attr and actions are initialized; every pointer outlives the posix_spawn call.
    let pid = unsafe {
        check(posix_spawnattr_setflags(
            &mut attr.0,
            POSIX_SPAWN_SETSID
                | POSIX_SPAWN_SETSIGMASK
                | POSIX_SPAWN_SETSIGDEF
                | POSIX_SPAWN_CLOEXEC_DEFAULT,
        ))?;
        check(posix_spawnattr_setsigmask(&mut attr.0, &none))?;
        check(posix_spawnattr_setsigdefault(&mut attr.0, &all))?;
        if bundled(&exe) {
            check(responsibility_spawnattrs_setdisclaim(&mut attr.0, 1))?;
        }
        check(posix_spawn_file_actions_adddup2(
            &mut actions.0,
            writer.as_raw_fd(),
            1,
        ))?;
        check(posix_spawn_file_actions_addopen(
            &mut actions.0,
            0,
            DEV_NULL.as_ptr(),
            O_RDONLY,
            0,
        ))?;
        check(posix_spawn_file_actions_addopen(
            &mut actions.0,
            2,
            DEV_NULL.as_ptr(),
            O_WRONLY,
            0,
        ))?;
        let mut pid = 0;
        check(posix_spawn(
            &mut pid,
            path.as_ptr(),
            &actions.0,
            &attr.0,
            argv.as_ptr(),
            env.as_ptr(),
        ))?;
        pid
    };
    drop(writer);
    Ok((reader, move || exited_cleanly(pid)))
}

fn pointers(strings: &[CString]) -> Vec<*mut c_char> {
    strings
        .iter()
        .map(|s| s.as_ptr().cast_mut())
        .chain([ptr::null_mut()])
        .collect()
}

fn exited_cleanly(pid: c_int) -> bool {
    let mut status = 0;
    loop {
        // SAFETY: waits for our own child; status is a valid out pointer.
        if unsafe { waitpid(pid, &mut status, 0) } == pid {
            return status & 0x7f == 0 && (status >> 8) & 0xff == 0;
        }
        if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return false;
        }
    }
}

/// Whether `exe` is a bundle's executable: `X.app/Contents/MacOS/exe` beside its Info.plist.
fn bundled(exe: &Path) -> bool {
    exe.parent()
        .filter(|dir| dir.file_name() == Some(OsStr::new("MacOS")))
        .and_then(Path::parent)
        .is_some_and(|contents| {
            contents.file_name() == Some(OsStr::new("Contents"))
                && contents.join("Info.plist").is_file()
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Read;

    #[test]
    fn only_a_bundle_executable_is_bundled() {
        let root = std::env::temp_dir().join(format!("termy-bundled-{}", std::process::id()));
        let macos = root.join("Termy.app/Contents/MacOS");
        fs::create_dir_all(&macos).unwrap();
        let exe = macos.join("termy");
        assert!(!bundled(&exe), "no Info.plist yet");
        fs::write(root.join("Termy.app/Contents/Info.plist"), "").unwrap();
        assert!(bundled(&exe));
        assert!(!bundled(&root.join("Termy.app/Contents/termy")));
        assert!(!bundled(Path::new("/usr/local/bin/termy")));
        fs::remove_dir_all(root).unwrap();
    }

    // The test binary stands in for termy: libtest prints its summary on stdout.
    #[test]
    fn pipes_stdout_and_reports_the_exit_status() {
        let (mut out, wait) = start(&["--exact", "no::such::test"]).unwrap();
        let mut text = String::new();
        out.read_to_string(&mut text).unwrap();
        assert!(text.contains("0 passed"), "{text}");
        assert!(wait());

        let (mut out, wait) = start(&["--no-such-flag"]).unwrap();
        out.read_to_string(&mut text).unwrap();
        assert!(!wait());
    }
}
