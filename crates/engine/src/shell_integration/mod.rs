//! Automatic shell integration: bash, zsh and fish learn to send OSC 133 prompt/command marks
//! (with exit status), OSC 7 working directories and titles, without editing any dotfile.
//!
//! The scripts in `crates/engine/shell-integration/` are embedded and written to a per-user
//! cache directory named after their content hash, again whenever a spawn finds one missing.
//! [`apply`] then points the shell at them:
//! - zsh: `ZDOTDIR` names a directory whose `.zshenv` restores the user's `ZDOTDIR`, runs their
//!   `.zshenv` and loads the hooks; zsh reads the rest of the user's files itself.
//! - bash: `bash --rcfile` naming the script, which runs the
//!   startup files bash would have run (login or not) and adds the hooks.
//! - fish: our directory first in `XDG_DATA_DIRS`, whose `fish/vendor_conf.d` script restores
//!   the variable and adds the hooks.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::pty::{PtyOptions, default_shell};

/// Which optional parts of the integration run. The OSC 133 marks always do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Features {
    /// OSC 7 on every prompt.
    pub cwd: bool,
    /// Window title: the directory at the prompt, the command while it runs (bash: directory only;
    /// fish keeps its own `fish_title`).
    pub title: bool,
}

impl Default for Features {
    fn default() -> Self {
        Features {
            cwd: true,
            title: true,
        }
    }
}

/// A shell Termy knows how to integrate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shell {
    Bash,
    Zsh,
    Fish,
}

/// Embedded scripts: path below the integration directory, contents.
const FILES: [(&str, &str); 4] = [
    (
        "zsh/.zshenv",
        include_str!("../../shell-integration/zsh/.zshenv"),
    ),
    (
        "zsh/termy-integration.zsh",
        include_str!("../../shell-integration/zsh/termy-integration.zsh"),
    ),
    (
        "bash/termy.bash",
        include_str!("../../shell-integration/bash/termy.bash"),
    ),
    (
        "fish/vendor_conf.d/termy-shell-integration.fish",
        include_str!("../../shell-integration/fish/vendor_conf.d/termy-shell-integration.fish"),
    ),
];

/// Rewrites `opts` so the shell it runs loads the integration. Returns the shell, or `None`
/// (leaving `opts` alone) for an unknown shell, bash with arguments other than `-l`/`--login`,
/// or when the scripts cannot be written.
pub fn apply(opts: &mut PtyOptions, features: Features) -> Option<Shell> {
    let program = opts
        .program
        .clone()
        .map_or_else(default_shell, PathBuf::from);
    let name = program.file_name()?.to_str()?.trim_start_matches('-');
    let shell = match name {
        "bash" => Shell::Bash,
        "zsh" => Shell::Zsh,
        "fish" => Shell::Fish,
        _ => return None,
    };
    let login_args = opts.args.iter().all(|a| a == "-l" || a == "--login");
    if shell == Shell::Bash && !login_args {
        return None;
    }
    let dir = install().ok()?;
    let mut env: Vec<(&str, OsString)> = Vec::new();
    match shell {
        Shell::Zsh => {
            if let Some(user) = env_value(opts, "ZDOTDIR") {
                env.push(("TERMY_ZDOTDIR", user));
            }
            env.push(("ZDOTDIR", dir.join("zsh").into()));
        }
        Shell::Bash => {
            // `None` is the login shell; `-l`/`--login` ask for one.
            let login = opts.program.is_none() || !opts.args.is_empty();
            env.push((
                "TERMY_BASH_INJECT",
                (if login { "login" } else { "1" }).into(),
            ));
        }
        Shell::Fish => {
            let user = env_value(opts, "XDG_DATA_DIRS");
            let mut dirs = dir.as_os_str().to_owned();
            dirs.push(":");
            dirs.push(
                user.as_deref()
                    .unwrap_or("/usr/local/share:/usr/share".as_ref()),
            );
            if let Some(user) = user {
                env.push(("TERMY_XDG_DATA_DIRS", user));
            }
            env.push(("XDG_DATA_DIRS", dirs));
        }
    }
    let wanted = [(features.cwd, "cwd"), (features.title, "title")];
    let names: Vec<&str> = wanted
        .iter()
        .filter(|(on, _)| *on)
        .map(|(_, n)| *n)
        .collect();
    env.push(("TERMY_SHELL_FEATURES", names.join(",").into()));

    let env: Vec<(String, String)> = env
        .into_iter()
        .map(|(k, v)| Some((k.to_owned(), v.into_string().ok()?)))
        .collect::<Option<_>>()?;
    if shell == Shell::Bash {
        opts.program = Some(program.to_str()?.to_owned());
        let script = dir
            .join("bash/termy.bash")
            .into_os_string()
            .into_string()
            .ok()?;
        opts.args = vec!["--rcfile".to_owned(), script];
    }
    for (key, value) in env {
        opts.env.retain(|(k, _)| *k != key);
        opts.env.push((key, value));
    }
    Some(shell)
}

/// `name` as the child will see it: `opts.env` first, then this process's environment.
fn env_value(opts: &PtyOptions, name: &str) -> Option<OsString> {
    match opts.env.iter().rev().find(|(k, _)| k == name) {
        Some((_, v)) => Some(v.into()),
        None => std::env::var_os(name),
    }
}

/// write any missing script and return their directory
///
/// runs on every spawn so scripts a cache cleaner removed while termy runs come back
/// before the next shell points `ZDOTDIR` at them
fn install() -> io::Result<&'static Path> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    let dir = DIR
        .get_or_init(|| {
            Some(cache_dir()?.join(format!("termy/shell-integration-{:016x}", content_hash())))
        })
        .as_deref()
        .ok_or(io::ErrorKind::NotFound)?;
    write_files(dir)?;
    Ok(dir)
}

/// Writes every file that is missing, through a temporary name so a concurrent Termy never
/// reads a half-written script.
fn write_files(dir: &Path) -> io::Result<()> {
    for (name, contents) in FILES {
        let path = dir.join(name);
        if path.is_file() {
            continue;
        }
        let parent = path.parent().expect("files live in a subdirectory");
        fs::create_dir_all(parent)?;
        let tmp = parent.join(format!(
            ".{}.{}",
            std::process::id(),
            path.file_name().unwrap().to_string_lossy()
        ));
        fs::write(&tmp, contents)?;
        fs::rename(&tmp, &path)?;
    }
    Ok(())
}

/// The user's cache directory: `$XDG_CACHE_HOME`, else `~/Library/Caches` on macOS and
/// `~/.cache` elsewhere.
fn cache_dir() -> Option<PathBuf> {
    let absolute = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    absolute("XDG_CACHE_HOME").or_else(|| {
        let home = absolute("HOME")?;
        Some(if cfg!(target_os = "macos") {
            home.join("Library/Caches")
        } else {
            home.join(".cache")
        })
    })
}

/// FNV-1a over every file name and body, so each version of the scripts gets its own directory.
fn content_hash() -> u64 {
    FILES
        .iter()
        .flat_map(|(n, c)| n.bytes().chain(c.bytes()))
        .fold(0xcbf2_9ce4_8422_2325, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        })
}

#[cfg(test)]
mod tests;
