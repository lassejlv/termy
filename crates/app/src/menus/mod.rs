//! The native menus, filled from the `[keybindings]` actions so each item shows the chord bound
//! to it now: the macOS menu bar (`bar`) and a pane's right-click menu (`context`), which
//! Linux draws in the window (`fallback`) because Rune has no native menus there.

mod bar;
mod context;
mod fallback;

pub use bar::{bar, items as bar_items, refresh_bar};
pub use context::open as open_context;
pub use fallback::{Fallback, on_key as fallback_key, on_popup_menu, view as fallback_view};

use rune::{Shortcut, Tx};
use termy_engine::config::{Action, Chord, ChordKey, ChordMods, Keybindings};

use crate::app::Term;

/// The shortcut a menu shows beside `action`: the first of its chords Rune can name.
pub fn shortcut(keys: &Keybindings, action: Action) -> Option<Shortcut> {
    keys.chords(action).find_map(chord_shortcut)
}

fn chord_shortcut(chord: Chord) -> Option<Shortcut> {
    let mut mods = chord.mods;
    let key = match chord.key {
        ChordKey::Char('+') => {
            mods = mods | ChordMods::SHIFT;
            "equal".to_owned()
        }
        ChordKey::Char(c) if c.is_ascii_graphic() => c.to_string(),
        ChordKey::Char(_) => return None,
        ChordKey::Enter => "enter".to_owned(),
        ChordKey::Tab => "tab".to_owned(),
        ChordKey::Escape => "escape".to_owned(),
        ChordKey::Space => "space".to_owned(),
        ChordKey::Backspace => "backspace".to_owned(),
        ChordKey::Delete => "delete".to_owned(),
        ChordKey::Insert => "insert".to_owned(),
        ChordKey::Home => "home".to_owned(),
        ChordKey::End => "end".to_owned(),
        ChordKey::PageUp => "pageup".to_owned(),
        ChordKey::PageDown => "pagedown".to_owned(),
        ChordKey::Up => "up".to_owned(),
        ChordKey::Down => "down".to_owned(),
        ChordKey::Left => "left".to_owned(),
        ChordKey::Right => "right".to_owned(),
        ChordKey::F(n) => format!("f{n}"),
    };
    let mut accelerator = String::new();
    for (bit, name) in [
        (ChordMods::CTRL, "ctrl"),
        (ChordMods::ALT, "alt"),
        (ChordMods::SHIFT, "shift"),
        (ChordMods::SUPER, "super"),
    ] {
        if mods.contains(bit) {
            accelerator.push_str(name);
            accelerator.push('+');
        }
    }
    accelerator.push_str(&key);
    accelerator.parse().ok()
}

impl Term {
    /// A menu item was picked: its action, on the find or name field when one has the keyboard
    /// and the action edits text there. A closed window's menu bar runs only the app's own
    /// actions.
    pub fn menu_action(&mut self, action: Action, tx: &mut Tx) {
        let app_wide = matches!(
            action,
            Action::Quit | Action::AppInfo | Action::CheckForUpdates | Action::OpenConfig
        );
        if self.closed && !app_wide {
            return;
        }
        if crate::keys::edit_focused_field(self, action, tx) {
            return;
        }
        self.touch(tx);
        self.run(action, tx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(keys: &Keybindings, action: Action) -> Option<String> {
        shortcut(keys, action).map(|s| s.to_string())
    }

    #[test]
    fn items_show_the_chord_bound_now() {
        let mut keys = Keybindings::default();
        let (copy, split) = if cfg!(target_os = "macos") {
            ("super+c", "super+d")
        } else {
            ("ctrl+shift+c", "ctrl+shift+d")
        };
        assert_eq!(named(&keys, Action::Copy).as_deref(), Some(copy));
        assert_eq!(named(&keys, Action::SplitRight).as_deref(), Some(split));
        assert_eq!(
            named(&keys, Action::SwitchTheme),
            None,
            "unbound by default"
        );
        for (chord, _) in keys.clone().iter().filter(|(_, a)| *a == Action::Copy) {
            keys.bind(*chord, None);
        }
        keys.bind(Chord::parse("alt+y").unwrap(), Some(Action::Copy));
        keys.bind(
            Chord::parse("ctrl+alt+t").unwrap(),
            Some(Action::SwitchTheme),
        );
        assert_eq!(named(&keys, Action::Copy).as_deref(), Some("alt+y"));
        assert_eq!(
            named(&keys, Action::SwitchTheme).as_deref(),
            Some("ctrl+alt+t")
        );
    }

    #[test]
    fn chords_name_their_keys_as_rune_does() {
        let name = |s: &str| chord_shortcut(Chord::parse(s).unwrap()).map(|s| s.to_string());
        assert_eq!(
            name("cmd+shift+]").as_deref(),
            Some("shift+super+bracketright")
        );
        assert_eq!(name("ctrl+=").as_deref(), Some("ctrl+equal"));
        assert_eq!(name("ctrl+plus").as_deref(), Some("ctrl+shift+equal"));
        assert_eq!(name("cmd+,").as_deref(), Some("super+comma"));
        assert_eq!(name("shift+page_up").as_deref(), Some("shift+pageup"));
        assert_eq!(name("f11").as_deref(), Some("f11"));
        assert_eq!(name("ctrl+æ"), None, "no US key to show");
    }
}
