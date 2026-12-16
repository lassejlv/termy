//! Resolving weak types (W1 to W7), bracket pairs (N0), neutrals (N1, N2) and implicit levels
//! (I1, I2) over one isolating run sequence.

use super::{Bidi, BidiClass, bracket};
use BidiClass::*;

/// BD16's bracket stack depth.
const MAX_BRACKETS: usize = 63;

/// The strong direction a type counts as for N0 and N1: L, or R for R, EN and AN.
fn strong(t: BidiClass) -> Option<BidiClass> {
    match t {
        L => Some(L),
        R | AL | EN | AN => Some(R),
        _ => None,
    }
}

fn is_ni(t: BidiClass) -> bool {
    matches!(t, B | S | WS | ON | LRI | RLI | FSI | PDI)
}

fn direction(level: u8) -> BidiClass {
    if level & 1 == 1 { R } else { L }
}

impl Bidi {
    /// The level of the first character before `i` (or after, `forward`) that X9 kept, within
    /// `start..end`.
    fn neighbour_level(&self, i: usize, forward: bool, start: usize, end: usize) -> Option<u8> {
        if forward {
            (i + 1..end).find(|&j| !self.classes[j].is_removed())
        } else {
            (start..i).rev().find(|&j| !self.classes[j].is_removed())
        }
        .map(|j| self.levels[j])
    }

    /// W1 to N2 over `sequence`, in the paragraph `start..end` at level `paragraph`.
    pub(super) fn implicit(&mut self, start: usize, end: usize, paragraph: u8) {
        let seq = std::mem::take(&mut self.sequence);
        let first = seq[0] as usize;
        let last = seq[seq.len() - 1] as usize;
        let level = self.levels[first];
        let before = self
            .neighbour_level(first, false, start, end)
            .unwrap_or(paragraph);
        let after = if self.classes[last].is_isolate_initiator() {
            paragraph
        } else {
            self.neighbour_level(last, true, start, end)
                .unwrap_or(paragraph)
        };
        let sos = direction(level.max(before));
        let eos = direction(level.max(after));
        let t = |s: &Self, k: usize| s.types[seq[k] as usize];

        // W1: NSM takes the type before it (ON after an isolate initiator or PDI).
        for (k, &i) in seq.iter().enumerate() {
            if self.types[i as usize] == NSM {
                self.types[i as usize] = match k {
                    0 => sos,
                    _ => match t(self, k - 1) {
                        LRI | RLI | FSI | PDI => ON,
                        prev => prev,
                    },
                };
            }
        }
        // W2, W3: EN after AL is AN; AL is R.
        let mut last_strong = sos;
        for &i in &seq {
            let i = i as usize;
            match self.types[i] {
                L | R => last_strong = self.types[i],
                AL => {
                    last_strong = AL;
                    self.types[i] = R;
                }
                EN if last_strong == AL => self.types[i] = AN,
                _ => {}
            }
        }
        // W4: a single separator between two numbers of its kind.
        for k in 1..seq.len().saturating_sub(1) {
            let (prev, next) = (t(self, k - 1), t(self, k + 1));
            let resolved = match t(self, k) {
                ES if prev == EN && next == EN => EN,
                CS if prev == next && matches!(prev, EN | AN) => prev,
                _ => continue,
            };
            self.types[seq[k] as usize] = resolved;
        }
        // W5: terminators next to a European number.
        let mut k = 0;
        while k < seq.len() {
            if t(self, k) != ET {
                k += 1;
                continue;
            }
            let run_end = (k..seq.len())
                .find(|&j| t(self, j) != ET)
                .unwrap_or(seq.len());
            let touches =
                (k > 0 && t(self, k - 1) == EN) || (run_end < seq.len() && t(self, run_end) == EN);
            if touches {
                for &j in &seq[k..run_end] {
                    self.types[j as usize] = EN;
                }
            }
            k = run_end;
        }
        // W6, W7: other separators are neutral; EN after L is L.
        let mut last_strong = sos;
        for &i in &seq {
            let i = i as usize;
            match self.types[i] {
                ES | ET | CS => self.types[i] = ON,
                L | R => last_strong = self.types[i],
                EN if last_strong == L => self.types[i] = L,
                _ => {}
            }
        }

        self.brackets(&seq, sos, direction(level));

        // N1, N2: neutrals between two of one direction take it, others the embedding's.
        let mut k = 0;
        while k < seq.len() {
            if !is_ni(t(self, k)) {
                k += 1;
                continue;
            }
            let run_end = (k..seq.len())
                .find(|&j| !is_ni(t(self, j)))
                .unwrap_or(seq.len());
            let lead = if k == 0 {
                sos
            } else {
                strong(t(self, k - 1)).unwrap_or(sos)
            };
            let trail = if run_end == seq.len() {
                eos
            } else {
                strong(t(self, run_end)).unwrap_or(eos)
            };
            let resolved = if lead == trail {
                lead
            } else {
                direction(level)
            };
            for &j in &seq[k..run_end] {
                self.types[j as usize] = resolved;
            }
            k = run_end;
        }

        self.sequence = seq;
    }

    /// I1, I2 over `start..end`, once every sequence's types are resolved: the levels the
    /// sequences' sos and eos come from stay explicit until then.
    pub(super) fn resolve_levels(&mut self, start: usize, end: usize) {
        for i in start..end {
            if self.classes[i].is_removed() {
                continue;
            }
            self.levels[i] += match (self.levels[i] & 1, self.types[i]) {
                (0, R) => 1,
                (0, AN | EN) => 2,
                (1, L | EN | AN) => 1,
                _ => 0,
            };
        }
    }

    /// BD16 and N0: bracket pairs take the direction of what they enclose or surround.
    fn brackets(&mut self, seq: &[u32], sos: BidiClass, embedding: BidiClass) {
        if self.chars.is_empty() {
            return;
        }
        self.stack.clear();
        self.pairs.clear();
        for (k, &i) in seq.iter().enumerate() {
            let i = i as usize;
            if self.types[i] != ON {
                continue;
            }
            let Some((key, open)) = bracket(self.chars[i]) else {
                continue;
            };
            if open {
                if self.stack.len() == MAX_BRACKETS {
                    break;
                }
                self.stack.push((key, k));
            } else if let Some(at) = self.stack.iter().rposition(|&(want, _)| want == key) {
                self.pairs.push((self.stack[at].1, k));
                self.stack.truncate(at);
            }
        }
        self.pairs.sort_unstable();
        let opposite = if embedding == L { R } else { L };
        for p in 0..self.pairs.len() {
            let (open, close) = self.pairs[p];
            let mut found = None;
            for &i in &seq[open + 1..close] {
                match strong(self.types[i as usize]) {
                    Some(d) if d == embedding => {
                        found = Some(embedding);
                        break;
                    }
                    Some(_) => found = Some(opposite),
                    None => {}
                }
            }
            let resolved = match found {
                None => continue,
                Some(d) if d == embedding => embedding,
                Some(_) => {
                    let context = (0..open)
                        .rev()
                        .find_map(|k| strong(self.types[seq[k] as usize]))
                        .unwrap_or(sos);
                    if context == opposite {
                        opposite
                    } else {
                        embedding
                    }
                }
            };
            for k in [open, close] {
                self.types[seq[k] as usize] = resolved;
                for &j in &seq[k + 1..] {
                    if self.classes[j as usize] != NSM {
                        break;
                    }
                    self.types[j as usize] = resolved;
                }
            }
        }
    }
}
