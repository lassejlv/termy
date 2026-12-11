//! The `open_config` action: the config file, written from the commented example first when
//! it doesn't exist, opened as text in the system's editor. The live reload applies each save.
//!
//! macOS hands it to the default text editor (`open -t`), Windows to Notepad, and Linux to
//! `xdg-open`; when that fails, `$VISUAL`, `$EDITOR` or `vi` runs in a new tab instead.

use std::io;
use std::path::Path;
use std::process::Command;

use rune::Tx;
use termy_engine::Config;

use crate::app::Term;
use crate::reload::Notice;

/// Every key, commented out at its default.
const EXAMPLE: &str = include_str!("../../../config.example.toml");

/// Writes the example to `path` (and its directory) unless a file is there. Returns whether it
/// wrote one.
pub fn ensure(path: &Path) -> io::Result<bool> {
    if path.exists() {
        return Ok(false);
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(mut file) => io::Write::write_all(&mut file, EXAMPLE.as_bytes()).map(|()| true),
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(err) => Err(err),
    }
}

/// The program, then its arguments, that hands `path` to the system's text editor on `os`
/// (`std::env::consts::OS`).
pub fn system_opener(os: &str, path: &Path) -> Vec<String> {
    let path = path.to_string_lossy().into_owned();
    match os {
        "macos" => vec!["open".into(), "-t".into(), path],
        "windows" => vec!["notepad.exe".into(), path],
        _ => vec!["xdg-open".into(), path],
    }
}

/// The command a tab runs to edit `path`: `visual`, else `editor`, else `vi`, through the
/// shell as Git does, so an editor with arguments (`code --wait`) works.
pub fn tab_editor(visual: Option<&str>, editor: Option<&str>, path: &Path) -> Vec<String> {
    let editor = [visual, editor]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|e| !e.is_empty())
        .unwrap_or("vi");
    vec![
        "/bin/sh".into(),
        "-c".into(),
        format!("{editor} \"$@\""),
        editor.into(),
        path.to_string_lossy().into_owned(),
    ]
}

impl Term {
    /// Opens the config file in the system's text editor, creating it first.
    pub fn open_config(&mut self, tx: &mut Tx) {
        let Some(path) = Config::default_path() else {
            return self.alert("no config path: HOME is not set", tx);
        };
        match ensure(&path) {
            Ok(true) if self.watch.is_none() => {
                self.watch = self.handle.clone().and_then(crate::reload::watch);
            }
            Ok(_) => {}
            Err(err) => return self.alert(&format!("{}: {err}", path.display()), tx),
        }
        let opener = system_opener(std::env::consts::OS, &path);
        let handle = self.handle.clone();
        let spawned = std::thread::Builder::new()
            .name("termy-open-config".into())
            .spawn(move || {
                let opened = Command::new(&opener[0])
                    .args(&opener[1..])
                    .status()
                    .is_ok_and(|s| s.success());
                if let Some(handle) = handle.filter(|_| !opened) {
                    handle.update(move |s: &mut Term, tx: &mut Tx| s.edit_in_tab(&path, tx));
                }
            });
        if let Err(err) = spawned {
            self.alert(&format!("could not open the config: {err}"), tx);
        }
    }

    /// Edits `path` in a new tab with the user's terminal editor; on Windows, which has no
    /// shell to run it, says the file couldn't be opened.
    fn edit_in_tab(&mut self, path: &Path, tx: &mut Tx) {
        if cfg!(windows) {
            return self.alert(&format!("could not open {}", path.display()), tx);
        }
        let var = |name| std::env::var(name).ok();
        let command = tab_editor(var("VISUAL").as_deref(), var("EDITOR").as_deref(), path);
        self.open_tab(command);
        if let Some(name) = path.file_name() {
            self.pane_mut().title = name.to_string_lossy().into_owned();
        }
        self.update_title(tx);
    }

    fn alert(&mut self, text: &str, tx: &mut Tx) {
        self.notice = Some(Notice {
            text: format!("termy: {text}"),
            since: tx.clock(),
            alert: true,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openers_follow_the_platform() {
        let path = Path::new("/home/me/.config/termy/config.toml");
        let at = |os| system_opener(os, path);
        assert_eq!(
            at("macos"),
            ["open", "-t", "/home/me/.config/termy/config.toml"]
        );
        assert_eq!(
            at("linux"),
            ["xdg-open", "/home/me/.config/termy/config.toml"]
        );
        assert_eq!(at("freebsd")[0], "xdg-open");
        assert_eq!(at("windows")[0], "notepad.exe");
    }

    #[test]
    fn the_tab_editor_prefers_visual_then_editor_then_vi() {
        let path = Path::new("/c/config.toml");
        let script = |v, e| tab_editor(v, e, path)[2].clone();
        assert_eq!(script(Some("nvim"), Some("nano")), "nvim \"$@\"");
        assert_eq!(script(None, Some("code --wait")), "code --wait \"$@\"");
        assert_eq!(script(Some(" "), None), "vi \"$@\"");
        assert_eq!(
            tab_editor(None, None, path),
            ["/bin/sh", "-c", "vi \"$@\"", "vi", "/c/config.toml"]
        );
    }

    #[test]
    fn ensure_writes_the_example_once() {
        let dir = std::env::temp_dir().join(format!("termy-editor-{}", std::process::id()));
        let path = dir.join("nested/config.toml");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(ensure(&path).unwrap());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), EXAMPLE);
        std::fs::write(&path, "[font]\nsize = 20\n").unwrap();
        assert!(!ensure(&path).unwrap());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "[font]\nsize = 20\n"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
