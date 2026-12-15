//! What Termy asks of the operating system besides its windows: where it keeps state and
//! logs, the window placements it remembers, the crash log, launches and `termy://` links
//! handed to the running instance, being the default terminal, system notifications and the
//! process's own CPU and memory.

#[cfg(unix)]
pub mod cli;
pub mod crash;
pub mod default_terminal;
pub mod launch;
pub mod placement;
pub mod stats;
pub mod system_notify;

use std::io;
use std::path::{Path, PathBuf};

/// The app's reverse-DNS id: its bundle id on macOS, its desktop entry on Linux, its
/// AppUserModelID on Windows.
pub const APP_ID: &str = "com.lassevestergaard.termy";
/// The running version, as tagged on GitHub without the `v`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Where releases are published.
pub const REPO: &str = "lassejlv/termy";

/// The folders Termy keeps its files in for `os`, given the environment.
#[derive(Debug, PartialEq)]
pub struct Dirs {
    /// What persists between launches: window placements, the update check.
    pub state: PathBuf,
    /// Crash reports.
    pub logs: PathBuf,
}

impl Dirs {
    /// macOS: `~/Library/Application Support/Termy` and `~/Library/Logs/Termy`. Windows:
    /// `%LOCALAPPDATA%\\Termy` and its `Logs`. Elsewhere `$XDG_STATE_HOME/termy` (else
    /// `~/.local/state/termy`), logs included, as the XDG spec has it.
    pub fn for_os(os: &str, var: impl Fn(&str) -> Option<String>) -> Option<Dirs> {
        let var = |name: &str| var(name).filter(|v| !v.is_empty()).map(PathBuf::from);
        match os {
            "macos" => {
                let library = var("HOME")?.join("Library");
                Some(Dirs {
                    state: library.join("Application Support").join("Termy"),
                    logs: library.join("Logs").join("Termy"),
                })
            }
            "windows" => {
                let base = var("LOCALAPPDATA")?.join("Termy");
                Some(Dirs {
                    logs: base.join("Logs"),
                    state: base,
                })
            }
            _ => {
                let state = match var("XDG_STATE_HOME") {
                    Some(dir) if dir.is_absolute() => dir,
                    _ => var("HOME")?.join(".local").join("state"),
                }
                .join("termy");
                Some(Dirs {
                    logs: state.clone(),
                    state,
                })
            }
        }
    }

    /// This system's folders; none without a home folder.
    pub fn get() -> Option<Dirs> {
        Dirs::for_os(std::env::consts::OS, |name| std::env::var(name).ok())
    }
}

/// Writes `contents` to `path` whole or not at all (a temporary file renamed over it),
/// creating its folder.
pub fn write_atomic(path: &Path, contents: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, contents)?;
    std::fs::rename(&tmp, path)
}

/// Seconds since the Unix epoch.
pub fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            vars.iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| (*v).to_owned())
        }
    }

    #[test]
    fn folders_follow_each_platform() {
        let home = [("HOME", "/home/a")];
        let linux = Dirs::for_os("linux", env(&home)).unwrap();
        assert_eq!(linux.state, PathBuf::from("/home/a/.local/state/termy"));
        assert_eq!(linux.logs, linux.state);
        let xdg = [("HOME", "/home/a"), ("XDG_STATE_HOME", "/s")];
        assert_eq!(
            Dirs::for_os("linux", env(&xdg)).unwrap().state,
            PathBuf::from("/s/termy")
        );
        let relative = [("HOME", "/home/a"), ("XDG_STATE_HOME", "s")];
        assert_eq!(
            Dirs::for_os("linux", env(&relative)).unwrap().state,
            PathBuf::from("/home/a/.local/state/termy"),
            "a relative XDG folder is ignored"
        );
        let mac = Dirs::for_os("macos", env(&[("HOME", "/Users/a")])).unwrap();
        assert_eq!(
            mac.state,
            PathBuf::from("/Users/a/Library/Application Support/Termy")
        );
        assert_eq!(mac.logs, PathBuf::from("/Users/a/Library/Logs/Termy"));
        let win = Dirs::for_os("windows", env(&[("LOCALAPPDATA", "C:/L")])).unwrap();
        assert_eq!(win.logs, PathBuf::from("C:/L/Termy/Logs"));
        assert_eq!(Dirs::for_os("linux", env(&[])), None);
    }
}
