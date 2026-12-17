//! The `open_config` action opens the config in a text editor, creating an empty file if
//! needed. Defaults live in code. The live reload applies each save.
//!
//! macOS hands it to the default text editor (`open -t`) and Windows to Notepad. Elsewhere
//! `$VISUAL` or `$EDITOR` runs in a new tab when either is set, because `xdg-open` hands a
//! `.toml` file to whatever claims it (a word processor, an archive manager); without them it
//! goes to `xdg-open`, and when that fails, `vi` runs in a new tab.

use std::io;
use std::path::Path;
use std::process::Command;

use rune::Tx;
use termy_engine::Config;

use crate::app::Term;
use crate::reload::Notice;

/// Creates an empty file at `path` (and its directory) unless a file is there. Returns whether
/// it made one.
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
        Ok(_) => Ok(true),
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(err) => Err(err),
    }
}

/// How `open_config` opens the file: a program run in the background, or a command in a new
/// tab.
#[derive(Debug, PartialEq, Eq)]
pub enum Opener {
    System(Vec<String>),
    Tab(Vec<String>),
}

/// How the config at `path` opens on `os` (`std::env::consts::OS`), given `$VISUAL` and
/// `$EDITOR`: the system's text editor on macOS and Windows, else the user's editor in a tab
/// when one is set, else the system's opener.
pub fn opener(os: &str, visual: Option<&str>, editor: Option<&str>, path: &Path) -> Opener {
    let file = path.to_string_lossy().into_owned();
    match os {
        "macos" => Opener::System(vec!["open".into(), "-t".into(), file]),
        "windows" => Opener::System(vec!["notepad.exe".into(), file]),
        _ if chosen(visual, editor).is_some() => Opener::Tab(tab_editor(visual, editor, path)),
        _ => Opener::System(vec!["xdg-open".into(), file]),
    }
}

/// `visual`, else `editor`, when set to more than blanks.
fn chosen<'a>(visual: Option<&'a str>, editor: Option<&'a str>) -> Option<&'a str> {
    [visual, editor]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|e| !e.is_empty())
}

/// What a tab editor's script runs first: the edited file's name (its last argument) as the
/// title, which the tab shows until the editor sets its own.
pub const TITLE_FILE: &str = r#"for f; do :; done; printf '\033]2;%s\007' "${f##*/}"; "#;

/// The command a tab runs to edit `path`: `visual`, else `editor`, else `vi`, through the
/// shell as Git does, so an editor with arguments (`code --wait`) works.
pub fn tab_editor(visual: Option<&str>, editor: Option<&str>, path: &Path) -> Vec<String> {
    let editor = chosen(visual, editor).unwrap_or("vi");
    vec![
        "/bin/sh".into(),
        "-c".into(),
        format!("{TITLE_FILE}{editor} \"$@\""),
        editor.into(),
        path.to_string_lossy().into_owned(),
    ]
}

impl Term {
    /// Opens the config file in a text editor, creating it first.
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
        let var = |name| std::env::var(name).ok();
        let (visual, editor) = (var("VISUAL"), var("EDITOR"));
        let opener = match opener(
            std::env::consts::OS,
            visual.as_deref(),
            editor.as_deref(),
            &path,
        ) {
            Opener::Tab(command) => return self.edit_in_tab(command, tx),
            Opener::System(opener) => opener,
        };
        let handle = self.handle.clone();
        let spawned = std::thread::Builder::new()
            .name("termy-open-config".into())
            .spawn(move || {
                let opened = Command::new(&opener[0])
                    .args(&opener[1..])
                    .status()
                    .is_ok_and(|s| s.success());
                if let Some(handle) = handle.filter(|_| !opened) {
                    handle.update(move |s: &mut Term, tx: &mut Tx| s.edit_in_vi(&path, tx));
                }
            });
        if let Err(err) = spawned {
            self.alert(&format!("could not open the config: {err}"), tx);
        }
    }

    /// The system's opener failed: edits `path` in a new tab with `vi`; on Windows, which has
    /// no shell to run it, says the file couldn't be opened.
    fn edit_in_vi(&mut self, path: &Path, tx: &mut Tx) {
        if cfg!(windows) {
            return self.alert(&format!("could not open {}", path.display()), tx);
        }
        self.edit_in_tab(tab_editor(None, None, path), tx);
    }

    /// Runs `command`, an editor, in a new tab.
    fn edit_in_tab(&mut self, command: Vec<String>, tx: &mut Tx) {
        self.open_tab(command);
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
        let file = "/home/me/.config/termy/config.toml";
        let system = |args: &[&str]| Opener::System(args.iter().map(|&a| a.into()).collect());
        let at = |os| opener(os, None, None, path);
        assert_eq!(at("macos"), system(&["open", "-t", file]));
        assert_eq!(at("linux"), system(&["xdg-open", file]));
        assert_eq!(at("freebsd"), system(&["xdg-open", file]));
        assert_eq!(at("windows"), system(&["notepad.exe", file]));
    }

    #[test]
    fn linux_prefers_the_users_editor_in_a_tab_to_xdg_open() {
        let path = Path::new("/c/config.toml");
        let tab = |v, e| Opener::Tab(tab_editor(v, e, path));
        assert_eq!(
            opener("linux", Some("nvim"), Some("nano"), path),
            tab(Some("nvim"), None)
        );
        assert_eq!(
            opener("linux", None, Some("hx"), path),
            tab(None, Some("hx"))
        );
        assert_eq!(
            opener("linux", Some(" "), Some(""), path),
            Opener::System(vec!["xdg-open".into(), "/c/config.toml".into()]),
            "blank variables are unset"
        );
        assert_eq!(
            opener("macos", Some("nvim"), None, path),
            Opener::System(vec!["open".into(), "-t".into(), "/c/config.toml".into()]),
            "macOS keeps the default text editor"
        );
    }

    #[test]
    fn the_tab_editor_prefers_visual_then_editor_then_vi() {
        let path = Path::new("/c/config.toml");
        let script = |v, e| tab_editor(v, e, path)[2].clone();
        let runs = |editor| format!("{TITLE_FILE}{editor} \"$@\"");
        assert_eq!(script(Some("nvim"), Some("nano")), runs("nvim"));
        assert_eq!(script(None, Some("code --wait")), runs("code --wait"));
        assert_eq!(script(Some(" "), None), runs("vi"));
        assert_eq!(
            tab_editor(None, None, path),
            ["/bin/sh", "-c", &runs("vi"), "vi", "/c/config.toml"]
        );
    }

    #[test]
    fn ensure_creates_an_empty_file_once() {
        let dir = std::env::temp_dir().join(format!("termy-editor-{}", std::process::id()));
        let path = dir.join("nested/config.toml");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(ensure(&path).unwrap());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "",
            "defaults live in code"
        );
        std::fs::write(&path, "[font]\nsize = 20\n").unwrap();
        assert!(!ensure(&path).unwrap());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "[font]\nsize = 20\n"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
