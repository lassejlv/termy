//! Screen and scrollback storage.
//!
//! Every line (scrollback first, oldest at the front, then the screen rows)
//! lives in a slot of one cell slab; a ring of slot indices orders them.
//! Scrolling the whole screen moves one slot index, a region scroll rotates
//! the slot indices of the region, and no cell is copied either way.

mod resize;
mod row;

pub use row::RowView;
pub use row::{LineSize, ShellMarks};
pub(crate) use row::{RowMeta, RowMut};

use std::collections::VecDeque;
use std::ops::Range;

use crate::cell::Cell;

pub(crate) struct Grid {
    cols: u16,
    rows: u16,
    max_history: usize,
    /// Slot of every line: history first, then `rows` screen rows.
    lines: VecDeque<u32>,
    /// `cols` cells per slot.
    cells: Vec<Cell>,
    meta: Vec<RowMeta>,
    free: Vec<u32>,
    /// Absolute number of `lines[0]`: how many lines have left the front of
    /// scrollback, so line numbers stay stable while history is evicted.
    first_line: u64,
}

impl Grid {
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
        self.lines.len() - self.rows as usize
    }

    pub fn max_history(&self) -> usize {
        self.max_history
    }

    pub fn total_lines(&self) -> usize {
        self.lines.len()
    }

    /// Absolute number of the oldest line (see `Grid::first_line`).
    pub fn first_line(&self) -> u64 {
        self.first_line
    }

    /// Line `index` counting from the oldest scrollback line.
    pub fn line(&self, index: usize) -> RowView<'_> {
        let slot = self.lines[index] as usize;
        let cols = self.cols as usize;
        RowView::new(&self.cells[slot * cols..(slot + 1) * cols], self.meta[slot])
    }

    /// Screen row `y`.
    #[inline]
    pub fn row(&self, y: u16) -> RowView<'_> {
        self.line(self.history_len() + y as usize)
    }

    #[inline]
    pub fn row_mut(&mut self, y: u16) -> RowMut<'_> {
        let slot = self.lines[self.history_len() + y as usize];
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
                let slot = if self.history_len() >= self.max_history {
                    self.first_line += 1;
                    self.lines.pop_front().expect("history is not empty")
                } else {
                    self.alloc_slot()
                };
                self.reset_slot(slot, blank);
                self.insert_line(self.history_len() + bottom as usize + 1, slot);
            }
            return n;
        }
        for _ in 0..n {
            let h = self.history_len();
            let slot = self.lines.remove(h + top as usize).expect("row in range");
            self.reset_slot(slot, blank);
            self.insert_line(h + bottom as usize, slot);
        }
        0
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
            let h = self.history_len();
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
        let h = self.history_len();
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
        self.for_each_cell_in(0..self.lines.len(), f);
    }

    /// Every initialized cell of lines `lines` (indices, oldest first).
    pub fn for_each_cell_in(&self, lines: Range<usize>, mut f: impl FnMut(&Cell)) {
        let cols = self.cols as usize;
        for &slot in self.lines.range(lines) {
            let slot = slot as usize;
            let len = self.meta[slot].len as usize;
            self.cells[slot * cols..slot * cols + len]
                .iter()
                .for_each(&mut f);
        }
    }

    /// Changes every initialized cell of lines `lines` in place.
    pub fn map_cells_in(&mut self, lines: Range<usize>, mut f: impl FnMut(&mut Cell)) {
        let cols = self.cols as usize;
        for &slot in self.lines.range(lines) {
            let slot = slot as usize;
            let len = self.meta[slot].len as usize;
            self.cells[slot * cols..slot * cols + len]
                .iter_mut()
                .for_each(&mut f);
        }
    }
}
