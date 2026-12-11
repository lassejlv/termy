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
    /// Select all of the scrollback and the screen.
    SelectAll,
    /// With the find panel open: the next older match, the next newer one, case sensitivity
    /// on or off, and closing it. Their chords reach the terminal while it is closed.
    SearchNext,
    SearchPrevious,
    ToggleSearchCaseSensitive,
    ToggleSearchRegex,
    CloseSearch,
    ClearScrollback,
    /// Clear the scrollback and the screen but for the cursor's line (at a prompt, the
    /// prompt), which moves to the top.
    ClearScreen,
    NewTab,
    CloseTab,
    NextTab,
    PrevTab,
    MoveTabLeft,
    MoveTabRight,
    /// The tab at this place, 1–9 (9 is the last tab).
    SelectTab(u8),
    SplitRight,
    SplitDown,
    /// Focus the pane next to the focused one on this side.
    FocusPane(Side),
    /// Focus the pane at this place in the tab, 1–9 in layout order (9 is the last pane).
    FocusPaneAt(u8),
    /// Focus the next pane in layout order, or the previous one, wrapping round.
    FocusPaneNext,
    FocusPanePrevious,
    /// Move the edge of the focused pane's split towards this side.
    ResizePane(Side),
    EqualizePanes,
    /// Close the focused pane; its tab with the last pane, the window with the last tab.
    ClosePane,
    /// Show the focused pane alone in its tab, or all of them again.
    ZoomPane,
    /// Open the config file in the system's text editor.
    OpenConfig,
    /// Edit the current tab's name in its place in the tab row; an empty name gives the tab
    /// its automatic title back.
    RenameTab,
    /// Show the tab bar or hide it, whatever `[window] tab_bar` says, until toggled again.
    ToggleTabBar,
    Quit,
    MinimizeWindow,
    RestartApp,
    SwitchTheme,
    PrettifyConfig,
    AppInfo,
    CheckForUpdates,
    ViewReleaseNotes,
    BrowseReleaseNotes,
    SetDefaultTerminal,
}

/// A direction from a pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    Left,
    Right,
    Up,
    Down,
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
    ("select_all", Action::SelectAll),
    ("search_next", Action::SearchNext),
    ("search_previous", Action::SearchPrevious),
    (
        "toggle_search_case_sensitive",
        Action::ToggleSearchCaseSensitive,
    ),
    ("toggle_search_regex", Action::ToggleSearchRegex),
    ("close_search", Action::CloseSearch),
    ("clear_scrollback", Action::ClearScrollback),
    ("clear_screen", Action::ClearScreen),
    ("new_tab", Action::NewTab),
    ("close_tab", Action::CloseTab),
    ("next_tab", Action::NextTab),
    ("prev_tab", Action::PrevTab),
    ("move_tab_left", Action::MoveTabLeft),
    ("move_tab_right", Action::MoveTabRight),
    ("select_tab_1", Action::SelectTab(1)),
    ("select_tab_2", Action::SelectTab(2)),
    ("select_tab_3", Action::SelectTab(3)),
    ("select_tab_4", Action::SelectTab(4)),
    ("select_tab_5", Action::SelectTab(5)),
    ("select_tab_6", Action::SelectTab(6)),
    ("select_tab_7", Action::SelectTab(7)),
    ("select_tab_8", Action::SelectTab(8)),
    ("select_tab_9", Action::SelectTab(9)),
    ("split_right", Action::SplitRight),
    ("split_down", Action::SplitDown),
    ("focus_pane_left", Action::FocusPane(Side::Left)),
    ("focus_pane_right", Action::FocusPane(Side::Right)),
    ("focus_pane_up", Action::FocusPane(Side::Up)),
    ("focus_pane_down", Action::FocusPane(Side::Down)),
    ("focus_pane_1", Action::FocusPaneAt(1)),
    ("focus_pane_2", Action::FocusPaneAt(2)),
    ("focus_pane_3", Action::FocusPaneAt(3)),
    ("focus_pane_4", Action::FocusPaneAt(4)),
    ("focus_pane_5", Action::FocusPaneAt(5)),
    ("focus_pane_6", Action::FocusPaneAt(6)),
    ("focus_pane_7", Action::FocusPaneAt(7)),
    ("focus_pane_8", Action::FocusPaneAt(8)),
    ("focus_pane_9", Action::FocusPaneAt(9)),
    ("focus_pane_next", Action::FocusPaneNext),
    ("focus_pane_previous", Action::FocusPanePrevious),
    ("resize_pane_left", Action::ResizePane(Side::Left)),
    ("resize_pane_right", Action::ResizePane(Side::Right)),
    ("resize_pane_up", Action::ResizePane(Side::Up)),
    ("resize_pane_down", Action::ResizePane(Side::Down)),
    ("equalize_panes", Action::EqualizePanes),
    ("close_pane", Action::ClosePane),
    ("zoom_pane", Action::ZoomPane),
    ("open_config", Action::OpenConfig),
    ("rename_tab", Action::RenameTab),
    ("toggle_tab_bar_visibility", Action::ToggleTabBar),
    // Quit the app: every window, asking first where a program runs.
    ("quit", Action::Quit),
    ("minimize_window", Action::MinimizeWindow),
    // Start the app again: the same binary, a fresh process.
    ("restart_app", Action::RestartApp),
    // Pick a theme from a searchable list; the pick is written to the config file.
    ("switch_theme", Action::SwitchTheme),
    // Rewrite the config file canonically formatted, keeping its comments.
    ("prettify_config", Action::PrettifyConfig),
    // The app's version and build: the About panel on macOS, a dialog elsewhere.
    ("app_info", Action::AppInfo),
    // Ask GitHub for a newer release now, whatever `general.auto_update` says.
    ("check_for_updates", Action::CheckForUpdates),
    // The running version's release notes, in the browser.
    ("view_release_notes", Action::ViewReleaseNotes),
    // Every release's notes, in the browser.
    ("browse_release_notes", Action::BrowseReleaseNotes),
    // Make Termy the system's default terminal where the system has one.
    ("set_default_terminal", Action::SetDefaultTerminal),
];

impl Action {
    /// Whether the action only acts while the find panel is open: its chord reaches the
    /// terminal otherwise (Escape above all).
    pub fn needs_search(self) -> bool {
        matches!(
            self,
            Action::SearchNext
                | Action::SearchPrevious
                | Action::ToggleSearchCaseSensitive
                | Action::ToggleSearchRegex
                | Action::CloseSearch
        )
    }

    pub fn from_name(name: &str) -> Option<Action> {
        let name = match name {
            "cycle_tabs" | "switch_tab_right" => "next_tab",
            "switch_tab_left" => "prev_tab",
            "close_pane_or_tab" => "close_pane",
            "split_pane_vertical" => "split_right",
            "split_pane_horizontal" => "split_down",
            "toggle_pane_zoom" => "zoom_pane",
            name => name,
        };
        if let Some([digit @ b'1'..=b'9']) = name.strip_prefix("switch_to_tab_").map(str::as_bytes)
        {
            return Some(Action::SelectTab(digit - b'0'));
        }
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
    /// Cmd on macOS, Ctrl elsewhere: the platform's command modifier.
    pub const SECONDARY: ChordMods = if cfg!(target_os = "macos") {
        ChordMods::SUPER
    } else {
        ChordMods::CTRL
    };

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
    /// Parses `mod+mod+key`: modifiers `ctrl`, `shift`, `alt` (or `option`), `super`
    /// (or `cmd`) and `secondary` (Cmd on macOS, Ctrl elsewhere), then one character or a key
    /// name (`enter`, `page_up`, `f5`, `plus`, ...). Case doesn't matter.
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
                    "secondary" => ChordMods::SECONDARY,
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
    /// Removes every binding so far, defaults included (`clear = true`).
    pub fn clear(&mut self) {
        self.bindings.clear();
    }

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
    ("cmd+a", Action::SelectAll),
    ("cmd+g", Action::SearchNext),
    ("cmd+shift+g", Action::SearchPrevious),
    ("cmd+alt+c", Action::ToggleSearchCaseSensitive),
    ("cmd+alt+r", Action::ToggleSearchRegex),
    ("escape", Action::CloseSearch),
    ("cmd+k", Action::ClearScreen),
    ("cmd+alt+k", Action::ClearScrollback),
    ("cmd+t", Action::NewTab),
    ("cmd+alt+w", Action::CloseTab),
    ("cmd+shift+]", Action::NextTab),
    ("cmd+shift+[", Action::PrevTab),
    ("ctrl+tab", Action::NextTab),
    ("ctrl+shift+tab", Action::PrevTab),
    ("cmd+shift+left", Action::MoveTabLeft),
    ("cmd+shift+right", Action::MoveTabRight),
    ("cmd+1", Action::SelectTab(1)),
    ("cmd+2", Action::SelectTab(2)),
    ("cmd+3", Action::SelectTab(3)),
    ("cmd+4", Action::SelectTab(4)),
    ("cmd+5", Action::SelectTab(5)),
    ("cmd+6", Action::SelectTab(6)),
    ("cmd+7", Action::SelectTab(7)),
    ("cmd+8", Action::SelectTab(8)),
    ("cmd+9", Action::SelectTab(9)),
    ("cmd+d", Action::SplitRight),
    ("cmd+shift+d", Action::SplitDown),
    ("cmd+alt+left", Action::FocusPane(Side::Left)),
    ("cmd+alt+right", Action::FocusPane(Side::Right)),
    ("cmd+alt+up", Action::FocusPane(Side::Up)),
    ("cmd+alt+down", Action::FocusPane(Side::Down)),
    ("cmd+]", Action::FocusPaneNext),
    ("cmd+o", Action::FocusPaneNext),
    ("cmd+[", Action::FocusPanePrevious),
    ("cmd+alt+1", Action::FocusPaneAt(1)),
    ("cmd+alt+2", Action::FocusPaneAt(2)),
    ("cmd+alt+3", Action::FocusPaneAt(3)),
    ("cmd+alt+4", Action::FocusPaneAt(4)),
    ("cmd+alt+5", Action::FocusPaneAt(5)),
    ("cmd+alt+6", Action::FocusPaneAt(6)),
    ("cmd+alt+7", Action::FocusPaneAt(7)),
    ("cmd+alt+8", Action::FocusPaneAt(8)),
    ("cmd+alt+9", Action::FocusPaneAt(9)),
    ("cmd+ctrl+left", Action::ResizePane(Side::Left)),
    ("cmd+ctrl+right", Action::ResizePane(Side::Right)),
    ("cmd+ctrl+up", Action::ResizePane(Side::Up)),
    ("cmd+ctrl+down", Action::ResizePane(Side::Down)),
    ("cmd+alt+shift+left", Action::ResizePane(Side::Left)),
    ("cmd+alt+shift+right", Action::ResizePane(Side::Right)),
    ("cmd+alt+shift+up", Action::ResizePane(Side::Up)),
    ("cmd+alt+shift+down", Action::ResizePane(Side::Down)),
    ("cmd+ctrl+=", Action::EqualizePanes),
    ("cmd+w", Action::ClosePane),
    ("cmd+shift+enter", Action::ZoomPane),
    ("cmd+enter", Action::ZoomPane),
    ("cmd+,", Action::OpenConfig),
    ("cmd+shift+i", Action::RenameTab),
    ("cmd+shift+t", Action::ToggleTabBar),
    ("cmd+q", Action::Quit),
    ("cmd+m", Action::MinimizeWindow),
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
    ("ctrl+shift+a", Action::SelectAll),
    ("f3", Action::SearchNext),
    ("shift+f3", Action::SearchPrevious),
    ("ctrl+shift+alt+c", Action::ToggleSearchCaseSensitive),
    ("ctrl+shift+alt+r", Action::ToggleSearchRegex),
    ("escape", Action::CloseSearch),
    ("ctrl+shift+k", Action::ClearScreen),
    ("ctrl+shift+alt+k", Action::ClearScrollback),
    ("ctrl+shift+t", Action::NewTab),
    ("ctrl+shift+alt+w", Action::CloseTab),
    ("ctrl+tab", Action::NextTab),
    ("ctrl+shift+tab", Action::PrevTab),
    ("ctrl+page_down", Action::NextTab),
    ("ctrl+page_up", Action::PrevTab),
    ("ctrl+shift+page_up", Action::MoveTabLeft),
    ("ctrl+shift+page_down", Action::MoveTabRight),
    ("alt+1", Action::SelectTab(1)),
    ("alt+2", Action::SelectTab(2)),
    ("alt+3", Action::SelectTab(3)),
    ("alt+4", Action::SelectTab(4)),
    ("alt+5", Action::SelectTab(5)),
    ("alt+6", Action::SelectTab(6)),
    ("alt+7", Action::SelectTab(7)),
    ("alt+8", Action::SelectTab(8)),
    ("alt+9", Action::SelectTab(9)),
    ("ctrl+shift+d", Action::SplitRight),
    ("ctrl+shift+o", Action::SplitRight),
    ("ctrl+shift+e", Action::SplitDown),
    ("ctrl+shift+alt+d", Action::SplitDown),
    ("ctrl+alt+left", Action::FocusPane(Side::Left)),
    ("ctrl+alt+right", Action::FocusPane(Side::Right)),
    ("ctrl+alt+up", Action::FocusPane(Side::Up)),
    ("ctrl+alt+down", Action::FocusPane(Side::Down)),
    ("ctrl+shift+]", Action::FocusPaneNext),
    ("ctrl+shift+[", Action::FocusPanePrevious),
    ("ctrl+shift+1", Action::FocusPaneAt(1)),
    ("ctrl+shift+2", Action::FocusPaneAt(2)),
    ("ctrl+shift+3", Action::FocusPaneAt(3)),
    ("ctrl+shift+4", Action::FocusPaneAt(4)),
    ("ctrl+shift+5", Action::FocusPaneAt(5)),
    ("ctrl+shift+6", Action::FocusPaneAt(6)),
    ("ctrl+shift+7", Action::FocusPaneAt(7)),
    ("ctrl+shift+8", Action::FocusPaneAt(8)),
    ("ctrl+shift+9", Action::FocusPaneAt(9)),
    ("ctrl+shift+alt+left", Action::ResizePane(Side::Left)),
    ("ctrl+shift+alt+right", Action::ResizePane(Side::Right)),
    ("ctrl+shift+alt+up", Action::ResizePane(Side::Up)),
    ("ctrl+shift+alt+down", Action::ResizePane(Side::Down)),
    ("ctrl+shift+alt+=", Action::EqualizePanes),
    ("ctrl+shift+w", Action::ClosePane),
    ("ctrl+shift+enter", Action::ZoomPane),
    ("ctrl+,", Action::OpenConfig),
    ("ctrl+shift+alt+i", Action::RenameTab),
    ("ctrl+shift+alt+t", Action::ToggleTabBar),
    ("ctrl+shift+q", Action::Quit),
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
