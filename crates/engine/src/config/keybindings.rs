//! `[keybindings]`: chords the window handles itself instead of sending them to the terminal,
//! written `"ctrl+shift+c" = "copy"`. `"none"` unbinds a default chord so the application gets it.

use std::ops::BitOr;

/// What a bound chord does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Copy,
    Paste,
    NewWindow,
    FontSizeUp,
    FontSizeDown,
    FontSizeReset,
    Search,
    ScrollPageUp,
    ScrollPageDown,
    ScrollToTop,
    ScrollToBottom,
    ScrollToPromptPrev,
    ScrollToPromptNext,
    SelectLastOutput,
    ClearScrollback,
}

/// Action names as written in the config.
pub const ACTIONS: &[(&str, Action)] = &[
    ("copy", Action::Copy),
    ("paste", Action::Paste),
    ("new_window", Action::NewWindow),
    ("font_size_up", Action::FontSizeUp),
    ("font_size_down", Action::FontSizeDown),
    ("font_size_reset", Action::FontSizeReset),
    ("search", Action::Search),
    ("scroll_page_up", Action::ScrollPageUp),
    ("scroll_page_down", Action::ScrollPageDown),
    ("scroll_to_top", Action::ScrollToTop),
    ("scroll_to_bottom", Action::ScrollToBottom),
    ("scroll_to_prompt_prev", Action::ScrollToPromptPrev),
    ("scroll_to_prompt_next", Action::ScrollToPromptNext),
    ("select_last_output", Action::SelectLastOutput),
    ("clear_scrollback", Action::ClearScrollback),
];

impl Action {
    pub fn from_name(name: &str) -> Option<Action> {
        ACTIONS.iter().find(|(n, _)| *n == name).map(|&(_, a)| a)
    }

    pub fn name(self) -> &'static str {
        ACTIONS
            .iter()
            .find(|&&(_, a)| a == self)
            .map_or("", |(n, _)| n)
    }
}

/// The modifiers a chord holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ChordMods(u8);

impl ChordMods {
    pub const NONE: ChordMods = ChordMods(0);
    pub const CTRL: ChordMods = ChordMods(1);
    pub const SHIFT: ChordMods = ChordMods(2);
    pub const ALT: ChordMods = ChordMods(4);
    /// Cmd on macOS, the Windows or Super key elsewhere.
    pub const SUPER: ChordMods = ChordMods(8);

    pub const fn contains(self, other: ChordMods) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn without(self, other: ChordMods) -> ChordMods {
        ChordMods(self.0 & !other.0)
    }
}

impl BitOr for ChordMods {
    type Output = ChordMods;

    fn bitor(self, rhs: ChordMods) -> ChordMods {
        ChordMods(self.0 | rhs.0)
    }
}

/// The key of a chord: a character (lowercase) or a named key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChordKey {
    Char(char),
    Enter,
    Tab,
    Escape,
    Space,
    Backspace,
    Delete,
    Insert,
    Home,
    End,
    PageUp,
    PageDown,
    Up,
    Down,
    Left,
    Right,
    /// F1–F24.
    F(u8),
}

const NAMED: &[(&str, ChordKey)] = &[
    ("enter", ChordKey::Enter),
    ("return", ChordKey::Enter),
    ("tab", ChordKey::Tab),
    ("escape", ChordKey::Escape),
    ("esc", ChordKey::Escape),
    ("space", ChordKey::Space),
    ("backspace", ChordKey::Backspace),
    ("delete", ChordKey::Delete),
    ("insert", ChordKey::Insert),
    ("home", ChordKey::Home),
    ("end", ChordKey::End),
    ("page_up", ChordKey::PageUp),
    ("page_down", ChordKey::PageDown),
    ("up", ChordKey::Up),
    ("down", ChordKey::Down),
    ("left", ChordKey::Left),
    ("right", ChordKey::Right),
    ("plus", ChordKey::Char('+')),
    ("minus", ChordKey::Char('-')),
    ("equal", ChordKey::Char('=')),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Chord {
    pub mods: ChordMods,
    pub key: ChordKey,
}

impl Chord {
    /// Parses `mod+mod+key`: modifiers `ctrl`, `shift`, `alt` (or `option`) and `super`
    /// (or `cmd`), then one character or a key name (`enter`, `page_up`, `f5`, `plus`, ...).
    /// Case doesn't matter.
    pub fn parse(s: &str) -> Option<Chord> {
        let s = s.trim().to_ascii_lowercase();
        let (mods, key) = match s.strip_suffix("++") {
            Some(mods) => (mods, "+"),
            None => match s.rsplit_once('+') {
                Some((mods, key)) => (mods, key),
                None => ("", s.as_str()),
            },
        };
        let mut held = ChordMods::NONE;
        for m in mods.split('+').filter(|m| !m.is_empty()) {
            held = held
                | match m.trim() {
                    "ctrl" | "control" => ChordMods::CTRL,
                    "shift" => ChordMods::SHIFT,
                    "alt" | "option" | "opt" => ChordMods::ALT,
                    "super" | "cmd" | "command" | "logo" => ChordMods::SUPER,
                    _ => return None,
                };
        }
        let key = key.trim();
        let mut chars = key.chars();
        let key = match (chars.next(), chars.next()) {
            (Some(c), None) if !c.is_whitespace() => ChordKey::Char(c),
            _ => match NAMED.iter().find(|(n, _)| *n == key) {
                Some(&(_, k)) => k,
                None => {
                    let n: u8 = key.strip_prefix('f')?.parse().ok()?;
                    if !(1..=24).contains(&n) {
                        return None;
                    }
                    ChordKey::F(n)
                }
            },
        };
        Some(Chord { mods: held, key })
    }
}

/// The chords the window handles, each with its action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keybindings {
    bindings: Vec<(Chord, Action)>,
}

impl Keybindings {
    pub fn iter(&self) -> impl Iterator<Item = &(Chord, Action)> {
        self.bindings.iter()
    }

    /// Binds `chord` to `action`, replacing what it was bound to; `None` unbinds it.
    pub fn bind(&mut self, chord: Chord, action: Option<Action>) {
        self.bindings.retain(|(c, _)| *c != chord);
        if let Some(action) = action {
            self.bindings.push((chord, action));
        }
    }

    /// The chords bound to `action`, in binding order.
    pub fn chords(&self, action: Action) -> impl Iterator<Item = Chord> + '_ {
        self.bindings
            .iter()
            .filter(move |(_, a)| *a == action)
            .map(|(c, _)| *c)
    }
}

/// macOS uses Cmd; elsewhere Ctrl+Shift for what would clash with control characters, and
/// plain Ctrl for the font size, as most terminals do.
#[cfg(target_os = "macos")]
const DEFAULTS: &[(&str, Action)] = &[
    ("cmd+c", Action::Copy),
    ("cmd+v", Action::Paste),
    ("cmd+n", Action::NewWindow),
    ("cmd+=", Action::FontSizeUp),
    ("cmd+plus", Action::FontSizeUp),
    ("cmd+-", Action::FontSizeDown),
    ("cmd+0", Action::FontSizeReset),
    ("cmd+f", Action::Search),
    ("shift+page_up", Action::ScrollPageUp),
    ("shift+page_down", Action::ScrollPageDown),
    ("cmd+home", Action::ScrollToTop),
    ("cmd+end", Action::ScrollToBottom),
    ("cmd+up", Action::ScrollToPromptPrev),
    ("cmd+down", Action::ScrollToPromptNext),
    ("cmd+shift+a", Action::SelectLastOutput),
    ("cmd+k", Action::ClearScrollback),
];

#[cfg(not(target_os = "macos"))]
const DEFAULTS: &[(&str, Action)] = &[
    ("ctrl+shift+c", Action::Copy),
    ("ctrl+shift+v", Action::Paste),
    ("shift+insert", Action::Paste),
    ("ctrl+shift+n", Action::NewWindow),
    ("ctrl+=", Action::FontSizeUp),
    ("ctrl+plus", Action::FontSizeUp),
    ("ctrl+-", Action::FontSizeDown),
    ("ctrl+0", Action::FontSizeReset),
    ("ctrl+shift+f", Action::Search),
    ("shift+page_up", Action::ScrollPageUp),
    ("shift+page_down", Action::ScrollPageDown),
    ("ctrl+shift+home", Action::ScrollToTop),
    ("ctrl+shift+end", Action::ScrollToBottom),
    ("ctrl+shift+z", Action::ScrollToPromptPrev),
    ("ctrl+shift+x", Action::ScrollToPromptNext),
    ("ctrl+shift+g", Action::SelectLastOutput),
    ("ctrl+shift+k", Action::ClearScrollback),
];

impl Default for Keybindings {
    fn default() -> Self {
        let bindings = DEFAULTS
            .iter()
            .filter_map(|&(chord, action)| Some((Chord::parse(chord)?, action)))
            .collect();
        Keybindings { bindings }
    }
}
