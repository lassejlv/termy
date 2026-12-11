//! Horizontal tab stops.

#[derive(Clone, Debug)]
pub(super) struct TabStops {
    bits: Vec<u64>,
    cols: u16,
}

const INTERVAL: u16 = 8;

impl TabStops {
    pub fn new(cols: u16) -> Self {
        let mut tabs = TabStops {
            bits: vec![0; (cols as usize).div_ceil(64)],
            cols,
        };
        tabs.reset_from(0);
        tabs
    }

    /// Default stops every 8 columns from `start` on.
    fn reset_from(&mut self, start: u16) {
        for x in start..self.cols {
            self.set(x, x % INTERVAL == 0 && x > 0);
        }
    }

    pub fn resize(&mut self, cols: u16) {
        let old = self.cols;
        self.bits.resize((cols as usize).div_ceil(64), 0);
        self.cols = cols;
        if cols > old {
            self.reset_from(old);
        }
    }

    pub fn set(&mut self, x: u16, on: bool) {
        if x >= self.cols {
            return;
        }
        let (word, bit) = (x as usize / 64, x % 64);
        if on {
            self.bits[word] |= 1 << bit;
        } else {
            self.bits[word] &= !(1 << bit);
        }
    }

    pub fn clear_all(&mut self) {
        self.bits.fill(0);
    }

    pub fn is_set(&self, x: u16) -> bool {
        self.bits[x as usize / 64] & (1 << (x % 64)) != 0
    }

    /// Next stop after `x`, or `limit` when none comes first.
    pub fn next(&self, x: u16, limit: u16) -> u16 {
        (x + 1..limit)
            .find(|&c| self.is_set(c))
            .unwrap_or(limit.max(x))
    }

    /// Previous stop before `x`, or `limit` when none comes first.
    pub fn prev(&self, x: u16, limit: u16) -> u16 {
        (limit..x)
            .rev()
            .find(|&c| self.is_set(c))
            .unwrap_or(limit.min(x))
    }
}

crate::snapshot::record!(TabStops { bits, cols }, |v| v.bits.len()
    == (v.cols as usize).div_ceil(64));
impl TabStops {
    pub(super) fn width(&self) -> u16 {
        self.cols
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_stops_and_resize() {
        let mut t = TabStops::new(20);
        assert_eq!(t.next(0, 19), 8);
        assert_eq!(t.next(8, 19), 16);
        assert_eq!(t.next(16, 19), 19);
        assert_eq!(t.prev(16, 0), 8);
        assert_eq!(t.prev(3, 0), 0);
        t.clear_all();
        t.set(5, true);
        t.resize(30);
        assert_eq!(t.next(0, 29), 5);
        assert_eq!(t.next(5, 29), 24);
    }
}
