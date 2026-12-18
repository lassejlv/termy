//! The live config: reloading the file when it changes and applying what changed (font,
//! padding, theme, cursor, word separators, keybindings), the light or dark theme the system appearance picks,
//! and the notice a bad file leaves on screen.

use std::io;
use std::path::Path;
use std::time::Duration;

use rune::{AppHandle, Tx};
use termy_engine::config::{self, Watch};
use termy_engine::{ColorScheme, Config, ConfigError};

use crate::app::Term;
use crate::screen::Screen;

/// How long a notice stays on screen.
pub const NOTICE: f64 = 8.0;

/// A line along the bottom of the window for a few seconds: a problem with the config file
/// (`alert`) or a notification the application sent (OSC 9/777).
pub struct Notice {
    pub text: String,
    pub since: f64,
    pub alert: bool,
}

/// Watches the config file for this window, reloading it on each change. None when there is
/// no config path or the platform can't watch it.
pub fn watch(handle: AppHandle<Term>) -> Option<Watch> {
    let path = Config::default_path()?;
    let watched = watch_file(&path, move || {
        handle.update(|s: &mut Term, tx: &mut Tx| s.reload(tx));
    });
    match watched {
        Ok(watch) => Some(watch),
        Err(err) => {
            if !matches!(
                err.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::Unsupported
            ) {
                eprintln!("termy: not watching {}: {err}", path.display());
            }
            None
        }
    }
}

/// Watches `path`, creating its directory first: on a fresh install it doesn't exist yet, and
/// the watch needs it to see the file appear.
fn watch_file(path: &Path, on_change: impl FnMut() + Send + 'static) -> io::Result<Watch> {
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    config::watch(path, on_change)
}

impl Term {
    /// Reads the config file again. A file that no longer parses keeps the config in use; a
    /// removed file gives the defaults.
    pub fn reload(&mut self, tx: &mut Tx) {
        if let Some(path) = Config::default_path() {
            self.reload_from(&path, tx);
        }
    }

    pub fn reload_from(&mut self, path: &Path, tx: &mut Tx) {
        tx.instant();
        let name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy();
        let (config, problem) = match Config::from_path(path) {
            Ok((config, warnings)) => (
                Some(config),
                warnings.first().map(|w| format!("{name}:{w}")),
            ),
            Err(ConfigError::Io(e)) if e.kind() == io::ErrorKind::NotFound => {
                (Some(Config::default()), None)
            }
            Err(e) => {
                self.config_unreadable(format!("{name}: {e}"));
                (None, None)
            }
        };
        self.notice = problem.map(|text| Notice {
            text,
            since: tx.clock(),
            alert: true,
        });
        if let Some(config) = config {
            self.apply_config(config, tx.scale());
        }
    }

    /// Switches to `config`, redoing only what it changes. A new configured font size replaces
    /// a size the font size actions chose.
    pub fn apply_config(&mut self, config: Config, scale: f32) {
        let old = std::mem::replace(&mut self.config, config);
        self.configure_server();
        let new = &self.config;
        if new.window.tab_bar != old.window.tab_bar {
            self.tab_bar_shown = None;
        }
        let history = new.scrollback != old.scrollback;
        let theme = new.theme != old.theme || new.light_theme != old.light_theme;
        let backdrop = theme
            || new.window.translucent != old.window.translucent
            || new.window.blur != old.window.blur
            || new.window.opacity != old.window.opacity;
        crate::updates::set_mode(new.general.auto_update);
        if new.keybindings != old.keybindings
            && let Some(handle) = &self.handle
        {
            crate::menus::refresh_bar(handle, &new.keybindings);
        }
        let cursor = (new.cursor != old.cursor).then_some(new.cursor);
        let cells = new.font != old.font || new.window.padding != old.window.padding;
        let separators =
            (new.selection != old.selection).then(|| new.selection.word_separators.clone());
        let clipboard = (new.clipboard != old.clipboard).then_some(new.clipboard);
        let security = (new.security != old.security).then_some(new.security);
        let utf8 = (new.terminal.utf8 != old.terminal.utf8).then_some(new.terminal.utf8);
        for pane in self.tabs.iter_mut().flat_map(|t| &mut t.panes) {
            pane.backend.with_terminal(|t| {
                if let Some(c) = cursor {
                    t.set_default_cursor(c.shape, c.blink);
                }
                if let Some(separators) = &separators {
                    t.set_word_separators(separators);
                }
                if let Some(policy) = clipboard {
                    t.set_clipboard_policy(policy);
                }
                if let Some(policy) = security {
                    t.set_security_policy(policy);
                }
                if let Some(utf8) = utf8 {
                    t.set_utf8(utf8);
                }
            });
        }
        if theme {
            self.apply_theme();
        }
        if backdrop {
            self.apply_backdrop();
        }
        if history {
            self.fit_history();
        }
        if cells {
            self.remeasure(scale);
        } else {
            self.lay_out();
            self.refresh_visible(true);
        }
    }

    /// Gives every terminal the theme's colors, and tells programs that asked (mode 2031)
    /// whether it is dark or light.
    pub fn apply_theme(&mut self) {
        let palette = self.theme().terminal_palette();
        let scheme = self.color_scheme();
        for pane in self.tabs.iter_mut().flat_map(|t| &mut t.panes) {
            pane.backend.with_terminal(|t| {
                t.set_palette(palette.clone());
                t.set_color_scheme(scheme);
            });
            pane.screen = Screen::default();
        }
        self.native_titlebar();
    }

    /// Whether the theme in use is dark or light.
    pub fn color_scheme(&self) -> ColorScheme {
        if crate::backdrop::dark(self.theme()) {
            ColorScheme::Dark
        } else {
            ColorScheme::Light
        }
    }

    /// The system appearance changed (or was first seen): the theme follows it when the config
    /// gives a light and a dark one.
    pub fn set_dark(&mut self, dark: bool) {
        if dark == self.dark {
            return;
        }
        self.dark = dark;
        if self.config.light_theme.is_some() {
            self.configure_server();
            self.apply_theme();
            self.refresh_visible(true);
        }
    }

    /// Clears a notice whose time is up, or asks to wake when it will be. Returns whether it
    /// cleared one.
    pub fn notice_done(&mut self, now: f64, tx: &mut Tx) -> bool {
        let Some(notice) = &self.notice else {
            return false;
        };
        let left = NOTICE - (now - notice.since);
        if left > 0.0 {
            tx.wake_after(Duration::from_secs_f64(left));
            return false;
        }
        self.notice = None;
        true
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_missing_config_directory_is_created_and_the_new_file_seen() {
        let root = std::env::temp_dir().join(format!("termy-first-run-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let path = root.join("termy/config.toml");
        let (tx, rx) = mpsc::channel();
        let _watch = watch_file(&path, move || {
            let _ = tx.send(());
        })
        .expect("watches before the directory exists");
        assert!(root.join("termy").is_dir());
        std::fs::write(&path, "[font]\nsize = 20\n").unwrap();
        assert!(
            rx.recv_timeout(Duration::from_secs(5)).is_ok(),
            "the first config file is reloaded"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }
}
