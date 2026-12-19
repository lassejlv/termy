//! The macOS menu bar: Termy, Shell, Edit and View hold the actions with their chords, beside
//! Rune's standard Edit and Window items and the items AppKit adds: Show Tab Bar and Show All
//! Tabs, and Enter Full Screen in View (AppKit puts it there on its own, after any item of the
//! app's, so View has no full screen item of Termy's: `toggle_fullscreen` stays a chord). Termy's own Copy,
//! Paste, Select All and Quit stand in for the standard ones, so a rebound chord shows there
//! too. Each item lets the window's keys see its chord first (`MenuItem::keys_first`), so a
//! chord still runs once, through `[keybindings]`, and a pick runs the action.
//!
//! Only macOS gets one: Rune's Windows menu bar attaches only to OS-decorated windows, and
//! Termy draws its own titlebar; Rune has no menu bar on Linux.

use rune::{App, AppHandle, MenuItem, Tx};
use termy_engine::config::{Action, Keybindings};

use crate::app::Term;
use crate::updates::Phase;

fn has_bar() -> bool {
    cfg!(target_os = "macos") || (rune::is_headless() && crate::chrome::mac())
}

/// `app` with Termy's menus in its menu bar, showing the chords of `keys`.
pub fn bar(app: App<Term>, keys: &Keybindings) -> App<Term> {
    if !has_bar() {
        return app;
    }
    items(keys)
        .into_iter()
        .fold(app.standard_menus(), App::menu_item)
}

/// Shows the chords of `keys` after the config changed them.
pub fn refresh_bar(handle: &AppHandle<Term>, keys: &Keybindings) {
    if has_bar()
        && let Err(err) = handle.set_menu(items(keys))
    {
        eprintln!("termy: menu bar: {err}");
    }
}

/// The update's item: Check for Updates…, greyed out while one downloads, then Restart to
/// Update once it is in place.
fn update_item(item: impl Fn(&str, Action) -> MenuItem<Term>) -> MenuItem<Term> {
    match crate::updates::phase() {
        Phase::Idle => item("Check for Updates…", Action::CheckForUpdates),
        Phase::Downloading(_) => {
            item("Downloading Update…", Action::CheckForUpdates).enabled(false)
        }
        Phase::Ready(..) => {
            MenuItem::with_action("Restart to Update", |s: &mut Term, tx: &mut Tx| {
                s.restart_to_update(tx)
            })
            .id("restart_to_update")
        }
    }
}

/// Termy's items in the menu bar, with the chords of `keys`. The first window's app sets them
/// again when the last window closes, for ⌘N and the rest to work without a window.
pub fn items(keys: &Keybindings) -> Vec<MenuItem<Term>> {
    let item = |title: &str, action: Action| {
        let item = MenuItem::with_action(title, move |s: &mut Term, tx: &mut Tx| {
            s.menu_action(action, tx)
        })
        .id(action.name())
        .keys_first();
        match super::shortcut(keys, action) {
            Some(shortcut) => item.key_equivalent(shortcut),
            None => item,
        }
    };
    let shell = |title, action| item(title, action).menu("Shell");
    // With no window open, a new one reattaches the newest detached session.
    let new_window = MenuItem::with_action("New Window", |s: &mut Term, tx: &mut Tx| {
        s.new_window_from_menu(tx)
    })
    .id(Action::NewWindow.name())
    .menu("Shell")
    .keys_first();
    let new_window = match super::shortcut(keys, Action::NewWindow) {
        Some(shortcut) => new_window.key_equivalent(shortcut),
        None => new_window,
    };
    let view = |title, action| item(title, action).menu("View");
    let mut items = vec![
        MenuItem::about("About Termy", |s: &mut Term, tx: &mut Tx| {
            s.menu_action(Action::AppInfo, tx)
        }),
        update_item(item),
        MenuItem::separator(),
        item("Settings…", Action::OpenConfig),
    ];
    #[cfg(unix)]
    items.push(MenuItem::new(
        "Install Termy CLI…",
        crate::platform::cli::install,
    ));
    items.extend([
        item("Quit Termy", Action::Quit).replaces("terminate:"),
        shell("New Tab", Action::NewTab),
        new_window,
        MenuItem::separator().menu("Shell"),
        shell("Split Right", Action::SplitRight),
        shell("Split Down", Action::SplitDown),
        MenuItem::separator().menu("Shell"),
        shell("Close Pane", Action::ClosePane),
        shell("Close Tab", Action::CloseTab),
        item("Copy", Action::Copy).menu("Edit").replaces("copy:"),
        item("Paste", Action::Paste).menu("Edit").replaces("paste:"),
        item("Select All", Action::SelectAll)
            .menu("Edit")
            .replaces("selectAll:"),
        MenuItem::separator()
            .menu("Edit")
            .after(Action::SelectAll.name()),
        item("Find…", Action::Search)
            .menu("Edit")
            .after(Action::SelectAll.name()),
        view("Increase Font Size", Action::FontSizeUp),
        view("Decrease Font Size", Action::FontSizeDown),
        view("Reset Font Size", Action::FontSizeReset),
        MenuItem::separator().menu("View"),
        view("Switch Theme…", Action::SwitchTheme),
    ]);
    items
}
