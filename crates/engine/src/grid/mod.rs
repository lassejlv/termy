//! Screen and scrollback storage.
//!
//! Every line (scrollback first, oldest at the front, then the screen rows)
//! lives in a slot of one cell slab; a ring of slot indices orders them.
//! Scrolling the whole screen moves one slot index, a region scroll rotates
//! the slot indices of the region, and no cell is copied either way.
//!
//! Compaction (off the feed path: [`Grid::compact`]) packs the oldest history
//! into cold rows of a byte or two a character (`cold.rs`), in front of the
//! slab's lines; reading one decodes it into a cache the next compaction drops.

mod checkpoint;
mod cold;
mod resize;
mod row;
#[cfg(test)]
mod tests;

pub use row::RowView;
pub use row::{LineSize, ShellMarks};
pub(crate) use row::{RowMeta, RowMut};

use std::collections::VecDeque;
use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::cell::Cell;
use cold::Cold;

/// History lines nearest the screen stay in the slab: reading, scrolling and
/// search over recent output never decode. Unit tests keep few, to pack often.
const HOT_HISTORY: usize = if cfg!(test) { 6 } else { 512 };
/// Cold rows decoded since the last compaction, past which it drops them all.
const DECODED_KEEP: usize = if cfg!(test) { 16 } else { 4096 };

pub(crate) struct Grid {
    cols: u16,
    rows: u16,
    max_history: usize,
    /// The oldest history lines, packed.
    cold: VecDeque<Cold>,
    /// Cold rows decoded since the last compaction.
    decoded: AtomicUsize,
    /// Slot of every other line: hot history first, then `rows` screen rows.
    lines: VecDeque<u32>,
    /// `cols` cells per slot.
    cells: Vec<Cell>,
    meta: Vec<RowMeta>,
    free: Vec<u32>,
    /// Absolute number of the oldest line (cold or not): how many lines have left the front of
    /// scrollback, so line numbers stay stable while history is evicted.
    first_line: u64,
}

impl Grid {
    /// An absent alternate screen. Empty collections allocate no slab.
    pub fn unallocated() -> Self {
        Self::empty(0, 0, 0)
    }

    pub fn prepare_resize(&mut self, cols: u16, limit: usize) {
        if cols != self.cols {
            // The reflow writer needs the new cap before it allocates rows.
            self.max_history = limit;
        }
    }

    pub fn new(cols: u16, rows: u16, max_history: usize) -> Self {
        let mut grid = Grid::empty(cols, rows, max_history);
        for _ in 0..rows {
            let slot = grid.alloc_slot();
            grid.lines.push_back(slot);
        }
        grid
    }

    fn empty(cols: u16, rows: u16, max_history: usize) -> Self {
        Grid {
            cols,
            rows,
            max_history,
            cold: VecDeque::new(),
            decoded: AtomicUsize::new(0),
            lines: VecDeque::with_capacity(rows as usize),
            cells: Vec::with_capacity(cols as usize * rows as usize),
            meta: Vec::with_capacity(rows as usize),
            free: Vec::new(),
            first_line: 0,
        }
    }

    #[inline]
    pub fn cols(&self) -> u16 {
        self.cols
    }

    #[inline]
    pub fn rows(&self) -> u16 {
        self.rows
    }

    #[inline]
    pub fn history_len(&self) -> usize {
        self.cold.len() + self.lines.len() - self.rows as usize
    }

    /// Index in `lines` of screen row 0.
    #[inline]
    fn screen_start(&self) -> usize {
        self.lines.len() - self.rows as usize
    }

    pub fn max_history(&self) -> usize {
        self.max_history
    }

    pub fn total_lines(&self) -> usize {
        self.cold.len() + self.lines.len()
    }

    /// Absolute number of the oldest line (see `Grid::first_line`).
    pub fn first_line(&self) -> u64 {
        self.first_line
    }

    /// Shift a mirror's window forward, keeping the overlapping lines in their slots.
    pub fn display_window(&mut self, first: u64, history: usize) {
        let drop = (first - self.first_line).min(self.history_len() as u64) as usize;
        let cold = drop.min(self.cold.len());
        self.cold.drain(..cold);
        self.free.extend(self.lines.drain(..drop - cold));
        self.first_line = first;
        while self.history_len() < history {
            let slot = self.alloc_slot();
            self.lines.push_back(slot);
        }
    }

    /// Replace a whole hot row, including one that just went into history.
    pub fn display_row(&mut self, index: usize, meta: RowMeta, cells: &[Cell]) {
        let slot = self.lines[index - self.cold.len()] as usize;
        let start = slot * self.cols as usize;
        self.cells[start..start + cells.len()].copy_from_slice(cells);
        self.meta[slot] = meta;
    }

    /// Line `index` counting from the oldest scrollback line.
    pub fn line(&self, index: usize) -> RowView<'_> {
        match self.cold.get(index) {
            Some(cold) => RowView::new(cold.cells(&self.decoded), self.cols, cold.meta),
            None => self.hot_line(index - self.cold.len()),
        }
    }

    /// Line `index` of the slab's lines.
    fn hot_line(&self, index: usize) -> RowView<'_> {
        let slot = self.lines[index] as usize;
        let cols = self.cols as usize;
        RowView::new(
            &self.cells[slot * cols..(slot + 1) * cols],
            self.cols,
            self.meta[slot],
        )
    }

    /// Line `index` of [`Grid::line`], decoding a cold line into `scratch` instead of its
    /// cache: for passes over every line.
    pub fn line_in<'a>(&'a self, index: usize, scratch: &'a mut Vec<Cell>) -> RowView<'a> {
        let Some(cold) = self.cold.get(index) else {
            return self.line(index);
        };
        scratch.clear();
        cold.for_each_cell(|c| scratch.push(c));
        RowView::new(scratch, self.cols, cold.meta)
    }

    /// The length, wrap flag and shell marks of line `index`, without its cells.
    pub fn meta(&self, index: usize) -> RowMeta {
        match self.cold.get(index) {
            Some(cold) => cold.meta,
            None => self.meta[self.lines[index - self.cold.len()] as usize],
        }
    }

    /// Screen row `y`.
    #[inline]
    pub fn row(&self, y: u16) -> RowView<'_> {
        self.hot_line(self.screen_start() + y as usize)
    }

    #[inline]
    pub fn row_mut(&mut self, y: u16) -> RowMut<'_> {
        let slot = self.lines[self.screen_start() + y as usize];
        self.slot_mut(slot)
    }

    #[inline]
    fn slot_mut(&mut self, slot: u32) -> RowMut<'_> {
        let cols = self.cols as usize;
        let slot = slot as usize;
        RowMut::new(
            &mut self.cells[slot * cols..(slot + 1) * cols],
            &mut self.meta[slot],
        )
    }

    fn alloc_slot(&mut self) -> u32 {
        if let Some(slot) = self.free.pop() {
            self.meta[slot as usize] = RowMeta::default();
            return slot;
        }
        let cols = self.cols as usize;
        if self.cells.len() == self.cells.capacity() {
            // Grow geometrically, but never past what the line limit can use.
            let max = (self.rows as usize)
                .saturating_add(self.max_history)
                .saturating_mul(cols);
            let want = (self.cells.capacity() * 2)
                .max(64 * cols)
                .min(max.max(self.cells.len() + cols));
            self.cells.reserve_exact(want - self.cells.len());
        }
        self.cells.resize(self.cells.len() + cols, Cell::BLANK);
        self.meta.push(RowMeta::default());
        (self.meta.len() - 1) as u32
    }

    #[inline]
    fn reset_slot(&mut self, slot: u32, blank: Cell) {
        if blank == Cell::BLANK {
            // A row's cells past its length are blank: only its metadata changes.
            self.meta[slot as usize] = RowMeta::default();
        } else {
            self.slot_mut(slot).clear(blank);
        }
    }

    /// Scrolls screen rows `top..=bottom` up by `n`, filling the bottom with `blank`
    /// rows. With `to_history` and `top == 0`, the rows leaving the region become
    /// scrollback. Returns the number of lines added to scrollback.
    pub fn scroll_up(
        &mut self,
        top: u16,
        bottom: u16,
        n: u16,
        blank: Cell,
        to_history: bool,
    ) -> usize {
        let n = n.min(bottom - top + 1) as usize;
        if to_history && top == 0 && self.max_history > 0 {
            for _ in 0..n {
                let slot = if self.history_len() < self.max_history {
                    self.alloc_slot()
                } else if self.cold.is_empty() {
                    self.first_line += 1;
                    self.lines.pop_front().expect("history is not empty")
                } else {
                    self.evict_cold()
                };
                self.reset_slot(slot, blank);
                self.insert_line(self.screen_start() + bottom as usize + 1, slot);
            }
            return n;
        }
        for _ in 0..n {
            let h = self.screen_start();
            let slot = self.lines.remove(h + top as usize).expect("row in range");
            self.reset_slot(slot, blank);
            self.insert_line(h + bottom as usize, slot);
        }
        0
    }

    /// Drops the oldest line, a packed one, for a new line's slot.
    #[cold]
    fn evict_cold(&mut self) -> u32 {
        self.cold.pop_front();
        self.first_line += 1;
        self.alloc_slot()
    }

    #[inline]
    fn insert_line(&mut self, at: usize, slot: u32) {
        if at == self.lines.len() {
            self.lines.push_back(slot);
        } else {
            self.lines.insert(at, slot);
        }
    }

    /// Scrolls screen rows `top..=bottom` down by `n`, filling the top with `blank` rows.
    pub fn scroll_down(&mut self, top: u16, bottom: u16, n: u16, blank: Cell) {
        let n = n.min(bottom - top + 1);
        for _ in 0..n {
            let h = self.screen_start();
            let slot = self
                .lines
                .remove(h + bottom as usize)
                .expect("row in range");
            self.reset_slot(slot, blank);
            self.lines.insert(h + top as usize, slot);
        }
    }

    /// Copies `x..end` of screen row `src` onto screen row `dst`.
    pub fn copy_cells(&mut self, src: u16, dst: u16, x: usize, end: usize) {
        let h = self.screen_start();
        let (s, d) = (
            self.lines[h + src as usize] as usize,
            self.lines[h + dst as usize] as usize,
        );
        self.slot_mut(s as u32).cells_mut(end);
        self.slot_mut(d as u32).cells_mut(end);
        let cols = self.cols as usize;
        self.cells
            .copy_within(s * cols + x..s * cols + end, d * cols + x);
    }

    /// Drops all scrollback and releases its memory.
    pub fn clear_history(&mut self) {
        if self.history_len() == 0 {
            return;
        }
        let mut fresh = Grid::empty(self.cols, self.rows, self.max_history);
        for y in 0..self.rows {
            fresh.push_line(self.row(y));
        }
        fresh.first_line = self.first_line + self.history_len() as u64;
        *self = fresh;
    }

    /// Keeps at most `max` lines of scrollback from now on, dropping the oldest beyond it and
    /// releasing their memory. Returns whether lines went.
    pub fn set_max_history(&mut self, max: usize) -> bool {
        self.max_history = max;
        let drop = self.history_len().saturating_sub(max);
        if drop == 0 {
            return false;
        }
        let mut fresh = Grid::empty(self.cols, self.rows, max);
        for i in drop..self.total_lines() {
            fresh.push_line(self.line(i));
        }
        fresh.first_line = self.first_line + drop as u64;
        *self = fresh;
        true
    }

    /// Appends a copy of `row` (same width) as the newest line.
    fn push_line(&mut self, row: RowView<'_>) {
        let slot = self.alloc_slot();
        let mut dst = self.slot_mut(slot);
        dst.cells_mut(row.cells().len())
            .copy_from_slice(row.cells());
        dst.set_wrapped(row.wrapped());
        dst.copy_attrs(row.meta());
        self.lines.push_back(slot);
    }

    /// Every initialized cell of every line, for garbage collection of side tables.
    pub fn for_each_cell(&self, f: impl FnMut(&Cell)) {
        self.for_each_cell_in(0..self.total_lines(), f);
    }

    /// Every initialized cell of lines `lines` (indices, oldest first).
    pub fn for_each_cell_in(&self, lines: Range<usize>, mut f: impl FnMut(&Cell)) {
        let cold = self.cold.len();
        for line in self.cold.range(lines.start.min(cold)..lines.end.min(cold)) {
            line.for_each_cell(|c| f(&c));
        }
        let cols = self.cols as usize;
        let hot = lines.start.max(cold) - cold..lines.end.max(cold) - cold;
        for &slot in self.lines.range(hot) {
            let slot = slot as usize;
            let len = self.meta[slot].len as usize;
            self.cells[slot * cols..slot * cols + len]
                .iter()
                .for_each(&mut f);
        }
    }

    /// Changes every initialized cell of lines `lines` in place.
    pub fn map_cells_in(&mut self, lines: Range<usize>, mut f: impl FnMut(&mut Cell)) {
        let cold = self.cold.len();
        for line in self
            .cold
            .range_mut(lines.start.min(cold)..lines.end.min(cold))
        {
            line.map(&mut f);
        }
        let cols = self.cols as usize;
        let hot = lines.start.max(cold) - cold..lines.end.max(cold) - cold;
        for &slot in self.lines.range(hot) {
            let slot = slot as usize;
            let len = self.meta[slot].len as usize;
            self.cells[slot * cols..slot * cols + len]
                .iter_mut()
                .for_each(&mut f);
        }
    }

    #[cfg(any(test, target_arch = "x86_64"))]
    pub fn cold_lines(&self) -> usize {
        self.cold.len()
    }

    /// Whether [`Grid::compact`] has work: history to pack, decoded rows to drop or slab
    /// memory to return.
    pub fn needs_compaction(&self) -> bool {
        self.screen_start() > HOT_HISTORY
            || self.decoded.load(Ordering::Relaxed) > DECODED_KEEP
            || self.slab_mostly_free()
    }

    fn slab_mostly_free(&self) -> bool {
        self.free.len() > 256 && self.free.len() * 2 > self.meta.len()
    }

    /// Packs up to `budget` history lines older than the newest `HOT_HISTORY`, drops the
    /// decoded rows once there are many, and returns the slab's memory once most of it is
    /// free. Returns whether work remains.
    pub fn compact(&mut self, budget: usize) -> bool {
        if *self.decoded.get_mut() > DECODED_KEEP {
            for line in &mut self.cold {
                line.forget();
            }
            *self.decoded.get_mut() = 0;
        }
        let cols = self.cols as usize;
        let n = self.screen_start().saturating_sub(HOT_HISTORY).min(budget);
        if self.cold.capacity() - self.cold.len() < n {
            // Grow by an eighth at a time: the row headers are most of a packed history.
            let room = self.max_history - self.cold.len();
            self.cold
                .reserve_exact(n.max(self.cold.len() / 8).min(room));
        }
        for _ in 0..n {
            let slot = self.lines.pop_front().expect("hot history") as usize;
            let meta = self.meta[slot];
            let cells = &self.cells[slot * cols..slot * cols + meta.len as usize];
            self.cold.push_back(Cold::pack(cells, meta));
            self.free.push(slot as u32);
        }
        if self.slab_mostly_free() {
            self.repack_slab();
        }
        self.needs_compaction()
    }

    /// Moves the slab's lines into a dense slab of just their size.
    fn repack_slab(&mut self) {
        let cols = self.cols as usize;
        let mut cells = Vec::with_capacity(self.lines.len() * cols);
        let mut meta = Vec::with_capacity(self.lines.len());
        for slot in self.lines.iter_mut() {
            let old = *slot as usize;
            cells.extend_from_slice(&self.cells[old * cols..(old + 1) * cols]);
            meta.push(self.meta[old]);
            *slot = (meta.len() - 1) as u32;
        }
        self.cells = cells;
        self.meta = meta;
        self.free = Vec::new();
    }

    /// Brings the newest `n` cold lines back into the slab (a taller screen takes them in).
    fn warm(&mut self, n: usize) {
        let cols = self.cols as usize;
        for _ in 0..n.min(self.cold.len()) {
            let line = self.cold.pop_back().expect("a cold line");
            let slot = self.alloc_slot();
            let mut x = slot as usize * cols;
            line.for_each_cell(|c| {
                self.cells[x] = c;
                x += 1;
            });
            self.meta[slot as usize] = line.meta;
            self.lines.push_front(slot);
        }
    }
}
