//! Per-row damage tracking for renderers, with a scroll hint.

/// Viewport rows `top..=bottom` moved by `delta` rows since damage was last
/// cleared: up when positive (what was drawn at row `y` belongs at
/// `y - delta`), down when negative.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scroll {
    pub top: u16,
    pub bottom: u16,
    pub delta: i32,
}

/// Viewport rows changed since damage was last cleared.
///
/// [`Damage::rows`] lists every row that differs from the last frame,
/// moved rows included, so redrawing those is always enough. A renderer that
/// can move pixels can instead apply [`Damage::scroll`] and then redraw only
/// [`Damage::redraw_rows`]: rows whose content changed and rows the move
/// exposed.
#[derive(Clone, Debug)]
pub struct Damage {
    /// The last clear was a display projection, with no intervening reflow or reset.
    pub(super) display_baseline: bool,
    all: bool,
    cols: u16,
    /// Dirty column intervals after replaying the ordered moves. Empty is (MAX,0).
    spans: Vec<(u16, u16)>,
    moves: Vec<Scroll>,
    /// Rows to draw after applying `scroll`.
    redraw: Rows,
    /// Rows `top..=bottom` that moved; with `redraw`, the rows that differ.
    moved: Option<(u16, u16)>,
    scroll: Option<Scroll>,
    /// Two moves that one hint cannot describe happened: moves are marked as
    /// changes until cleared.
    mixed: bool,
    rows: u16,
    /// Row marked last, so repeated marks of one row (every print on it) are free.
    last: u16,
}

impl Default for Damage {
    fn default() -> Self {
        Self::new(0, 0)
    }
}

impl Damage {
    pub(super) fn new(cols: u16, rows: u16) -> Self {
        Damage {
            display_baseline: false,
            cols,
            spans: vec![(u16::MAX, 0); rows as usize],
            moves: Vec::with_capacity(32),
            all: true,
            redraw: Rows::new(rows),
            moved: None,
            scroll: None,
            mixed: false,
            rows,
            last: u16::MAX,
        }
    }

    /// Replay these viewport moves in order, then repaint the intervals returned
    /// by `changed_columns`. The simpler single-scroll API remains independent.
    pub fn scrolls(&self) -> &[Scroll] {
        if self.all { &[] } else { &self.moves }
    }

    /// Half-open conservative column span after applying all `scrolls`.
    /// A wide character cut by a write can extend beyond the written range.
    pub fn changed_columns(&self, y: u16) -> Option<std::ops::Range<u16>> {
        let &(a, b) = self.spans.get(usize::from(y))?;
        if self.all {
            Some(0..self.cols)
        } else {
            (a < b).then_some(a..b)
        }
    }

    /// Previous frame row whose content can be reused without patching.
    pub fn source_row(&self, y: u16) -> Option<u16> {
        if y >= self.rows || self.changed_columns(y).is_some() {
            return None;
        }
        let mut src = y;
        for m in self.scrolls().iter().rev() {
            if (m.top..=m.bottom).contains(&src) {
                src = (i32::from(src) + m.delta) as u16;
            }
        }
        Some(src)
    }

    /// Everything must be redrawn (resize, screen switch, palette change, ...).
    pub fn is_all(&self) -> bool {
        self.all
    }

    pub fn is_empty(&self) -> bool {
        !self.all && self.moved.is_none() && self.redraw.is_empty()
    }

    /// Row `y` differs from the last frame (it changed or moved).
    pub fn is_dirty(&self, y: u16) -> bool {
        self.all || self.redraw.get(y) || self.moved.is_some_and(|(t, b)| (t..=b).contains(&y))
    }

    pub(super) fn height(&self) -> u16 {
        self.rows
    }

    /// Rows that differ from the last frame in ascending order (every row when
    /// [`Damage::is_all`]).
    pub fn rows(&self) -> impl Iterator<Item = u16> + '_ {
        (0..self.rows).filter(|&y| self.is_dirty(y))
    }

    /// The move to apply to the last frame before drawing [`Damage::redraw_rows`];
    /// `None` when nothing moved, everything is redrawn, or the moves since the
    /// last frame were not one region scrolled one way.
    pub fn scroll(&self) -> Option<Scroll> {
        self.scroll.filter(|_| !self.all)
    }

    /// Rows to draw after applying [`Damage::scroll`], ascending; the same as
    /// [`Damage::rows`] when there is no scroll.
    pub fn redraw_rows(&self) -> impl Iterator<Item = u16> + '_ {
        (0..self.rows).filter(|&y| {
            self.all || self.redraw.get(y) || (self.scroll.is_none() && self.is_dirty(y))
        })
    }

    #[inline]
    pub(super) fn mark(&mut self, y: u16) {
        self.mark_span(y, 0, self.cols);
    }

    #[inline]
    pub(super) fn mark_span(&mut self, y: u16, start: u16, end: u16) {
        if self.all {
            return;
        }
        let span = &mut self.spans[y as usize];
        *span = (span.0.min(start), span.1.max(end));
        if y != self.last {
            self.last = y;
            self.redraw.set(y);
        }
    }

    /// Marks rows `top..=bottom`, clipped to the viewport.
    pub(super) fn mark_range(&mut self, top: usize, bottom: usize) {
        if let Some(spans) = self.spans.get_mut(top..=bottom.min(self.rows as usize - 1)) {
            spans.fill((0, self.cols));
        }
        self.redraw.set_range(top, bottom);
    }

    /// Rows `top..=bottom` moved up by `delta` rows (down when negative); the
    /// rows the move exposes are drawn anew.
    #[inline]
    pub(super) fn scroll_rows(&mut self, top: u16, bottom: u16, delta: i32) {
        self.last = u16::MAX;
        if self.all || delta == 0 {
            return;
        }
        let height = (bottom - top + 1) as i32;
        if delta.unsigned_abs() >= height as u32 || self.moves.len() == 32 {
            self.mark_all();
            return;
        }
        self.record_move(top, bottom, delta);
        let total = self.scroll.map_or(0, |s| s.delta) + delta;
        if !self.mixed
            && self.moved.is_none_or(|region| region == (top, bottom))
            && delta.abs() < height
            && total.abs() < height
        {
            self.redraw.shift(top as usize, bottom as usize, delta);
            self.moved = Some((top, bottom));
            self.scroll = (total != 0).then_some(Scroll {
                top,
                bottom,
                delta: total,
            });
        } else {
            self.unhinted_move(top, bottom);
        }
    }

    fn record_move(&mut self, top: u16, bottom: u16, delta: i32) {
        let part = &mut self.spans[top as usize..=bottom as usize];
        let n = delta.unsigned_abs() as usize;
        let keep = part.len() - n;
        if delta > 0 {
            part.copy_within(n.., 0);
            part[keep..].fill((0, self.cols));
        } else {
            part.copy_within(..keep, n);
            part[..n].fill((0, self.cols));
        }
        if let Some(m) = self.moves.last_mut()
            && (m.top, m.bottom) == (top, bottom)
            && m.delta.signum() == delta.signum()
        {
            // A whole region exposed since the last frame needs no larger move.
            let height = part.len() as i32;
            m.delta = (m.delta + delta).clamp(-height, height);
        } else {
            self.moves.push(Scroll { top, bottom, delta });
        }
    }

    /// A move one hint cannot describe: everything that moved is drawn anew,
    /// which for the whole viewport is everything (and makes later moves free).
    #[cold]
    fn unhinted_move(&mut self, top: u16, bottom: u16) {
        if top == 0 && bottom + 1 == self.rows {
            self.all = true;
            return;
        }
        if let Some((t, b)) = self.moved.take() {
            self.redraw.set_range(t as usize, b as usize);
        }
        self.redraw.set_range(top as usize, bottom as usize);
        self.scroll = None;
        self.mixed = true;
    }

    pub(super) fn mark_all(&mut self) {
        self.all = true;
    }

    pub(super) fn clear(&mut self) {
        self.display_baseline = false;
        self.all = false;
        self.moves.clear();
        self.spans.fill((u16::MAX, 0));
        self.redraw.clear();
        self.moved = None;
        self.scroll = None;
        self.mixed = false;
        self.last = u16::MAX;
    }

    pub(super) fn resize(&mut self, cols: u16, rows: u16) {
        *self = Damage::new(cols, rows);
    }
}

/// One bit per viewport row.
#[derive(Clone, Debug)]
struct Rows {
    words: Vec<u64>,
    rows: usize,
}

impl Rows {
    fn new(rows: u16) -> Self {
        Rows {
            words: vec![0; (rows as usize).div_ceil(64)],
            rows: rows as usize,
        }
    }

    fn get(&self, y: u16) -> bool {
        self.words
            .get(y as usize / 64)
            .is_some_and(|w| w & (1 << (y % 64)) != 0)
    }

    #[inline]
    fn set(&mut self, y: u16) {
        self.words[y as usize / 64] |= 1 << (y % 64);
    }

    fn is_empty(&self) -> bool {
        self.words.iter().all(|&w| w == 0)
    }

    fn clear(&mut self) {
        self.words.fill(0);
    }

    /// Sets rows `top..=bottom`, clipped, a word at a time.
    fn set_range(&mut self, top: usize, bottom: usize) {
        let bottom = bottom.min(self.rows - 1);
        if top > bottom {
            return;
        }
        let (first, last) = (top / 64, bottom / 64);
        for (w, bits) in self.words[first..=last].iter_mut().enumerate() {
            *bits |= range_mask(first + w, top, bottom);
        }
    }

    /// The 64 bits starting at row `start` (which may be negative); rows
    /// outside the set read as 0.
    fn bits_at(&self, start: isize) -> u64 {
        let word = |i: isize| -> u64 {
            usize::try_from(i)
                .ok()
                .and_then(|i| self.words.get(i))
                .copied()
                .unwrap_or(0)
        };
        let (index, offset) = (start.div_euclid(64), start.rem_euclid(64) as u32);
        let low = word(index) >> offset;
        if offset == 0 {
            low
        } else {
            low | word(index + 1) << (64 - offset)
        }
    }

    /// Moves the bits of rows `top..=bottom` up by `delta` rows (down when
    /// negative), setting the rows that move exposes. Word at a time; words
    /// are rewritten in the order that reads each source before it changes.
    fn shift(&mut self, top: usize, bottom: usize, delta: i32) {
        // Up to 64 rows: one word, rows `lo..=hi` are `span(lo, hi)`.
        if let [word] = self.words.as_mut_slice() {
            let span = |lo: usize, hi: usize| u64::MAX >> (63 - hi) & u64::MAX << lo;
            let (moved, open) = if delta > 0 {
                let d = delta as usize;
                (
                    *word >> d & span(top, bottom - d),
                    span(bottom + 1 - d, bottom),
                )
            } else {
                let d = (-delta) as usize;
                (*word << d & span(top + d, bottom), span(top, top + d - 1))
            };
            *word = *word & !span(top, bottom) | moved | open;
            return;
        }
        let (first, last) = (top / 64, bottom / 64);
        let d = delta as isize;
        // Rows that receive moved bits, and rows the move exposes.
        let (kept_top, kept_bottom, open_top, open_bottom) = if delta > 0 {
            (
                top,
                bottom - delta as usize,
                bottom + 1 - delta as usize,
                bottom,
            )
        } else {
            let up = (-delta) as usize;
            (top + up, bottom, top, top + up - 1)
        };
        let update = |words: &Rows, w: usize| -> u64 {
            let moved = words.bits_at((w * 64) as isize + d) & range_mask(w, kept_top, kept_bottom);
            let region = range_mask(w, top, bottom);
            words.words[w] & !region | moved | range_mask(w, open_top, open_bottom)
        };
        if delta > 0 {
            for w in first..=last {
                self.words[w] = update(self, w);
            }
        } else {
            for w in (first..=last).rev() {
                self.words[w] = update(self, w);
            }
        }
    }
}

/// The bits of word `w` that fall in rows `top..=bottom` (empty when they do not overlap).
fn range_mask(w: usize, top: usize, bottom: usize) -> u64 {
    let (lo, hi) = (w * 64, w * 64 + 63);
    if bottom < lo || top > hi || top > bottom {
        return 0;
    }
    let from = top.max(lo) - lo;
    let to = bottom.min(hi) - lo;
    u64::MAX >> (63 - to) & u64::MAX << from
}

#[cfg(test)]
mod tests {
    use super::{Damage, Rows};

    #[test]
    fn shift_matches_a_row_by_row_move_across_words() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as usize % n
        };
        for _ in 0..2000 {
            let rows = 1 + next(200);
            let mut set = Rows::new(rows as u16);
            let mut model = vec![false; rows];
            for (y, bit) in model.iter_mut().enumerate() {
                if next(3) == 0 {
                    set.set(y as u16);
                    *bit = true;
                }
            }
            let top = next(rows);
            let bottom = top + next(rows - top);
            let height = bottom - top + 1;
            if height < 2 {
                continue;
            }
            let delta = 1 + next(height - 1) as i32;
            let delta = if next(2) == 0 { delta } else { -delta };
            set.shift(top, bottom, delta);
            let old = model.clone();
            for (y, bit) in model.iter_mut().enumerate().take(bottom + 1).skip(top) {
                let from = y as i32 + delta;
                *bit = !(top as i32..=bottom as i32).contains(&from) || old[from as usize];
            }
            let got: Vec<bool> = (0..rows).map(|y| set.get(y as u16)).collect();
            assert_eq!(got, model, "{rows} rows, {top}..={bottom} by {delta}");
        }
    }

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
            let mut damage = Damage::new(80, 150);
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
