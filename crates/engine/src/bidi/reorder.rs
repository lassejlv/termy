//! The levels of a line (L1) and its visual order (L2).

use std::ops::Range;

use super::{Bidi, BidiClass};
use BidiClass::*;

impl Bidi {
    /// The line `range` of the resolved text: its levels after L1 into `levels`, and into
    /// `order` the index of the character shown at each visual position, left to right.
    pub fn line(&self, range: Range<usize>, levels: &mut Vec<u8>, order: &mut Vec<usize>) {
        levels.clear();
        levels.extend_from_slice(&self.levels[range.clone()]);
        // L1: separators, and whitespace (isolate controls, removed characters) before them or
        // at the end of the line, go back to the paragraph level.
        let resets = |c: BidiClass| matches!(c, WS | FSI | LRI | RLI | PDI) || c.is_removed();
        let mut trailing = true;
        for i in range.clone().rev() {
            let class = self.classes[i];
            let at = i - range.start;
            if matches!(class, S | B) {
                levels[at] = self.paragraph_level(i);
                trailing = true;
            } else if trailing && resets(class) {
                levels[at] = self.paragraph_level(i);
            } else {
                trailing = false;
            }
        }
        reorder(levels, order);
        for i in order.iter_mut() {
            *i += range.start;
        }
    }
}

/// L2: `order` gets the positions `0..levels.len()` in visual order: from the highest level
/// down to the lowest odd level present, every run at that level or above is reversed.
pub fn reorder(levels: &[u8], order: &mut Vec<usize>) {
    order.clear();
    order.extend(0..levels.len());
    let Some(&max) = levels.iter().max() else {
        return;
    };
    let Some(min_odd) = levels.iter().copied().filter(|l| l & 1 == 1).min() else {
        return;
    };
    let mut level = max;
    while level >= min_odd {
        let mut i = 0;
        while i < levels.len() {
            if levels[order[i]] < level {
                i += 1;
                continue;
            }
            let run = (i..levels.len())
                .find(|&j| levels[order[j]] < level)
                .unwrap_or(levels.len());
            order[i..run].reverse();
            i = run;
        }
        level -= 1;
    }
}
