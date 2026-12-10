//! Key events and the dispatch between legacy and kitty encoding.

use super::{InputModes, Mods, kitty, legacy};

/// A key, independent of platform key codes. `Char` holds the key's unshifted character on
/// the current layout (`'a'`, `'1'`, `';'`, `' '`); the produced text goes in [`KeyEvent::text`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Char(char),
    Enter,
    Tab,
    Backspace,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    /// F1 through F35.
    F(u8),
    Keypad(Keypad),
    CapsLock,
    ScrollLock,
    NumLock,
    PrintScreen,
    Pause,
    Menu,
    Modifier(ModifierKey),
}

/// Keypad keys, in kitty's code order (`KP_0` = 57399 .. `KP_BEGIN` = 57427).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Keypad {
    D0,
    D1,
    D2,
    D3,
    D4,
    D5,
    D6,
    D7,
    D8,
    D9,
    Decimal,
    Divide,
    Multiply,
    Subtract,
    Add,
    Enter,
    Equal,
    Separator,
    Left,
    Right,
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
    Insert,
    Delete,
    Begin,
}

/// Modifier keys themselves, reported only with kitty's "report all keys" flag.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ModifierKey {
    LeftShift,
    LeftControl,
    LeftAlt,
    LeftSuper,
    RightShift,
    RightControl,
    RightAlt,
    RightSuper,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum KeyAction {
    #[default]
    Press,
    Repeat,
    Release,
}

/// One key event as the platform delivered it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent<'a> {
    pub key: Key,
    /// Modifiers held during the event. For a modifier key itself, the state after the event.
    pub mods: Mods,
    pub action: KeyAction,
    /// Text the key produced with the current layout and modifiers (`"A"` for shift+a),
    /// empty if none. Used as-is when no encoding rule applies to the key.
    pub text: &'a str,
    /// The key's character with shift applied, for kitty alternate-key reporting.
    pub shifted_key: Option<char>,
    /// The key at the same physical position on a US PC-101 layout.
    pub base_layout_key: Option<char>,
}

impl<'a> KeyEvent<'a> {
    /// A press with no text and no alternate keys.
    pub const fn new(key: Key, mods: Mods) -> Self {
        KeyEvent {
            key,
            mods,
            action: KeyAction::Press,
            text: "",
            shifted_key: None,
            base_layout_key: None,
        }
    }

    pub const fn with_text(mut self, text: &'a str) -> Self {
        self.text = text;
        self
    }

    pub const fn with_action(mut self, action: KeyAction) -> Self {
        self.action = action;
        self
    }
}

/// Appends the bytes for `ev` to `out`: kitty keyboard protocol when the application enabled
/// any of its flags, otherwise xterm-compatible legacy encoding. Appends nothing for events the
/// active mode does not report (releases in legacy mode, lone modifier presses, ...).
pub fn encode_key(ev: &KeyEvent<'_>, modes: &InputModes, out: &mut Vec<u8>) {
    if modes.kitty_flags == 0 {
        legacy::encode(ev, modes, out);
    } else {
        kitty::encode(ev, modes.kitty_flags, out);
    }
}

/// The character `c` with shift applied on a US layout, for when the platform gave no text.
pub(super) fn us_shifted(c: char) -> char {
    const PAIRS: &[u8; 42] = b"1!2@3#4$5%6^7&8*9(0)-_=+[{]}\\|;:'\",<.>/?`~";
    if c.is_ascii_lowercase() {
        return c.to_ascii_uppercase();
    }
    PAIRS
        .as_chunks::<2>()
        .0
        .iter()
        .find(|[unshifted, _]| *unshifted as char == c)
        .map_or(c, |&[_, shifted]| shifted as char)
}

/// The text a character key sends when no modifier other than shift applies.
pub(super) fn char_text<'a>(ev: &KeyEvent<'a>, c: char, buf: &'a mut [u8; 4]) -> &'a [u8] {
    if !ev.text.is_empty() {
        return ev.text.as_bytes();
    }
    let c = if ev.mods.contains(Mods::SHIFT) {
        ev.shifted_key.unwrap_or_else(|| us_shifted(c))
    } else {
        c
    };
    c.encode_utf8(buf).as_bytes()
}

/// Appends the decimal digits of `n`.
pub(super) fn push_num(out: &mut Vec<u8>, mut n: u32) {
    let mut digits = [0u8; 10];
    let mut i = digits.len();
    loop {
        i -= 1;
        digits[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    out.extend_from_slice(&digits[i..]);
}
