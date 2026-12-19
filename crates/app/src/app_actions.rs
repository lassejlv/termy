//! What the app-wide `[keybindings]` actions do: quit, minimize, full screen, restart, switch
//! the theme, prettify the config file, the app's info, update checks and release notes, and
//! being the default terminal.

use rune::{AboutPanel, MessageButton, MessageDialog, Tx};
use termy_engine::Config;
use termy_engine::config::Action;

use crate::app::Term;
use crate::platform::{REPO, VERSION};

/// The running version's release page.
pub fn release_notes_url() -> String {
    format!("https://github.com/{REPO}/releases/tag/v{VERSION}")
}

impl Term {
    /// Runs `action` if it is one of the app-wide ones.
    pub fn run_app_action(&mut self, action: Action, tx: &mut Tx) {
        match action {
            Action::Quit => self.quit(tx),
            Action::MinimizeWindow => tx.minimize(),
            Action::ToggleFullScreen => tx.toggle_full_screen(),
            Action::RestartApp
                if matches!(crate::updates::phase(), crate::updates::Phase::Ready(..)) =>
            {
                self.restart_to_update(tx)
            }
            Action::RestartApp => tx.relaunch(),
            Action::SwitchTheme => self.switch_theme(),
            Action::PrettifyConfig => self.prettify_config(tx),
            Action::AppInfo => app_info(),
            Action::CheckForUpdates => self.check_for_updates(tx),
            Action::ViewReleaseNotes => open(tx, &release_notes_url()),
            Action::BrowseReleaseNotes => open(tx, &format!("https://github.com/{REPO}/releases")),
            Action::SetDefaultTerminal => crate::platform::default_terminal::set_with_dialog(),
            _ => {}
        }
    }

    /// Quits, asking first in a native dialog when a program other than a shell runs in this
    /// window or `[general] warn_on_quit` says to.
    fn quit(&mut self, tx: &mut Tx) {
        let running = self.running();
        let ask = self.config.general.warn_on_quit || running.is_some();
        if !ask {
            return tx.quit();
        }
        let detail = match running {
            Some(program) => format!("{program} is still running. Quitting ends it."),
            None if self.client.is_some() => {
                "Windows will close. Sessions keep running.".to_owned()
            }
            None => "Every window and the programs in them will close.".to_owned(),
        };
        let dialog = MessageDialog::warning("Quit Termy?")
            .detail(detail)
            .button(MessageButton::cancel("Cancel"))
            .button(MessageButton::destructive("Quit"));
        self.ask(dialog, Some(1), |_, choice, tx| {
            if choice == Some(1) {
                tx.quit();
            }
        });
    }

    /// Rewrites the config file canonically formatted (`termy_engine::config::prettify`); a
    /// file that doesn't parse is left as it is and the notice says why.
    fn prettify_config(&mut self, tx: &mut Tx) {
        let Some(path) = Config::default_path() else {
            return self.app_notice("no config path: HOME is not set", true, tx);
        };
        let src = match std::fs::read_to_string(&path) {
            Ok(src) => src,
            Err(err) => return self.app_notice(&format!("{}: {err}", path.display()), true, tx),
        };
        match termy_engine::config::prettify(&src) {
            Ok(pretty) if pretty == src => {
                self.app_notice("config.toml is already tidy", false, tx)
            }
            Ok(pretty) => match crate::platform::write_atomic(&path, &pretty) {
                Ok(()) => self.app_notice("Formatted config.toml", false, tx),
                Err(err) => self.app_notice(&format!("{}: {err}", path.display()), true, tx),
            },
            Err(err) => self.app_notice(&format!("config.toml:{err}: not formatted"), true, tx),
        }
    }

    fn app_notice(&mut self, text: &str, alert: bool, tx: &Tx) {
        self.notice = Some(crate::reload::Notice {
            text: text.to_owned(),
            since: tx.clock(),
            alert,
        });
    }
}

fn open(tx: &mut Tx, url: &str) {
    if let Err(err) = tx.open_url(url) {
        eprintln!("termy: could not open {url}: {err}");
    }
}

/// The app's name, version and build: macOS's standard About panel, a native dialog elsewhere.
fn app_info() {
    let detail = format!(
        "Version {VERSION} ({} {})\nA fast terminal by Lasse Vestergaard.\ngithub.com/{REPO}",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    if cfg!(target_os = "macos") {
        let shown = AboutPanel::new()
            .name("Termy")
            .version(VERSION)
            .credits(format!("A fast terminal. github.com/{REPO}"))
            .show();
        if shown.is_ok() {
            return;
        }
    }
    MessageDialog::info("Termy")
        .detail(detail)
        .button(MessageButton::default_action("OK"))
        .show();
}
