//! The kitty keyboard protocol (<https://sw.kovidgoyal.net/kitty/keyboard-protocol/>):
//! `CSI code[:shifted[:base]] ; mods[:event] ; text u` and the `CSI 1 ; mods X` forms.

use super::key::{Key, KeyAction, KeyEvent, ModifierKey, char_text, push_num};
use super::{KittyFlags, Mods};

pub(super) fn encode(ev: &KeyEvent<'_>, flags: u8, out: &mut Vec<u8>) {
    let report_all = flags & KittyFlags::REPORT_ALL_KEYS != 0;
    let release = ev.action == KeyAction::Release;
    if release
        && (flags & KittyFlags::REPORT_EVENT_TYPES == 0
            || (!report_all && matches!(ev.key, Key::Enter | Key::Tab | Key::Backspace)))
    {
        return;
    }

    let plain_mods = ev.mods.without_locks();
    // Lock modifiers are only reported together with "report all keys", so that keys stay
    // usable in programs that only asked for disambiguation.
    let mods = if report_all { ev.mods } else { plain_mods };
    let text_mods = plain_mods.without(Mods::SHIFT);

    if !report_all {
        if plain_mods.is_empty() && !release {
            let legacy: &[u8] = match ev.key {
                Key::Enter => b"\r",
                Key::Tab => b"\t",
                Key::Backspace => b"\x7f",
                _ => b"",
            };
            if !legacy.is_empty() {
                return out.extend_from_slice(legacy);
            }
        }
        if text_mods.is_empty() && !release && sends_text(ev) {
            let mut buf = [0; 4];
            let Key::Char(c) = ev.key else {
                return out.extend_from_slice(ev.text.as_bytes());
            };
            return out.extend_from_slice(char_text(ev, c, &mut buf));
        }
    }

    let Some((code, last)) = key_code(ev.key) else {
        if !release {
            out.extend_from_slice(ev.text.as_bytes());
        }
        return;
    };
    if matches!(ev.key, Key::Modifier(_) | Key::CapsLock | Key::NumLock) && !report_all {
        return;
    }

    let event = match ev.action {
        _ if flags & KittyFlags::REPORT_EVENT_TYPES == 0 => None,
        KeyAction::Press => None,
        KeyAction::Repeat => Some(2),
        KeyAction::Release => Some(3),
    };

    out.extend_from_slice(b"\x1b[");
    if last != b'u' && last != b'~' {
        if event.is_some() || !mods.is_empty() {
            out.push(b'1');
            push_mods(out, mods, event);
        }
        out.push(last);
        return;
    }

    push_num(out, code);
    if flags & KittyFlags::REPORT_ALTERNATE_KEYS != 0 && !is_control(code) {
        push_alternates(ev, code, out);
    }
    let wrote_mods = event.is_some() || !mods.is_empty();
    if wrote_mods {
        push_mods(out, mods, event);
    }
    if flags & KittyFlags::REPORT_ASSOCIATED_TEXT != 0 && !release && text_mods.is_empty() {
        push_text(ev, wrote_mods, out);
    }
    out.push(last);
}

/// Keys whose plain press produces printable text are sent as that text.
fn sends_text(ev: &KeyEvent<'_>) -> bool {
    match ev.key {
        Key::Char(_) => ev.text.chars().all(|c| !is_control(c as u32)),
        Key::Keypad(_) => !ev.text.is_empty() && ev.text.chars().all(|c| !is_control(c as u32)),
        _ => false,
    }
}

fn is_control(code: u32) -> bool {
    code < 0x20 || code == 0x7f
}

fn push_mods(out: &mut Vec<u8>, mods: Mods, event: Option<u32>) {
    out.push(b';');
    push_num(out, mods.param());
    if let Some(event) = event {
        out.push(b':');
        push_num(out, event);
    }
}

fn push_alternates(ev: &KeyEvent<'_>, code: u32, out: &mut Vec<u8>) {
    let shifted = if ev.mods.contains(Mods::SHIFT) {
        ev.shifted_key
            .or_else(|| single_char(ev.text))
            .filter(|&c| c as u32 != code)
    } else {
        None
    };
    let base = ev.base_layout_key.filter(|&c| c as u32 != code);
    if let Some(c) = shifted {
        out.push(b':');
        push_num(out, c as u32);
    }
    if let Some(c) = base {
        out.extend_from_slice(if shifted.is_some() { b":" } else { b"::" });
        push_num(out, c as u32);
    }
}

fn single_char(text: &str) -> Option<char> {
    let mut chars = text.chars();
    chars.next().filter(|_| chars.next().is_none())
}

fn push_text(ev: &KeyEvent<'_>, wrote_mods: bool, out: &mut Vec<u8>) {
    let mut first = true;
    for c in ev.text.chars().filter(|&c| !is_control(c as u32)) {
        if first {
            out.extend_from_slice(if wrote_mods { b";" } else { b";;" });
            first = false;
        } else {
            out.push(b':');
        }
        push_num(out, c as u32);
    }
}

/// The key's number and final byte from kitty's functional key table.
fn key_code(key: Key) -> Option<(u32, u8)> {
    Some(match key {
        Key::Char(c) => (c.to_lowercase().next().unwrap_or(c) as u32, b'u'),
        Key::Escape => (27, b'u'),
        Key::Enter => (13, b'u'),
        Key::Tab => (9, b'u'),
        Key::Backspace => (127, b'u'),
        Key::Insert => (2, b'~'),
        Key::Delete => (3, b'~'),
        Key::PageUp => (5, b'~'),
        Key::PageDown => (6, b'~'),
        Key::Up => (1, b'A'),
        Key::Down => (1, b'B'),
        Key::Right => (1, b'C'),
        Key::Left => (1, b'D'),
        Key::Home => (1, b'H'),
        Key::End => (1, b'F'),
        Key::F(1) => (1, b'P'),
        Key::F(2) => (1, b'Q'),
        Key::F(3) => (13, b'~'),
        Key::F(4) => (1, b'S'),
        Key::F(5) => (15, b'~'),
        Key::F(6) => (17, b'~'),
        Key::F(7) => (18, b'~'),
        Key::F(8) => (19, b'~'),
        Key::F(9) => (20, b'~'),
        Key::F(10) => (21, b'~'),
        Key::F(11) => (23, b'~'),
        Key::F(12) => (24, b'~'),
        Key::F(n @ 13..=35) => (57376 + u32::from(n - 13), b'u'),
        Key::F(_) => return None,
        Key::Keypad(k) => (57399 + k as u32, b'u'),
        Key::CapsLock => (57358, b'u'),
        Key::ScrollLock => (57359, b'u'),
        Key::NumLock => (57360, b'u'),
        Key::PrintScreen => (57361, b'u'),
        Key::Pause => (57362, b'u'),
        Key::Menu => (57363, b'u'),
        Key::Modifier(m) => (
            match m {
                ModifierKey::LeftShift => 57441,
                ModifierKey::LeftControl => 57442,
                ModifierKey::LeftAlt => 57443,
                ModifierKey::LeftSuper => 57444,
                ModifierKey::RightShift => 57447,
                ModifierKey::RightControl => 57448,
                ModifierKey::RightAlt => 57449,
                ModifierKey::RightSuper => 57450,
            },
            b'u',
        ),
    })
}
