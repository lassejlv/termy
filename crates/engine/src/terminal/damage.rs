//! Per-row damage tracking for renderers.

/// Viewport rows changed since damage was last cleared.
#[derive(Clone, Debug)]
pub struct Damage {
    all: bool,
    bits: Vec<u64>,
    rows: u16,
    /// Row marked last, so repeated marks of one row (every print on it) are free.
    last: u16,
}

impl Damage {
    pub(super) fn new(rows: u16) -> Self {
        Damage {
            all: true,
            bits: vec![0; (rows as usize).div_ceil(64)],
            rows,
            last: u16::MAX,
        }
    }

    /// Everything must be redrawn (scroll, resize, screen switch, palette change, ...).
    pub fn is_all(&self) -> bool {
        self.all
    }

    pub fn is_empty(&self) -> bool {
        !self.all && self.bits.iter().all(|&w| w == 0)
    }

    pub fn is_dirty(&self, y: u16) -> bool {
        self.all
            || self
                .bits
                .get(y as usize / 64)
                .is_some_and(|w| w & (1 << (y % 64)) != 0)
    }

    pub(super) fn height(&self) -> u16 {
        self.rows
    }

    /// Changed viewport rows in ascending order (every row when [`Damage::is_all`]).
    pub fn rows(&self) -> impl Iterator<Item = u16> + '_ {
        (0..self.rows).filter(|&y| self.is_dirty(y))
    }

    #[inline]
    pub(super) fn mark(&mut self, y: u16) {
        if y != self.last {
            self.last = y;
            self.bits[y as usize / 64] |= 1 << (y % 64);
        }
    }

    /// Marks rows `top..=bottom`, clipped to the viewport, a word at a time.
    pub(super) fn mark_range(&mut self, top: usize, bottom: usize) {
        let bottom = bottom.min(self.rows as usize - 1);
        if top > bottom {
            return;
        }
        let (first, last) = (top / 64, bottom / 64);
        for (w, bits) in self.bits[first..=last].iter_mut().enumerate() {
            let lo = if w == 0 { top % 64 } else { 0 };
            let hi = if first + w == last { bottom % 64 } else { 63 };
            *bits |= u64::MAX >> (63 - hi) & u64::MAX << lo;
        }
    }

    pub(super) fn mark_all(&mut self) {
        self.all = true;
    }

    pub(super) fn clear(&mut self) {
        self.all = false;
        self.bits.fill(0);
        self.last = u16::MAX;
    }

    pub(super) fn resize(&mut self, rows: u16) {
        *self = Damage::new(rows);
    }
}

#[cfg(test)]
mod tests {
    use super::Damage;

    #[test]
    fn mark_range_sets_exactly_the_rows_across_words() {
        for (top, bottom) in [
            (0, 0),
            (3, 63),
            (60, 130),
            (64, 127),
            (140, 500),
            (149, 149),
        ] {
            let mut damage = Damage::new(150);
            damage.clear();
            damage.mark_range(top, bottom);
            let expected: Vec<u16> = (top as u16..=bottom.min(149) as u16).collect();
            assert_eq!(
                damage.rows().collect::<Vec<_>>(),
                expected,
                "{top}..={bottom}"
            );
        }
    }
}
