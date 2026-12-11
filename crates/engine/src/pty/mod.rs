//! Child processes on a pseudo-terminal: `posix_openpt` on Unix, ConPTY on Windows. Both
//! back ends expose the same [`Pty`] API; the raw OS bindings are declared by hand in
//! `unix_sys.rs` and `windows_sys.rs`.

#[cfg(unix)]
mod unix;
#[cfg(unix)]
mod unix_exit;
#[cfg(unix)]
mod unix_shell;
#[cfg(unix)]
pub(crate) mod unix_sys;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) mod windows_sys;

use std::path::PathBuf;

#[cfg(unix)]
pub use unix::{Pty, default_shell, process_name};
#[cfg(all(unix, test))]
pub(crate) use unix_exit::without_kernel_exit_fd;
#[cfg(windows)]
pub use windows::{Pty, default_shell, process_name};

const IDENTITY: [(&str, &str); 2] = [
    ("TERM_PROGRAM", "Termy"),
    ("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION")),
];

/// What to run and how big the terminal is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PtyOptions {
    /// Program to run; `None` runs [`default_shell`] (as a login shell on Unix).
    pub program: Option<String>,
    pub args: Vec<String>,
    /// Extra environment, applied after `TERM`, `COLORTERM` and `TERMY` but before
    /// `TERM_PROGRAM` and `TERM_PROGRAM_VERSION`, which always identify this build.
    pub env: Vec<(String, String)>,
    /// Working directory; `None` uses `$HOME` (`%USERPROFILE%` on Windows) when it exists.
    pub cwd: Option<PathBuf>,
    pub cols: u16,
    pub rows: u16,
}

impl Default for PtyOptions {
    fn default() -> Self {
        PtyOptions {
            program: None,
            args: Vec::new(),
            env: Vec::new(),
            cwd: None,
            cols: 80,
            rows: 24,
        }
    }
}

#[cfg(all(test, unix))]
pub(crate) mod unix_tests;
#[cfg(all(test, windows))]
mod windows_tests;
