//! URLs and file paths in plain text (`[links]`): while the open modifier is held, the one under
//! the pointer is underlined, and a click with it opens it. URLs show at once; a path shows
//! only once a thread has found it on disk (resolved against the shell's directory), so the UI
//! thread never touches the file system. Directories open in the file manager, files in the
//! system's app for them or, under `file_opener = "editor"`, in the editor at the line.

use std::path::{Path, PathBuf};

use rune::{Mods as RuneMods, Tx};
use termy_engine::Point;
use termy_engine::config::{FileOpener, LinksConfig, OpenModifier};
use termy_engine::detect::{DetectOptions, Detected, Kind};

use crate::app::{Term, View};
use crate::editor::tab_editor;

/// The detected link under the pointer.
#[derive(Default)]
pub struct Hover {
    /// Underlined, and opened by a click with the modifier.
    pub link: Option<Link>,
    /// Full detection, including directory-dependent candidates, shown or being probed.
    detected: Option<Detected>,
    /// The open modifier is held with the pointer over the pane.
    pub held: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    /// First and last cell, inclusive.
    pub start: Point,
    pub end: Point,
    pub target: Target,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Url(String),
    Path {
        path: String,
        dir: bool,
        line: Option<u32>,
        column: Option<u32>,
    },
}

/// How a link opens.
#[derive(Debug, PartialEq)]
pub enum Launch {
    /// Through Rune (http, https and mailto).
    Url(String),
    /// A program and its arguments, run off the UI thread.
    Run(Vec<String>),
    /// A command for a new tab (a terminal editor).
    Tab(Vec<String>),
}

/// Whether the open modifier is held; `change` is a modifier key just pressed or released.
pub fn held(open: OpenModifier, mods: &RuneMods, change: Option<(rune::Modifier, bool)>) -> bool {
    use rune::Modifier as M;
    let (on, keys) = match open {
        OpenModifier::Cmd => (mods.logo, [M::SuperLeft, M::SuperRight]),
        OpenModifier::Ctrl => (mods.ctrl, [M::ControlLeft, M::ControlRight]),
        OpenModifier::Alt => (mods.alt, [M::AltLeft, M::AltRight]),
    };
    match change {
        Some((key, pressed)) if keys.contains(&key) => pressed,
        _ => on,
    }
}

impl Term {
    /// Detects the link at viewport cell `cell` while `held`, else drops it. Returns whether
    /// the underlined link (then the rows are refreshed) or the held state changed.
    pub fn detect_hover(&mut self, cell: Option<(u16, u16)>, held: bool) -> bool {
        let options = DetectOptions {
            urls: self.config.links.detect_urls,
            paths: self.config.links.detect_paths,
        };
        let found = cell
            .filter(|_| held && (options.urls || options.paths))
            .and_then(|(col, row)| {
                self.pane_mut().backend.with_terminal(|t| {
                    let line = t.viewport_line(row);
                    t.detect_at(Point { line, col }, options)
                })?
            });
        let hover = &mut self.pane_mut().links;
        let held = held && cell.is_some();
        let toggled = hover.held != held;
        hover.held = held;
        if found == hover.detected {
            return toggled;
        }
        hover.detected = found.clone();
        let mut changed = hover.link.take().is_some();
        match found {
            Some(d) if d.kind == Kind::Url => {
                hover.link = Some(Link {
                    start: d.start,
                    end: d.end,
                    target: Target::Url(d.target),
                });
                changed = true;
            }
            Some(d) => {
                self.probe(d, cell.expect("detected at a cell"), options);
            }
            None => {}
        }
        if changed {
            self.refresh(View::Keep, true);
        }
        changed || toggled
    }

    /// Looks for path `d` on disk on a thread; the first candidate there becomes the hovered
    /// link, unless the pointer moved on meanwhile.
    fn probe(&mut self, d: Detected, (col, row): (u16, u16), options: DetectOptions) {
        let Some(handle) = self.handle.clone() else {
            return;
        };
        let id = self.pane().id;
        let home = std::env::var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).ok();
        let spawned = std::thread::Builder::new()
            .name("termy-link-probe".into())
            .spawn(move || {
                let resolved = d.candidates.iter().find_map(|c| {
                    let path = expand(c, home.as_deref());
                    let meta = std::fs::metadata(&path).ok()?;
                    Some((path.to_string_lossy().into_owned(), meta.is_dir()))
                });
                let link = resolved.map(|(path, dir)| Link {
                    start: d.start,
                    end: d.end,
                    target: Target::Path {
                        path,
                        dir,
                        line: d.line,
                        column: d.column,
                    },
                });
                handle.update(move |s: &mut Term, tx: &mut Tx| {
                    s.on_pane(id, |s| {
                        let pane = s.pane_mut();
                        if pane.id != id || pane.links.detected.as_ref() != Some(&d) {
                            return;
                        }
                        let Some(link) = link else {
                            // A later hover can find a file created after this probe.
                            if pane.links.link.is_none() {
                                pane.links.detected = None;
                            }
                            return;
                        };
                        let current = pane
                            .backend
                            .with_terminal(|t| {
                                if row >= t.rows() || col >= t.cols() {
                                    return None;
                                }
                                t.detect_at(
                                    Point {
                                        line: t.viewport_line(row),
                                        col,
                                    },
                                    options,
                                )
                            })
                            .flatten();
                        if current != Some(d) {
                            pane.links.detected = None;
                            return;
                        }
                        pane.links.link = Some(link);
                        tx.instant();
                        s.refresh(View::Keep, true);
                    });
                });
            });
        if let Err(err) = spawned {
            self.pane_mut().links.detected = None;
            eprintln!("termy: could not check a path: {err}");
        }
    }

    /// Only open the target the user saw. If output replaced it, refresh the
    /// underline and consume the stale click without opening either target.
    pub fn open_link_at(&mut self, (col, row): (u16, u16), tx: &mut Tx) -> bool {
        let options = DetectOptions {
            urls: self.config.links.detect_urls,
            paths: self.config.links.detect_paths,
        };
        let current = self
            .pane_mut()
            .backend
            .with_terminal(|t| {
                t.detect_at(
                    Point {
                        line: t.viewport_line(row),
                        col,
                    },
                    options,
                )
            })
            .flatten();
        let hover = &self.pane().links;
        if current != hover.detected {
            let stale = hover.link.is_some();
            self.detect_hover(Some((col, row)), true);
            return stale;
        }
        let Some(link) = hover.link.clone() else {
            return false;
        };
        self.open_target(&link.target, tx);
        true
    }

    /// Opens a detected URL or a path found on disk as `[links]` says.
    pub fn open_target(&mut self, target: &Target, tx: &mut Tx) {
        let var = |name| std::env::var(name).ok();
        let launch = launch(
            target,
            &self.config.links,
            std::env::consts::OS,
            (var("VISUAL"), var("EDITOR")),
        );
        match launch {
            Launch::Url(url) => {
                if let Err(err) = tx.open_url(&url) {
                    eprintln!("termy: could not open {url:?}: {err}");
                }
            }
            Launch::Tab(command) => {
                self.open_tab(command);
                self.update_title(tx);
            }
            Launch::Run(command) => {
                let spawned = std::thread::Builder::new()
                    .name("termy-open-link".into())
                    .spawn(move || {
                        let ok = std::process::Command::new(&command[0])
                            .args(&command[1..])
                            .status()
                            .is_ok_and(|s| s.success());
                        if !ok {
                            eprintln!("termy: {:?} failed", command.join(" "));
                        }
                    });
                if let Err(err) = spawned {
                    eprintln!("termy: could not open a link: {err}");
                }
            }
        }
    }
}

/// `~` and `~/...` under `home`.
fn expand(path: &str, home: Option<&str>) -> PathBuf {
    match (path.strip_prefix('~'), home) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            PathBuf::from(format!("{home}{rest}"))
        }
        _ => PathBuf::from(path),
    }
}

/// How `target` opens on `os` (`std::env::consts::OS`), given `$VISUAL` and `$EDITOR`.
pub fn launch(
    target: &Target,
    config: &LinksConfig,
    os: &str,
    (visual, editor): (Option<String>, Option<String>),
) -> Launch {
    let system = |what: &str| {
        let opener = match os {
            "macos" => "open",
            "windows" => "explorer.exe",
            _ => "xdg-open",
        };
        Launch::Run(vec![opener.into(), what.into()])
    };
    let (path, line, column) = match target {
        Target::Url(url) => {
            let web = ["http://", "https://", "mailto:"].iter().any(|scheme| {
                url.get(..scheme.len())
                    .is_some_and(|s| s.eq_ignore_ascii_case(scheme))
            });
            return if web {
                Launch::Url(url.clone())
            } else {
                system(url)
            };
        }
        Target::Path {
            dir: true, path, ..
        } => return system(path),
        Target::Path {
            path, line, column, ..
        } => (path, *line, *column),
    };
    if config.file_opener == FileOpener::Default {
        return system(path);
    }
    let template = config.editor.trim();
    if !template.is_empty() {
        let Some(mut args) = editor_args(template) else {
            return system(path);
        };
        for arg in &mut args {
            *arg = arg
                .replace("{line}", &line.unwrap_or(1).to_string())
                .replace("{col}", &column.unwrap_or(1).to_string())
                .replace("{path}", path);
        }
        return Launch::Run(args);
    }
    if os == "windows"
        || ![&visual, &editor]
            .into_iter()
            .flatten()
            .any(|e| !e.trim().is_empty())
    {
        return system(path);
    }
    let mut command = tab_editor(visual.as_deref(), editor.as_deref(), Path::new(path));
    if let Some(line) = line {
        command.insert(command.len() - 1, format!("+{line}"));
    }
    Launch::Tab(command)
}

/// Split trusted configuration before inserting any filename. Quotes group words;
/// backslashes in Windows paths are literal. Never run the result through a shell.
fn editor_args(template: &str) -> Option<Vec<String>> {
    let mut args = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut started = false;
    for c in template.chars() {
        if quote == Some(c) {
            quote = None;
        } else if quote.is_none() && matches!(c, '\'' | '"') {
            quote = Some(c);
            started = true;
        } else if quote.is_none() && c.is_whitespace() {
            if started {
                args.push(std::mem::take(&mut word));
                started = false;
            }
        } else {
            word.push(c);
            started = true;
        }
    }
    if started {
        args.push(word);
    }
    if quote.is_some()
        || args
            .first()
            .is_none_or(|a| a.is_empty() || a.contains("{path}"))
    {
        return None;
    }
    Some(args)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(dir: bool, line: Option<u32>) -> Target {
        Target::Path {
            path: "/w/it's.rs".into(),
            dir,
            line,
            column: None,
        }
    }

    fn run(args: &[&str]) -> Launch {
        Launch::Run(args.iter().map(|&a| a.to_owned()).collect())
    }

    #[test]
    fn links_open_with_the_system_or_the_editor() {
        let mut config = LinksConfig::default();
        let none = || (None, None);
        let url = |u: &str| Target::Url(u.into());
        assert_eq!(
            launch(&url("HTTPS://x.dev"), &config, "linux", none()),
            Launch::Url("HTTPS://x.dev".into())
        );
        assert_eq!(
            launch(&url("mailto:a@b.c"), &config, "macos", none()),
            Launch::Url("mailto:a@b.c".into())
        );
        assert_eq!(
            launch(&url("ssh://h/x"), &config, "linux", none()),
            run(&["xdg-open", "ssh://h/x"])
        );
        assert_eq!(
            launch(&path(false, Some(3)), &config, "macos", none()),
            run(&["open", "/w/it's.rs"])
        );
        assert_eq!(
            launch(&path(true, None), &config, "windows", none()),
            run(&["explorer.exe", "/w/it's.rs"])
        );

        config.file_opener = FileOpener::Editor;
        let vim = || (None, Some("nvim".to_owned()));
        assert_eq!(
            launch(&path(false, Some(3)), &config, "linux", vim()),
            Launch::Tab(vec![
                "/bin/sh".into(),
                "-c".into(),
                format!("{}nvim \"$@\"", crate::editor::TITLE_FILE),
                "nvim".into(),
                "+3".into(),
                "/w/it's.rs".into(),
            ])
        );
        assert_eq!(
            launch(&path(false, Some(3)), &config, "linux", none()),
            run(&["xdg-open", "/w/it's.rs"]),
            "no terminal editor: the system's app"
        );
        assert_eq!(
            launch(&path(false, Some(3)), &config, "windows", vim()),
            run(&["explorer.exe", "/w/it's.rs"])
        );
        assert_eq!(
            launch(&path(true, Some(3)), &config, "linux", vim()),
            run(&["xdg-open", "/w/it's.rs"]),
            "directories open in the file manager"
        );

        config.editor = "code -g {path}:{line}:{col}".into();
        assert_eq!(
            launch(&path(false, Some(3)), &config, "linux", vim()),
            run(&["code", "-g", "/w/it's.rs:3:1"])
        );
        config.editor = r#""My Editor" --goto "{path}:{line}""#.into();
        assert_eq!(
            launch(&path(false, Some(3)), &config, "linux", vim()),
            run(&["My Editor", "--goto", "/w/it's.rs:3"])
        );
        config.editor = "code -g {path}:{line}:{col}".into();
        assert_eq!(
            launch(&path(false, None), &config, "windows", none()),
            run(&["code", "-g", "/w/it's.rs:1:1"])
        );
    }

    #[test]
    fn the_modifier_counts_from_its_own_key_events() {
        use rune::Modifier as M;
        let ctrl = RuneMods {
            ctrl: true,
            ..RuneMods::default()
        };
        let none = RuneMods::default();
        assert!(held(OpenModifier::Ctrl, &ctrl, None));
        assert!(!held(OpenModifier::Cmd, &ctrl, None));
        assert!(held(
            OpenModifier::Ctrl,
            &none,
            Some((M::ControlRight, true))
        ));
        assert!(!held(
            OpenModifier::Ctrl,
            &ctrl,
            Some((M::ControlLeft, false))
        ));
        assert!(held(OpenModifier::Ctrl, &ctrl, Some((M::ShiftLeft, false))));
        assert!(held(OpenModifier::Alt, &none, Some((M::AltLeft, true))));
        assert!(held(OpenModifier::Cmd, &none, Some((M::SuperLeft, true))));
    }

    #[test]
    fn home_expands() {
        assert_eq!(expand("~/x", Some("/h")), PathBuf::from("/h/x"));
        assert_eq!(expand("~", Some("/h")), PathBuf::from("/h"));
        assert_eq!(expand("~bob/x", Some("/h")), PathBuf::from("~bob/x"));
        assert_eq!(expand("~/x", None), PathBuf::from("~/x"));
        assert_eq!(expand("/a", Some("/h")), PathBuf::from("/a"));
    }
}
