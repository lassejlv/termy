//! Paragraph level (P2, P3), explicit levels and directions (X1 to X9) and isolating run
//! sequences (X10, BD13).

use super::{Bidi, BidiClass, NONE};
use BidiClass::*;

/// The deepest embedding level (BD2).
const MAX_DEPTH: u8 = 125;

#[derive(Clone, Copy)]
struct Entry {
    level: u8,
    /// The directional override status: L, R or ON for none.
    over: BidiClass,
    isolate: bool,
}

impl Bidi {
    /// BD9: pairs each isolate initiator with its PDI, within `start..end`.
    pub(super) fn match_isolates(&mut self, start: usize, end: usize) {
        self.matching.clear();
        self.matching.resize(self.classes.len(), NONE);
        self.stack.clear();
        for i in start..end {
            match self.classes[i] {
                c if c.is_isolate_initiator() => self.stack.push((i as u32, 0)),
                PDI => {
                    if let Some((open, _)) = self.stack.pop() {
                        self.matching[open as usize] = i as u32;
                        self.matching[i] = open;
                    }
                }
                _ => {}
            }
        }
    }

    /// P2, P3: 0 or 1 from the first strong character in `start..end` outside isolates.
    pub(super) fn first_strong(&self, start: usize, end: usize) -> Option<u8> {
        let mut i = start;
        while i < end {
            match self.classes[i] {
                L => return Some(0),
                R | AL => return Some(1),
                c if c.is_isolate_initiator() => {
                    let pdi = self.matching[i];
                    if pdi == NONE {
                        return None;
                    }
                    i = pdi as usize;
                }
                _ => {}
            }
            i += 1;
        }
        None
    }

    /// X1 to X9: each character's explicit level, with overrides applied to its type.
    pub(super) fn explicit(&mut self, start: usize, end: usize, paragraph: u8) {
        let mut stack = [Entry {
            level: paragraph,
            over: ON,
            isolate: false,
        }; MAX_DEPTH as usize + 2];
        let mut depth = 1;
        let (mut overflow_isolates, mut overflow_embeddings, mut valid_isolates) =
            (0u32, 0u32, 0u32);
        for i in start..end {
            let top = stack[depth - 1];
            let class = self.classes[i];
            match class {
                RLE | LRE | RLO | LRO => {
                    let rtl = matches!(class, RLE | RLO);
                    let level = next_level(top.level, rtl);
                    self.levels[i] = top.level;
                    if level <= MAX_DEPTH && overflow_isolates == 0 && overflow_embeddings == 0 {
                        stack[depth] = Entry {
                            level,
                            over: match class {
                                RLO => R,
                                LRO => L,
                                _ => ON,
                            },
                            isolate: false,
                        };
                        depth += 1;
                    } else if overflow_isolates == 0 {
                        overflow_embeddings += 1;
                    }
                }
                RLI | LRI | FSI => {
                    self.levels[i] = top.level;
                    if top.over != ON {
                        self.types[i] = top.over;
                    }
                    let rtl = match class {
                        RLI => true,
                        LRI => false,
                        _ => {
                            let pdi = self.matching[i];
                            let stop = if pdi == NONE { end } else { pdi as usize };
                            self.first_strong(i + 1, stop) == Some(1)
                        }
                    };
                    let level = next_level(top.level, rtl);
                    if level <= MAX_DEPTH && overflow_isolates == 0 && overflow_embeddings == 0 {
                        valid_isolates += 1;
                        stack[depth] = Entry {
                            level,
                            over: ON,
                            isolate: true,
                        };
                        depth += 1;
                    } else {
                        overflow_isolates += 1;
                    }
                }
                PDI => {
                    if overflow_isolates > 0 {
                        overflow_isolates -= 1;
                    } else if valid_isolates > 0 {
                        overflow_embeddings = 0;
                        while !stack[depth - 1].isolate {
                            depth -= 1;
                        }
                        depth -= 1;
                        valid_isolates -= 1;
                    }
                    let top = stack[depth - 1];
                    self.levels[i] = top.level;
                    if top.over != ON {
                        self.types[i] = top.over;
                    }
                }
                PDF => {
                    if overflow_isolates > 0 {
                    } else if overflow_embeddings > 0 {
                        overflow_embeddings -= 1;
                    } else if !top.isolate && depth >= 2 {
                        depth -= 1;
                    }
                    self.levels[i] = stack[depth - 1].level;
                }
                B => self.levels[i] = paragraph,
                BN => self.levels[i] = top.level,
                _ => {
                    self.levels[i] = top.level;
                    if top.over != ON {
                        self.types[i] = top.over;
                    }
                }
            }
        }
    }

    /// Removed characters take the resolved level of the one before them.
    pub(super) fn level_removed(&mut self, start: usize, end: usize, paragraph: u8) {
        let mut before = paragraph;
        for i in start..end {
            if self.classes[i].is_removed() {
                self.levels[i] = before;
            } else {
                before = self.levels[i];
            }
        }
    }

    /// BD7: the level runs of `start..end`, removed characters skipped.
    pub(super) fn level_runs(&mut self, start: usize, end: usize) {
        self.runs.clear();
        let mut current: Option<(u32, u32, u8)> = None;
        for i in start..end {
            if self.classes[i].is_removed() {
                continue;
            }
            let level = self.levels[i];
            match &mut current {
                Some((_, last, l)) if *l == level => *last = i as u32,
                _ => {
                    if let Some((first, last, _)) = current {
                        self.runs.push((first, last));
                    }
                    current = Some((i as u32, i as u32, level));
                }
            }
        }
        if let Some((first, last, _)) = current {
            self.runs.push((first, last));
        }
    }

    /// BD13: when level run `r` starts an isolating run sequence, collects its characters into
    /// `sequence` and returns true.
    pub(super) fn sequence_from(&mut self, r: usize) -> bool {
        let (first, _) = self.runs[r];
        if self.classes[first as usize] == PDI && self.matching[first as usize] != NONE {
            return false;
        }
        self.sequence.clear();
        let mut r = r;
        loop {
            let (first, last) = self.runs[r];
            for i in first..=last {
                if !self.classes[i as usize].is_removed() {
                    self.sequence.push(i);
                }
            }
            let pdi = self.matching[last as usize];
            if !self.classes[last as usize].is_isolate_initiator() || pdi == NONE {
                return true;
            }
            match self.runs.binary_search_by_key(&pdi, |&(f, _)| f) {
                Ok(next) => r = next,
                Err(_) => return true,
            }
        }
    }
}

/// The least odd (`rtl`) or even level above `level`.
fn next_level(level: u8, rtl: bool) -> u8 {
    if rtl {
        (level + 1) | 1
    } else {
        (level + 2) & !1
    }
}
