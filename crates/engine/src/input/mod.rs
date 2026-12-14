//! Encoding of keyboard, mouse, paste and focus events into bytes for the pty.

mod key;
mod kitty;
mod legacy;
mod mouse;

use std::ops::{BitOr, BitOrAssign};

pub use key::{Key, KeyAction, KeyEvent, Keypad, ModifierKey, encode_key};
pub use mouse::{MouseAction, MouseButton, MouseEvent, MouseTracker, encode_mouse, encode_scroll};

/// Terminal modes that change how input is encoded. Produced by `Terminal::input_modes`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputModes {
    /// DECCKM (`CSI ? 1 h`): cursor keys send SS3 instead of CSI.
    pub app_cursor: bool,
    /// DECKPAM (`ESC =`): keypad keys send SS3 application sequences.
    pub app_keypad: bool,
    /// Mode 2004: wrap pasted text in `CSI 200 ~` / `CSI 201 ~`.
    pub bracketed_paste: bool,
    /// Mode 1004: report focus changes as `CSI I` / `CSI O`.
    pub focus_events: bool,
    pub mouse: MouseMode,
    pub mouse_encoding: MouseEncoding,
    /// Active kitty keyboard protocol enhancement flags (`CSI > flags u`).
    pub kitty_flags: u8,
    pub alt_screen: bool,
    /// LNM (`CSI 20 h`): Enter sends CR LF instead of CR (legacy encoding only).
    pub newline: bool,
    /// Mode 1007, on by default: on the alternate screen the wheel sends cursor keys when
    /// the application reads no mouse reports ([`encode_scroll`]).
    pub alternate_scroll: bool,
    /// XTSHIFTESCAPE (`CSI > 1 s`): the application wants Shift+mouse reported rather than
    /// used by the terminal (for selection). The embedder may still keep Shift.
    pub mouse_shift: bool,
    /// The cell size in pixels the embedder set (`Terminal::set_cell_pixel_size`), for
    /// SGR-pixel reports without a pixel position; 0 until set.
    pub cell_size: (u16, u16),
    /// metaSendsEscape / altSendsEscape (1036 / 1039; 1039 is on by default): Alt prefixes
    /// ESC. Off, Alt adds nothing to legacy key encodings.
    pub alt_escape: bool,
    /// Mode 7727 (mintty): a lone Escape sends `ESC O [`, which can't begin another key.
    pub app_escape: bool,
    /// xterm's modifyOtherKeys level (`CSI > 4 ; Pv m`): 0 off, 1 keys without a legacy
    /// form, 2 every modified key. Unused while kitty flags are active.
    pub modify_other_keys: u8,
    /// xterm's formatOtherKeys (`CSI > 4 ; 1 f`): modified keys as `CSI code ; mods u`
    /// instead of `CSI 27 ; mods ; code ~`.
    pub format_other_keys: bool,
    /// Mode 5522: a paste is announced with the clipboard's types (`Terminal::paste_event`,
    /// [`encode_paste_event`]) instead of sent as text.
    pub paste_events: bool,
    /// DECBKM (mode 67): Backspace sends BS (and Ctrl+Backspace DEL), legacy encoding only.
    pub backarrow_bs: bool,
}

impl Default for InputModes {
    fn default() -> Self {
        InputModes {
            app_cursor: false,
            app_keypad: false,
            bracketed_paste: false,
            focus_events: false,
            mouse: MouseMode::None,
            mouse_encoding: MouseEncoding::X10,
            kitty_flags: 0,
            alt_screen: false,
            newline: false,
            alternate_scroll: true,
            mouse_shift: false,
            cell_size: (0, 0),
            alt_escape: true,
            app_escape: false,
            modify_other_keys: 0,
            format_other_keys: false,
            paste_events: false,
            backarrow_bs: false,
        }
    }
}

/// Which mouse events the application asked for. Highlight tracking (1001) is not
/// supported: it needs the application to answer every press, and nothing uses it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MouseMode {
    #[default]
    None,
    /// Mode 9: button presses only.
    X10,
    /// Mode 1000: presses and releases.
    Normal,
    /// Mode 1002: presses, releases and motion while a button is held.
    ButtonEvent,
    /// Mode 1003: presses, releases and all motion.
    AnyEvent,
}

/// How mouse reports are encoded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MouseEncoding {
    /// `CSI M Cb Cx Cy` with single bytes (coordinates up to 223).
    #[default]
    X10,
    /// Mode 1005: like X10, each value one UTF-8 character (coordinates up to 2015).
    Utf8,
    /// Mode 1006: `CSI < b ; x ; y M/m`.
    Sgr,
    /// Mode 1015: `CSI b ; x ; y M`.
    Urxvt,
    /// Mode 1016: SGR with pixel positions (`MouseEvent::pixel`).
    SgrPixels,
}

/// Kitty keyboard protocol progressive enhancement flags, as stored in [`InputModes::kitty_flags`].
#[derive(Debug)]
pub struct KittyFlags;

impl KittyFlags {
    pub const DISAMBIGUATE: u8 = 0b1;
    pub const REPORT_EVENT_TYPES: u8 = 0b10;
    pub const REPORT_ALTERNATE_KEYS: u8 = 0b100;
    pub const REPORT_ALL_KEYS: u8 = 0b1000;
    pub const REPORT_ASSOCIATED_TEXT: u8 = 0b1_0000;
    pub const ALL: u8 = 0b1_1111;
}

/// Modifier state. Bit values match the kitty protocol, so `bits() + 1` is the modifier
/// parameter of both kitty and xterm sequences.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Mods(u8);

impl Mods {
    pub const NONE: Mods = Mods(0);
    pub const SHIFT: Mods = Mods(1);
    pub const ALT: Mods = Mods(2);
    pub const CTRL: Mods = Mods(4);
    pub const SUPER: Mods = Mods(8);
    pub const CAPS_LOCK: Mods = Mods(64);
    pub const NUM_LOCK: Mods = Mods(128);

    pub const fn from_bits(bits: u8) -> Mods {
        Mods(bits)
    }

    pub const fn bits(self) -> u8 {
        self.0
    }

    pub const fn contains(self, other: Mods) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub const fn without(self, other: Mods) -> Mods {
        Mods(self.0 & !other.0)
    }

    const fn without_locks(self) -> Mods {
        self.without(Mods(Mods::CAPS_LOCK.0 | Mods::NUM_LOCK.0))
    }

    /// The `1 + bits` value sent in escape sequences.
    const fn param(self) -> u32 {
        self.0 as u32 + 1
    }
}

impl BitOr for Mods {
    type Output = Mods;
    fn bitor(self, rhs: Mods) -> Mods {
        Mods(self.0 | rhs.0)
    }
}

impl BitOrAssign for Mods {
    fn bitor_assign(&mut self, rhs: Mods) {
        self.0 |= rhs.0;
    }
}

const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";

/// Appends pasted text. Newlines (`\n`, `\r\n`) become `\r` like typed Enter. With bracketed
/// paste the text is wrapped in `CSI 200 ~` / `CSI 201 ~`, and bracket markers inside it are
/// removed (including ones formed by removing others) so the paste cannot end early.
pub fn encode_paste(text: &str, modes: &InputModes, out: &mut Vec<u8>) {
    if modes.bracketed_paste {
        out.extend_from_slice(PASTE_START);
    }
    let start = out.len();
    let mut prev = 0;
    for &b in text.as_bytes() {
        let byte = match b {
            b'\n' if prev == b'\r' => {
                prev = b;
                continue;
            }
            b'\n' => b'\r',
            _ => b,
        };
        prev = b;
        out.push(byte);
        if byte == b'~' && modes.bracketed_paste {
            let tail = &out[start..];
            if tail.ends_with(PASTE_END) || tail.ends_with(PASTE_START) {
                out.truncate(out.len() - PASTE_END.len());
            }
        }
    }
    if modes.bracketed_paste {
        out.extend_from_slice(PASTE_END);
    }
}

/// Which clipboard a paste or an OSC 5522 request is about.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ClipboardLocation {
    #[default]
    Clipboard,
    /// The X11 / Wayland primary selection.
    Primary,
}

checkpoint_enum!(ClipboardLocation { 0 => Clipboard, 1 => Primary });

/// Appends a paste event (mode 5522): the OSC 5522 listing of `types` on `location`, with
/// `password` for reading them without a prompt, as kitty and the paste-events spec give it.
pub fn encode_paste_event(
    location: ClipboardLocation,
    types: &[&str],
    password: &str,
    out: &mut Vec<u8>,
) {
    let mut pw = b":pw=".to_vec();
    crate::base64::encode(password.as_bytes(), &mut pw);
    let loc: &[u8] = match location {
        ClipboardLocation::Clipboard => b"",
        ClipboardLocation::Primary => b":loc=primary",
    };
    for packet in [&b"OK"[..], b"DATA:mime=Lg==", b"DONE"] {
        out.extend_from_slice(b"\x1b]5522;type=read:status=");
        out.extend_from_slice(packet);
        if packet == b"OK" {
            out.extend_from_slice(loc);
        }
        out.extend_from_slice(&pw);
        if packet != b"OK" && packet != b"DONE" {
            out.push(b';');
            crate::base64::encode(types.join(" ").as_bytes(), out);
        }
        out.extend_from_slice(b"\x1b\\");
    }
}

/// Appends a focus report (`CSI I` / `CSI O`) if the application enabled mode 1004.
pub fn encode_focus(focused: bool, modes: &InputModes, out: &mut Vec<u8>) {
    if modes.focus_events {
        out.extend_from_slice(if focused { b"\x1b[I" } else { b"\x1b[O" });
    }
}

#[cfg(test)]
mod tests;
