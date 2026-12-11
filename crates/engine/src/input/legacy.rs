//! xterm-compatible legacy key encoding, as specified by the kitty keyboard protocol's
//! "legacy key event encoding" section and xterm's terminfo (`TERM=xterm-256color`).

use super::key::{Key, KeyAction, KeyEvent, Keypad, char_text, push_num};
use super::{InputModes, Mods};

const ESC: u8 = 0x1b;

pub(super) fn encode(ev: &KeyEvent<'_>, modes: &InputModes, out: &mut Vec<u8>) {
    if ev.action == KeyAction::Release {
        return;
    }
    let mods = ev.mods.without_locks();
    let alt = mods.contains(Mods::ALT);
    let ctrl = mods.contains(Mods::CTRL);
    match ev.key {
        Key::Char(c) => encode_char(ev, c, mods, out),
        Key::Enter => alt_prefixed(alt, enter(modes), out),
        Key::Escape => alt_prefixed(alt, b"\x1b", out),
        Key::Backspace => alt_prefixed(alt, if ctrl { b"\x08" } else { b"\x7f" }, out),
        Key::Tab => alt_prefixed(
            alt,
            if mods.contains(Mods::SHIFT) {
                b"\x1b[Z"
            } else {
                b"\t"
            },
            out,
        ),
        Key::Keypad(k) => encode_keypad(ev, k, mods, modes, out),
        Key::F(n @ 13..=24) => functional(Key::F(n - 12), mods | Mods::SHIFT, modes, out),
        key => functional(key, mods, modes, out),
    }
}

/// Keys with a `CSI 1 ; m X` / `SS3 X` or `CSI n ; m ~` form. Keys without a legacy
/// encoding (F25+, lock keys, modifiers) send nothing.
fn functional(key: Key, mods: Mods, modes: &InputModes, out: &mut Vec<u8>) {
    let (letter, ss3) = match key {
        Key::Up => (b'A', modes.app_cursor),
        Key::Down => (b'B', modes.app_cursor),
        Key::Right => (b'C', modes.app_cursor),
        Key::Left => (b'D', modes.app_cursor),
        Key::Home => (b'H', modes.app_cursor),
        Key::End => (b'F', modes.app_cursor),
        Key::F(1) => (b'P', true),
        Key::F(2) => (b'Q', true),
        Key::F(3) => (b'R', true),
        Key::F(4) => (b'S', true),
        key => {
            if let Some(n) = tilde_number(key) {
                out.extend_from_slice(b"\x1b[");
                push_num(out, n);
                push_mods(out, mods);
                out.push(b'~');
            }
            return;
        }
    };
    if !mods.is_empty() {
        out.extend_from_slice(b"\x1b[1");
        push_mods(out, mods);
    } else if ss3 {
        out.extend_from_slice(b"\x1bO");
    } else {
        out.extend_from_slice(b"\x1b[");
    }
    out.push(letter);
}

fn enter(modes: &InputModes) -> &'static [u8] {
    if modes.newline { b"\r\n" } else { b"\r" }
}

fn tilde_number(key: Key) -> Option<u32> {
    Some(match key {
        Key::Insert => 2,
        Key::Delete => 3,
        Key::PageUp => 5,
        Key::PageDown => 6,
        Key::F(5) => 15,
        Key::F(6) => 17,
        Key::F(7) => 18,
        Key::F(8) => 19,
        Key::F(9) => 20,
        Key::F(10) => 21,
        Key::F(11) => 23,
        Key::F(12) => 24,
        Key::Menu => 29,
        _ => return None,
    })
}

fn push_mods(out: &mut Vec<u8>, mods: Mods) {
    if !mods.is_empty() {
        out.push(b';');
        push_num(out, mods.param());
    }
}

fn alt_prefixed(alt: bool, bytes: &[u8], out: &mut Vec<u8>) {
    if alt {
        out.push(ESC);
    }
    out.extend_from_slice(bytes);
}

/// A character key. With Ctrl, a key of a non-Latin layout is the key at its place on a US
/// layout (`base_layout_key`), so Ctrl+С on a Russian layout is Ctrl+C, as xterm-like terminals
/// send it.
fn encode_char(ev: &KeyEvent<'_>, c: char, mods: Mods, out: &mut Vec<u8>) {
    let alt = mods.contains(Mods::ALT);
    let ctrl = mods.contains(Mods::CTRL);
    let shift = mods.contains(Mods::SHIFT);
    let c = match ev.base_layout_key {
        Some(base) if ctrl && !c.is_ascii() && is_legacy_text_key(base) => base,
        _ => c,
    };
    if c == ' ' && !mods.contains(Mods::SUPER) {
        return alt_prefixed(alt, if ctrl { b"\0" } else { b" " }, out);
    }
    let legacy_ctrl = ctrl && !shift && is_legacy_text_key(c);
    if mods.contains(Mods::SUPER) || (ctrl && !legacy_ctrl) {
        return csi_u(c, mods, out);
    }
    if alt {
        out.push(ESC);
    }
    if ctrl {
        out.push(ctrl_byte(c));
    } else {
        let mut buf = [0; 4];
        out.extend_from_slice(char_text(ev, c, &mut buf));
    }
}

/// `CSI code ; mods u` for combinations that have no legacy form (ctrl+shift+a, super+x).
fn csi_u(c: char, mods: Mods, out: &mut Vec<u8>) {
    out.extend_from_slice(b"\x1b[");
    push_num(out, c as u32);
    push_mods(out, mods);
    out.push(b'u');
}

/// The keys the legacy ctrl/alt algorithm applies to: a-z 0-9 ` - = [ ] \ ; ' , . /
fn is_legacy_text_key(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit() || "`-=[]\\;',./".contains(c)
}

/// Kitty's "legacy ctrl mapping of ASCII keys"; keys not in the table are left untouched.
fn ctrl_byte(c: char) -> u8 {
    match c {
        'a'..='z' => c as u8 - b'a' + 1,
        ' ' | '2' | '@' => 0,
        '3' | '[' => 27,
        '4' | '\\' => 28,
        '5' | ']' => 29,
        '6' | '^' | '~' => 30,
        '7' | '/' | '_' => 31,
        '8' | '?' => 127,
        _ => c as u8,
    }
}

fn encode_keypad(ev: &KeyEvent<'_>, k: Keypad, mods: Mods, modes: &InputModes, out: &mut Vec<u8>) {
    let nav = match k {
        Keypad::Left => Some(Key::Left),
        Keypad::Right => Some(Key::Right),
        Keypad::Up => Some(Key::Up),
        Keypad::Down => Some(Key::Down),
        Keypad::PageUp => Some(Key::PageUp),
        Keypad::PageDown => Some(Key::PageDown),
        Keypad::Home => Some(Key::Home),
        Keypad::End => Some(Key::End),
        Keypad::Insert => Some(Key::Insert),
        Keypad::Delete => Some(Key::Delete),
        _ => None,
    };
    if let Some(key) = nav {
        return functional(key, mods, modes, out);
    }
    let (app, plain) = match k {
        Keypad::Decimal => (b'n', b'.'),
        Keypad::Divide => (b'o', b'/'),
        Keypad::Multiply => (b'j', b'*'),
        Keypad::Subtract => (b'm', b'-'),
        Keypad::Add => (b'k', b'+'),
        Keypad::Enter => (b'M', b'\r'),
        Keypad::Equal => (b'X', b'='),
        Keypad::Separator => (b'l', b','),
        Keypad::Begin => (b'E', b'5'),
        digit => (b'p' + digit as u8, b'0' + digit as u8),
    };
    if modes.app_keypad {
        out.extend_from_slice(b"\x1bO");
        out.push(app);
    } else if k == Keypad::Begin {
        out.extend_from_slice(b"\x1b[E");
    } else if k == Keypad::Enter {
        out.extend_from_slice(enter(modes));
    } else if !ev.text.is_empty() {
        out.extend_from_slice(ev.text.as_bytes());
    } else {
        out.push(plain);
    }
}
