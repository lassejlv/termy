//! Keys from Rune to the terminal: chords bound in `[keybindings]` first, then every other key
//! encoded for the application (legacy xterm or kitty, as the terminal's modes say).

use rune::{Key as RuneKey, KeyEvent as RuneKeyEvent, KeyPlatform, Modifier, PhysicalKeyCode, Tx};
use termy_engine::config::{Action, ChordKey, ChordMods, Keybindings};
use termy_engine::{Key, KeyAction, KeyEvent, Keypad, KittyFlags, ModifierKey, Mods};

use crate::app::Term;

/// Every key the window gets, before Rune's focus navigation (so Tab reaches the shell); and,
/// as the window's `on_key`, lone modifier keys, which Rune hands only there.
pub fn on_key(s: &mut Term, ev: &RuneKeyEvent, tx: &mut Tx) -> bool {
    tx.instant();
    let mut hinted = false;
    if let RuneKey::Modifier { modifier, pressed } = ev.key {
        let hints = tab_hints(s, &ev.mods, modifier, pressed);
        hinted = hints != s.tab_hints;
        s.tab_hints = hints;
        hinted |= relink(s, &ev.mods, modifier, pressed);
    }
    if s.confirm.is_some() {
        // Its native dialog takes the answer; the terminal gets no keys meanwhile.
        s.taken.add(tx.physical_key(), &ev.key);
        return true;
    }
    if s.extras.picker.is_some() {
        s.taken.add(tx.physical_key(), &ev.key);
        crate::themes::on_key(s, ev, tx);
        return true;
    }
    if s.open_menu().is_some() {
        s.taken.add(tx.physical_key(), &ev.key);
        crate::menus::fallback_key(s, ev, tx);
        return true;
    }
    let alt_screen = s.pane().modes.alt_screen;
    let renaming =
        tx.focused() == Some(crate::rename::FIELD) && s.tabs.iter().any(|t| t.rename.is_some());
    let searching = s.pane().search.is_some() && !renaming && !s.waiting_for_tab();
    let field = renaming || searching && tx.focused() == Some(crate::searchbar::FIELD);
    let bound = binding(&s.config.keybindings, ev, tx.key_base(), alt_screen)
        .filter(|&a| {
            !s.client.as_ref().is_some_and(|c| c.legacy()) || !manages_panes(a, s.tab().panes.len())
        })
        .filter(|a| searching || !a.needs_search());
    if let Some(action) = bound {
        if field && !window_level(action) && !action.needs_search() {
            return field_action(s, ev, action, renaming, tx);
        }
        s.taken.add(tx.physical_key(), &ev.key);
        s.touch(tx);
        s.run(action, tx);
        return true;
    }
    if renaming {
        if !s.rename_key(ev, tx) {
            return false;
        }
        tx.instant();
        s.taken.add(tx.physical_key(), &ev.key);
        return true;
    }
    if searching {
        let ours = matches!(
            ev.key,
            RuneKey::Escape | RuneKey::Enter | RuneKey::Up | RuneKey::Down
        );
        if field && !ours {
            return false;
        }
        s.taken.add(tx.physical_key(), &ev.key);
        s.search_key(ev, tx);
        return true;
    }
    // Lone modifier presses and releases reach the application only with kitty's "report all
    // keys"; otherwise they stay with the window (an Alt tap, a held modifier for a click).
    if matches!(ev.key, RuneKey::Modifier { .. })
        && s.pane().modes.kitty_flags & KittyFlags::REPORT_ALL_KEYS == 0
    {
        return hinted;
    }
    let action = if tx.key_repeat() {
        KeyAction::Repeat
    } else {
        KeyAction::Press
    };
    send(s, ev, action, tx)
}

fn manages_panes(action: Action, panes: usize) -> bool {
    action == Action::ClosePane && panes > 1
        || matches!(
            action,
            Action::SplitRight
                | Action::SplitDown
                | Action::FocusPane(_)
                | Action::FocusPaneAt(_)
                | Action::FocusPaneNext
                | Action::FocusPanePrevious
                | Action::ResizePane(_)
                | Action::EqualizePanes
                | Action::ZoomPane
        )
}

/// Actions that stay the window's while the find field has the keyboard: tabs, panes,
/// windows, the font size and the config. Every other chord is the field's.
fn window_level(action: Action) -> bool {
    !matches!(
        action,
        Action::Copy
            | Action::Paste
            | Action::SelectAll
            | Action::SelectLastOutput
            | Action::ScrollPageUp
            | Action::ScrollPageDown
            | Action::ScrollToTop
            | Action::ScrollToBottom
            | Action::ScrollToPromptPrev
            | Action::ScrollToPromptNext
            | Action::ClearScreen
            | Action::ClearScrollback
    )
}

/// A chord for the terminal while a text field (the tab's name with `renaming`, else the find
/// panel's) has the keyboard: select all, copy and paste act on the field (their platform chords
/// too: `ctrl+shift+a` selects the field's text), and the field gets every other one to handle
/// as text fields do, or not at all.
fn field_action(
    s: &mut Term,
    ev: &RuneKeyEvent,
    action: Action,
    renaming: bool,
    tx: &mut Tx,
) -> bool {
    if !edit_field(s, action, renaming, tx) {
        return false;
    }
    s.taken.add(tx.physical_key(), &ev.key);
    true
}

/// A menu's Copy, Paste or Select All while the tab's name or the find panel has the keyboard:
/// it acts on that field, as its chord would. False when no field has it.
pub fn edit_focused_field(s: &mut Term, action: Action, tx: &mut Tx) -> bool {
    let renaming =
        tx.focused() == Some(crate::rename::FIELD) && s.tabs.iter().any(|t| t.rename.is_some());
    let searching = s.pane().search.is_some() && tx.focused() == Some(crate::searchbar::FIELD);
    (renaming || searching) && edit_field(s, action, renaming, tx)
}

/// Select all, copy and paste on the tab's name (`renaming`) or the find panel's field.
fn edit_field(s: &mut Term, action: Action, renaming: bool, tx: &mut Tx) -> bool {
    let field = if renaming {
        s.tabs.iter_mut().find_map(|t| t.rename.as_mut())
    } else {
        s.pane_mut().search.as_mut().map(|s| &mut s.field)
    };
    let Some(field) = field else {
        return false;
    };
    match action {
        Action::SelectAll => {
            field.anchor = 0;
            field.focus = field.text.len();
        }
        Action::Copy => {
            let (a, b) = (field.anchor.min(field.focus), field.anchor.max(field.focus));
            let text = field.text.get(a..b).unwrap_or_default();
            if !text.is_empty() {
                tx.copy(text.to_owned());
            }
        }
        Action::Paste => tx.request_paste(),
        _ => return false,
    }
    tx.instant();
    true
}

/// Whether the tabs show their numbers (`[tabs] tab_switch_modifier_hints`): while exactly the
/// modifiers of the `select_tab_1` chord are held, after a press or release of `modifier`.
fn tab_hints(s: &Term, mods: &rune::Mods, modifier: Modifier, pressed: bool) -> bool {
    if !s.config.tabs.tab_switch_modifier_hints {
        return false;
    }
    let Some(chord) = s.config.keybindings.chords(Action::SelectTab(1)).next() else {
        return false;
    };
    let bit = match modifier {
        Modifier::ShiftLeft | Modifier::ShiftRight => ChordMods::SHIFT,
        Modifier::ControlLeft | Modifier::ControlRight => ChordMods::CTRL,
        Modifier::AltLeft | Modifier::AltRight => ChordMods::ALT,
        Modifier::SuperLeft | Modifier::SuperRight => ChordMods::SUPER,
        _ => ChordMods::NONE,
    };
    let mut held = ChordMods::NONE;
    for (on, b) in [
        (mods.ctrl, ChordMods::CTRL),
        (mods.shift, ChordMods::SHIFT),
        (mods.alt, ChordMods::ALT),
        (mods.logo, ChordMods::SUPER),
    ] {
        if on {
            held = held | b;
        }
    }
    let held = if pressed {
        held | bit
    } else {
        held.without(bit)
    };
    held == chord.mods
}

/// Detects the link under the pointer again once the open modifier is pressed or released.
fn relink(s: &mut Term, mods: &rune::Mods, modifier: Modifier, pressed: bool) -> bool {
    let held = crate::links::held(
        s.config.links.open_modifier,
        mods,
        Some((modifier, pressed)),
    );
    let cell = s.pane().pointer.hovered;
    s.detect_hover(cell, held)
}

/// Key releases, which only the kitty protocol's event types report, and only for keys whose
/// press the application got.
pub fn on_key_up(s: &mut Term, ev: &RuneKeyEvent, tx: &mut Tx) -> bool {
    let mut hinted = false;
    if let RuneKey::Modifier { modifier, .. } = ev.key {
        let hints = tab_hints(s, &ev.mods, modifier, false);
        hinted = hints != s.tab_hints;
        s.tab_hints = hints;
        hinted |= relink(s, &ev.mods, modifier, false);
    }
    if s.taken.release(tx.physical_key(), &ev.key) {
        return true;
    }
    if tx.focused() == Some(crate::rename::FIELD) || s.pane().search.is_some() {
        return hinted;
    }
    if s.pane().modes.kitty_flags & KittyFlags::REPORT_EVENT_TYPES == 0 {
        if hinted {
            tx.instant();
        }
        return hinted;
    }
    tx.instant();
    send(s, ev, KeyAction::Release, tx)
}

/// Keys held down whose press a keybinding or the search bar took: their releases stay with
/// the window too.
#[derive(Default)]
pub struct Taken(Vec<(Option<PhysicalKeyCode>, RuneKey)>);

impl Taken {
    fn add(&mut self, physical: Option<PhysicalKeyCode>, key: &RuneKey) {
        if !self.0.iter().any(|taken| same(taken, physical, key)) {
            self.0.push((physical, key.clone()));
        }
    }

    /// Whether this release ends a taken press, which it forgets.
    fn release(&mut self, physical: Option<PhysicalKeyCode>, key: &RuneKey) -> bool {
        let Some(i) = self.0.iter().position(|taken| same(taken, physical, key)) else {
            return false;
        };
        self.0.swap_remove(i);
        true
    }

    /// The window lost the keyboard: no release will come.
    pub fn clear(&mut self) {
        self.0.clear();
    }
}

/// The same key: by where it sits when both events say, else by what it is.
fn same(
    (taken, taken_key): &(Option<PhysicalKeyCode>, RuneKey),
    physical: Option<PhysicalKeyCode>,
    key: &RuneKey,
) -> bool {
    match (taken, physical) {
        (Some(a), Some(b)) => *a == b,
        _ => taken_key == key,
    }
}

fn send(s: &mut Term, ev: &RuneKeyEvent, action: KeyAction, tx: &mut Tx) -> bool {
    let input = Input {
        physical: tx.physical_key(),
        base: tx.key_base(),
        caps_lock: tx.key_modifier_state().caps_lock(),
        num_lock: tx.key_modifier_state().num_lock(),
        mac: tx.key_platform() == KeyPlatform::Mac,
    };
    let Some(key) = engine_key(ev, &input, action) else {
        return false;
    };
    if key.action != KeyAction::Release && !matches!(key.key, Key::Modifier(_)) {
        s.touch(tx);
        if let Some(trace) = &s.trace {
            trace.borrow_mut().key();
        }
    }
    if s.waiting_for_tab() {
        s.tab_input(crate::tab_input::Input::Key(ev.clone(), input, action));
    } else {
        s.type_key(&key);
    }
    true
}

/// The action `keybindings` bind this key to. `base` is the character the key types with no
/// modifiers, so Ctrl+Shift+C is `ctrl+shift+c`; a chord without Shift also matches the
/// character Shift types (`ctrl+plus` is Ctrl+Shift+= on a US layout). A key that types a
/// non-ASCII character also matches as the US key at its place, which Rune hands as
/// `Key::Command` (Ctrl+Shift+С on a Russian layout is `ctrl+shift+c`). Scrolling through
/// history and between prompts acts on the main screen only: a full-screen application gets
/// those keys.
pub fn binding(
    keybindings: &Keybindings,
    ev: &RuneKeyEvent,
    base: Option<char>,
    alt_screen: bool,
) -> Option<Action> {
    let m = &ev.mods;
    let mut mods = ChordMods::NONE;
    for (held, bit) in [
        (m.ctrl, ChordMods::CTRL),
        (m.shift, ChordMods::SHIFT),
        (m.alt, ChordMods::ALT),
        (m.logo, ChordMods::SUPER),
    ] {
        if held {
            mods = mods | bit;
        }
    }
    let char_key = |typed: char| {
        let key = base.unwrap_or(typed).to_lowercase().next().unwrap_or(typed);
        let typed = typed.to_lowercase().next().unwrap_or(typed);
        let key = if key == ' ' {
            ChordKey::Space
        } else {
            ChordKey::Char(key)
        };
        (key, Some(ChordKey::Char(typed)))
    };
    let (key, typed) = match &ev.key {
        RuneKey::Command(c) => char_key(*c),
        RuneKey::Text(text) => char_key(single(text)?),
        RuneKey::Enter => (ChordKey::Enter, None),
        RuneKey::Tab => (ChordKey::Tab, None),
        RuneKey::Escape => (ChordKey::Escape, None),
        RuneKey::Backspace => (ChordKey::Backspace, None),
        RuneKey::Delete => (ChordKey::Delete, None),
        RuneKey::Insert => (ChordKey::Insert, None),
        RuneKey::Home => (ChordKey::Home, None),
        RuneKey::End => (ChordKey::End, None),
        RuneKey::PageUp => (ChordKey::PageUp, None),
        RuneKey::PageDown => (ChordKey::PageDown, None),
        RuneKey::Up => (ChordKey::Up, None),
        RuneKey::Down => (ChordKey::Down, None),
        RuneKey::Left => (ChordKey::Left, None),
        RuneKey::Right => (ChordKey::Right, None),
        RuneKey::Function(n) => (ChordKey::F(*n), None),
        _ => return None,
    };
    let us = match &ev.key {
        RuneKey::Command(c) if base.is_some_and(|b| !b.is_ascii()) => Some(ChordKey::Char(*c)),
        _ => None,
    };
    let shifted = mods.contains(ChordMods::SHIFT).then_some(typed).flatten();
    // A shifted glyph is a fallback, never a reason to shadow an exact
    // binding later in the list (e.g. Cmd+Shift+D versus Cmd+D).
    let mut fallback = None;
    for &(chord, action) in keybindings.iter() {
        if alt_screen && history(action) {
            continue;
        }
        if chord.mods == mods && (chord.key == key || us == Some(chord.key)) {
            return Some(action);
        }
        if shifted == Some(chord.key) && chord.mods == mods.without(ChordMods::SHIFT) {
            fallback = Some(action);
        }
    }
    fallback
}

/// Actions that move through the main screen's history.
fn history(action: Action) -> bool {
    matches!(
        action,
        Action::ScrollPageUp
            | Action::ScrollPageDown
            | Action::ScrollToTop
            | Action::ScrollToBottom
            | Action::ScrollToPromptPrev
            | Action::ScrollToPromptNext
            | Action::SelectLastOutput
    )
}

/// What Rune knows about a key beyond its `KeyEvent`.
#[derive(Clone, Copy, Default)]
pub struct Input {
    pub physical: Option<PhysicalKeyCode>,
    /// The character the key types with no modifiers on the current layout.
    pub base: Option<char>,
    pub caps_lock: bool,
    pub num_lock: bool,
    pub mac: bool,
}

/// The engine's view of a Rune key; `None` for keys a terminal doesn't send (media keys, lone
/// modifiers).
pub fn engine_key<'a>(
    ev: &'a RuneKeyEvent,
    input: &Input,
    mut action: KeyAction,
) -> Option<KeyEvent<'a>> {
    let m = &ev.mods;
    let mut mods = Mods::NONE;
    for (held, bit) in [
        (m.shift, Mods::SHIFT),
        (m.alt, Mods::ALT),
        (m.ctrl, Mods::CTRL),
        (m.logo, Mods::SUPER),
        (input.caps_lock, Mods::CAPS_LOCK),
        (input.num_lock, Mods::NUM_LOCK),
    ] {
        if held {
            mods |= bit;
        }
    }
    if input.mac
        && let Some((c, chord)) = mac_editing(ev)
    {
        return Some(KeyEvent {
            key: Key::Char(c),
            mods: mods.without(Mods::ALT).without(Mods::SUPER) | chord,
            action,
            text: "",
            shifted_key: None,
            base_layout_key: Some(c),
        });
    }
    let keypad = input.physical.and_then(|code| keypad(code, &ev.key));
    let named = |key: Key| keypad.unwrap_or(key);
    let (key, text) = match &ev.key {
        RuneKey::Text(text) => {
            let c = input
                .base
                .or_else(|| single(text).map(|c| c.to_lowercase().next().unwrap_or(c)))?;
            // Text an Option (macOS) or AltGr (Ctrl+Alt elsewhere) layout produced is the
            // character itself, not a chord.
            let composed =
                single(text).is_some_and(|t| t != c && t.to_lowercase().next() != Some(c));
            if composed && input.mac && m.alt && !m.ctrl {
                mods = mods.without(Mods::ALT);
            } else if composed && !input.mac && m.ctrl && m.alt {
                mods = mods.without(Mods::ALT).without(Mods::CTRL);
            }
            (keypad.unwrap_or(Key::Char(c)), text.as_str())
        }
        RuneKey::Command(c) => (Key::Char(input.base.unwrap_or(*c)), ""),
        RuneKey::Enter => (named(Key::Enter), ""),
        RuneKey::Tab => (Key::Tab, ""),
        RuneKey::Backspace => (Key::Backspace, ""),
        RuneKey::Escape => (Key::Escape, ""),
        RuneKey::Up => (named(Key::Up), ""),
        RuneKey::Down => (named(Key::Down), ""),
        RuneKey::Left => (named(Key::Left), ""),
        RuneKey::Right => (named(Key::Right), ""),
        RuneKey::Home => (named(Key::Home), ""),
        RuneKey::End => (named(Key::End), ""),
        RuneKey::PageUp => (named(Key::PageUp), ""),
        RuneKey::PageDown => (named(Key::PageDown), ""),
        RuneKey::Insert => (named(Key::Insert), ""),
        RuneKey::Delete => (named(Key::Delete), ""),
        RuneKey::Function(n) => (Key::F(*n), ""),
        RuneKey::CapsLock => (Key::CapsLock, ""),
        RuneKey::NumLock => (Key::NumLock, ""),
        RuneKey::ScrollLock => (Key::ScrollLock, ""),
        RuneKey::PrintScreen => (Key::PrintScreen, ""),
        RuneKey::Pause => (Key::Pause, ""),
        RuneKey::ContextMenu => (Key::Menu, ""),
        RuneKey::Modifier { modifier, pressed } => {
            if !pressed {
                action = KeyAction::Release;
            }
            (Key::Modifier(modifier_key(*modifier)?), "")
        }
        _ => return None,
    };
    let shifted_key = (m.shift).then(|| single(text)).flatten();
    let base_layout_key = input.physical.and_then(us_key);
    Some(KeyEvent {
        key,
        mods,
        action,
        text,
        shifted_key,
        base_layout_key,
    })
}

/// macOS's text editing chords, sent as the Emacs chords a shell's line editor binds, as
/// Terminal.app, iTerm2 and Ghostty send them: Option+←/→ move by word (Meta+B/F), Cmd+←/→ to
/// the start or end of the line (Ctrl+A/E) and Cmd+Delete deletes to its start (Ctrl+U).
/// Option+Delete needs nothing: Meta+Backspace already deletes the word before the cursor.
fn mac_editing(ev: &RuneKeyEvent) -> Option<(char, Mods)> {
    let m = &ev.mods;
    if m.shift || m.ctrl || m.alt == m.logo {
        return None;
    }
    Some(match (&ev.key, m.alt) {
        (RuneKey::Left, true) => ('b', Mods::ALT),
        (RuneKey::Right, true) => ('f', Mods::ALT),
        (RuneKey::Left, false) => ('a', Mods::CTRL),
        (RuneKey::Right, false) => ('e', Mods::CTRL),
        (RuneKey::Backspace, false) => ('u', Mods::CTRL),
        _ => return None,
    })
}

fn modifier_key(modifier: Modifier) -> Option<ModifierKey> {
    Some(match modifier {
        Modifier::ShiftLeft => ModifierKey::LeftShift,
        Modifier::ShiftRight => ModifierKey::RightShift,
        Modifier::ControlLeft => ModifierKey::LeftControl,
        Modifier::ControlRight => ModifierKey::RightControl,
        Modifier::AltLeft => ModifierKey::LeftAlt,
        Modifier::AltRight => ModifierKey::RightAlt,
        Modifier::SuperLeft => ModifierKey::LeftSuper,
        Modifier::SuperRight => ModifierKey::RightSuper,
        _ => return None,
    })
}

fn single(text: &str) -> Option<char> {
    let mut chars = text.chars();
    chars.next().filter(|_| chars.next().is_none())
}

/// The keypad key behind a key event, by where the key sits.
fn keypad(code: PhysicalKeyCode, key: &RuneKey) -> Option<Key> {
    use PhysicalKeyCode as P;
    // With Num Lock off the digit keys move the cursor: the logical key says which.
    let moved = || match key {
        RuneKey::Up => Some(Keypad::Up),
        RuneKey::Down => Some(Keypad::Down),
        RuneKey::Left => Some(Keypad::Left),
        RuneKey::Right => Some(Keypad::Right),
        RuneKey::Home => Some(Keypad::Home),
        RuneKey::End => Some(Keypad::End),
        RuneKey::PageUp => Some(Keypad::PageUp),
        RuneKey::PageDown => Some(Keypad::PageDown),
        RuneKey::Insert => Some(Keypad::Insert),
        RuneKey::Delete => Some(Keypad::Delete),
        _ => None,
    };
    let digit = |d: Keypad| {
        if matches!(key, RuneKey::Text(_)) {
            Some(d)
        } else {
            moved().or(Some(Keypad::Begin))
        }
    };
    let pad = match code {
        P::Numpad0 => digit(Keypad::D0)?,
        P::Numpad1 => digit(Keypad::D1)?,
        P::Numpad2 => digit(Keypad::D2)?,
        P::Numpad3 => digit(Keypad::D3)?,
        P::Numpad4 => digit(Keypad::D4)?,
        P::Numpad5 => digit(Keypad::D5)?,
        P::Numpad6 => digit(Keypad::D6)?,
        P::Numpad7 => digit(Keypad::D7)?,
        P::Numpad8 => digit(Keypad::D8)?,
        P::Numpad9 => digit(Keypad::D9)?,
        P::NumpadDecimal => digit(Keypad::Decimal)?,
        P::NumpadDivide => Keypad::Divide,
        P::NumpadMultiply => Keypad::Multiply,
        P::NumpadSubtract => Keypad::Subtract,
        P::NumpadAdd => Keypad::Add,
        P::NumpadEnter => Keypad::Enter,
        P::NumpadEqual => Keypad::Equal,
        P::NumpadComma => Keypad::Separator,
        _ => return None,
    };
    Some(Key::Keypad(pad))
}

/// The character of the key at the same place on a US layout (kitty's base layout key).
fn us_key(code: PhysicalKeyCode) -> Option<char> {
    use PhysicalKeyCode as P;
    const LETTERS: [PhysicalKeyCode; 26] = [
        P::KeyA,
        P::KeyB,
        P::KeyC,
        P::KeyD,
        P::KeyE,
        P::KeyF,
        P::KeyG,
        P::KeyH,
        P::KeyI,
        P::KeyJ,
        P::KeyK,
        P::KeyL,
        P::KeyM,
        P::KeyN,
        P::KeyO,
        P::KeyP,
        P::KeyQ,
        P::KeyR,
        P::KeyS,
        P::KeyT,
        P::KeyU,
        P::KeyV,
        P::KeyW,
        P::KeyX,
        P::KeyY,
        P::KeyZ,
    ];
    const DIGITS: [PhysicalKeyCode; 10] = [
        P::Digit0,
        P::Digit1,
        P::Digit2,
        P::Digit3,
        P::Digit4,
        P::Digit5,
        P::Digit6,
        P::Digit7,
        P::Digit8,
        P::Digit9,
    ];
    if let Some(i) = LETTERS.iter().position(|&k| k == code) {
        return Some((b'a' + i as u8) as char);
    }
    if let Some(i) = DIGITS.iter().position(|&k| k == code) {
        return Some((b'0' + i as u8) as char);
    }
    Some(match code {
        P::Backquote => '`',
        P::Minus => '-',
        P::Equal => '=',
        P::BracketLeft => '[',
        P::BracketRight => ']',
        P::Backslash => '\\',
        P::Semicolon => ';',
        P::Quote => '\'',
        P::Comma => ',',
        P::Period => '.',
        P::Slash => '/',
        P::Space => ' ',
        _ => return None,
    })
}
