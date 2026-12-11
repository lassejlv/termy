//! User-defined keys, DECUDK (VT220): `DCS Pc ; Pl | key/hex ; key/hex ... ST` gives the
//! strings Shift+F6 to Shift+F20 send. Pc 0 clears every key first, 1 only the keys it defines;
//! Pl 0 locks the keys against later definitions until the embedder unlocks them (VT220
//! Set-Up did), 1 leaves them unlocked. Programs may define keys only with
//! `SecurityPolicy::allow_udk`: a definition is typed into the shell when the user presses the
//! key, so a file shown with `cat` could plant a command there.

use super::Terminal;
use crate::input::{Key, KeyAction, KeyEvent, Mods, encode_key};
use crate::parser::Params;

/// Longest string one key may send, and all keys together.
const MAX_KEY: usize = 1024;
const MAX_TOTAL: usize = 4096;
/// DECUDK key selectors and the function key each names.
const SELECTORS: [(u16, u8); 15] = [
    (17, 6),
    (18, 7),
    (19, 8),
    (20, 9),
    (21, 10),
    (23, 11),
    (24, 12),
    (25, 13),
    (26, 14),
    (28, 15),
    (29, 16),
    (31, 17),
    (32, 18),
    (33, 19),
    (34, 20),
];

#[derive(Debug, Default)]
pub(super) struct Udk {
    /// The strings of F6 to F20.
    keys: [Option<Box<[u8]>>; 15],
    locked: bool,
    loading: Option<Loading>,
}

#[derive(Debug, Default)]
struct Loading {
    clear_all: bool,
    lock: bool,
    selector: u16,
    /// After the `/`: the string's bytes so far.
    string: Option<Vec<u8>>,
    nibble: Option<u8>,
    invalid: bool,
    defined: Vec<(usize, Vec<u8>)>,
}

impl Loading {
    fn byte(&mut self, b: u8) {
        match (b, self.string.as_mut()) {
            (b';', _) => self.end_key(),
            (b'0'..=b'9', None) => {
                self.selector = self
                    .selector
                    .saturating_mul(10)
                    .saturating_add((b - b'0') as u16)
            }
            (b'/', None) => self.string = Some(Vec::new()),
            (_, Some(string)) => match (b as char).to_digit(16) {
                Some(d) => match self.nibble.take() {
                    Some(high) if string.len() < MAX_KEY => string.push(high << 4 | d as u8),
                    Some(_) => self.invalid = true,
                    None => self.nibble = Some(d as u8),
                },
                None => self.invalid = true,
            },
            _ => self.invalid = true,
        }
    }

    fn end_key(&mut self) {
        let string = self.string.take();
        let slot = SELECTORS.iter().position(|&(s, _)| s == self.selector);
        if let (Some(slot), Some(string), false, None) = (slot, string, self.invalid, self.nibble) {
            self.defined.retain(|&(key, _)| key != slot);
            self.defined.push((slot, string));
        }
        (self.selector, self.invalid, self.nibble) = (0, false, None);
    }
}

impl Terminal {
    pub(super) fn udk_start(&mut self, params: &Params) {
        self.udk.loading = (self.security.allow_udk && !self.udk.locked).then(|| Loading {
            clear_all: params.get(0).unwrap_or(0) == 0,
            lock: params.get(1).unwrap_or(0) == 0,
            ..Loading::default()
        });
    }

    pub(super) fn cancel_udk_load(&mut self) {
        self.udk.loading = None;
    }

    pub(super) fn udk_put(&mut self, bytes: &[u8]) {
        if let Some(loading) = self.udk.loading.as_mut() {
            for &b in bytes {
                loading.byte(b);
            }
        }
    }

    pub(super) fn udk_finish(&mut self) {
        let Some(mut loading) = self.udk.loading.take() else {
            return;
        };
        if !self.security.allow_udk || self.udk.locked {
            return;
        }
        loading.end_key();
        if loading.clear_all {
            self.udk.keys = Default::default();
        }
        for (slot, string) in loading.defined {
            self.udk.keys[slot] = None;
            let total: usize = self.udk.keys.iter().flatten().map(|k| k.len()).sum();
            if !string.is_empty() && total + string.len() <= MAX_TOTAL {
                self.udk.keys[slot] = Some(string.into_boxed_slice());
            }
        }
        self.udk.locked = loading.lock;
    }

    /// DSR `CSI ? 25 n`: `CSI ? 20 n` while keys may be defined, `CSI ? 21 n` when locked.
    pub(super) fn report_udk_status(&mut self) {
        let status = if self.udk.locked { 21 } else { 20 };
        self.reply(format_args!("\x1b[?{status}n"));
    }

    /// What Shift+F6 to Shift+F20 send when a program defined it (and the policy allows).
    pub fn user_defined_key(&self, key: Key, mods: Mods) -> Option<&[u8]> {
        let Key::F(n) = key else {
            return None;
        };
        if !self.security.allow_udk || mods != Mods::SHIFT {
            return None;
        }
        let slot = SELECTORS.iter().position(|&(_, f)| f == n)?;
        self.udk.keys[slot].as_deref()
    }

    /// Encodes a key with this terminal's modes: a user-defined key's string when there is
    /// one (on press and repeat), else [`encode_key`].
    pub fn encode_key(&self, ev: &KeyEvent<'_>, out: &mut Vec<u8>) {
        if ev.action != KeyAction::Release
            && let Some(string) = self.user_defined_key(ev.key, ev.mods)
        {
            out.extend_from_slice(string);
            return;
        }
        encode_key(ev, &self.input_modes(), out);
    }

    /// Unlocks the user-defined keys (the user's call, as in VT220 Set-Up), or with `clear`
    /// also forgets them.
    pub fn unlock_user_defined_keys(&mut self, clear: bool) {
        self.udk.locked = false;
        if clear {
            self.udk.keys = Default::default();
        }
    }
}

crate::snapshot::record!(
    Loading {
        clear_all,
        lock,
        selector,
        string,
        nibble,
        invalid,
        defined
    },
    |v| v.nibble.is_none_or(|n| n < 16)
        && v.string.as_ref().is_none_or(|s| s.len() <= MAX_KEY)
        && v.defined.len() <= SELECTORS.len()
        && v.defined
            .iter()
            .all(|(i, s)| *i < SELECTORS.len() && s.len() <= MAX_KEY)
);
crate::snapshot::record!(
    Udk {
        keys,
        locked,
        loading
    },
    |v| v.keys.iter().flatten().all(|s| s.len() <= MAX_KEY)
        && v.keys.iter().flatten().map(|s| s.len()).sum::<usize>() <= MAX_TOTAL
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loading_never_keeps_more_than_one_definition_per_selector() {
        let mut loading = Loading::default();
        for _ in 0..1000 {
            for &b in b"17/41;18/42;17/43;" {
                loading.byte(b);
            }
        }
        assert_eq!(loading.defined, [(1, vec![b'B']), (0, vec![b'C'])]);
    }
}
