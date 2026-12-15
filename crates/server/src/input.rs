//! Agent keystrokes use the same application cursor, legacy and kitty modes as typing.

use termy_engine::{Key, KeyAction, KeyEvent, Mods, Terminal};

#[derive(Debug)]
pub struct Stroke {
    key: Key,
    mods: Mods,
}

impl Stroke {
    pub const ENTER: Self = Self {
        key: Key::Enter,
        mods: Mods::NONE,
    };

    pub fn parse(word: &str) -> Result<Self, String> {
        let mut rest = word;
        let mut mods = Mods::NONE;
        while let Some((modifier, tail)) = rest.split_once('+') {
            if modifier.is_empty() {
                break;
            }
            mods |= match modifier.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => Mods::CTRL,
                "alt" | "meta" => Mods::ALT,
                "shift" => Mods::SHIFT,
                _ => return Err(format!("unknown key modifier {modifier:?}")),
            };
            rest = tail;
        }
        let unknown = || format!("unknown key {word:?}");
        let key = if rest.chars().count() == 1 {
            let ch = rest.chars().next().ok_or_else(unknown)?;
            if ch.is_ascii_uppercase() && mods.is_empty() {
                mods |= Mods::SHIFT;
            }
            Key::Char(ch.to_ascii_lowercase())
        } else {
            match rest.to_ascii_lowercase().as_str() {
                "enter" | "return" => Key::Enter,
                "space" => Key::Char(' '),
                "tab" => Key::Tab,
                "esc" | "escape" => Key::Escape,
                "backspace" => Key::Backspace,
                "up" => Key::Up,
                "down" => Key::Down,
                "left" => Key::Left,
                "right" => Key::Right,
                "home" => Key::Home,
                "end" => Key::End,
                "pageup" => Key::PageUp,
                "pagedown" => Key::PageDown,
                "insert" => Key::Insert,
                "delete" | "del" => Key::Delete,
                s => Key::F(
                    s.strip_prefix('f')
                        .and_then(|n| n.parse().ok())
                        .filter(|n| (1..=35).contains(n))
                        .ok_or_else(unknown)?,
                ),
            }
        };
        Ok(Self { key, mods })
    }

    pub fn encode(&self, terminal: &Terminal, bytes: &mut Vec<u8>) {
        let mut buf = [0; 4];
        let mut event = KeyEvent::new(self.key, self.mods);
        if let Key::Char(ch) = self.key
            && (!self.mods.contains(Mods::SHIFT) || ch.is_alphabetic())
        {
            let typed = if self.mods.contains(Mods::SHIFT) {
                ch.to_ascii_uppercase()
            } else {
                ch
            };
            event.text = typed.encode_utf8(&mut buf);
            event.shifted_key = (typed != ch).then_some(typed);
        }
        terminal.encode_key(&event, bytes);
        terminal.encode_key(&event.with_action(KeyAction::Release), bytes);
    }
}
