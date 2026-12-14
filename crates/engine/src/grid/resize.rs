//! Resizing. Rows move between the screen and scrollback when the height
//! changes; with reflow, soft-wrapped lines are rewrapped to the new width.

use super::{Grid, RowMeta, RowView};
use crate::cell::{Cell, CellFlags};

impl Grid {
    /// Resizes to `cols` x `rows`, keeping the cursor (`(x, y)` on screen) and `anchors`
    /// (absolute line, column) on their content.
    ///
    /// Shrinking the height first drops blank rows below the cursor, then moves
    /// rows from the top into scrollback; growing pulls rows back from scrollback,
    /// then adds blank rows. With `reflow`, soft-wrapped lines are rewrapped to the
    /// new width; otherwise rows are cut or padded. A width change renumbers
    /// lines from the same first line number.
    pub fn resize(
        &mut self,
        cols: u16,
        rows: u16,
        cursor: &mut (u16, u16),
        reflow: bool,
        anchors: &mut [(i64, u16)],
    ) {
        // Avoid a temporary slab with both the old height and the new width.
        if usize::from(cols) * usize::from(self.rows) > crate::Terminal::MAX_CELLS {
            self.set_rows(rows, cursor);
        }
        if cols != self.cols {
            let first_line = self.first_line;
            *self = if reflow {
                self.rewrapped(cols, cursor, anchors)
            } else {
                self.cut(cols, cursor)
            };
            self.first_line = first_line;
        }
        self.set_rows(rows, cursor);
    }

    fn set_rows(&mut self, rows: u16, cursor: &mut (u16, u16)) {
        if rows < self.rows {
            let mut excess = self.rows - rows;
            while excess > 0 && self.rows - 1 > cursor.1 && self.row(self.rows - 1).is_blank() {
                self.pop_bottom();
                excess -= 1;
            }
            let from_top = excess.min(cursor.1);
            self.rows -= from_top;
            cursor.1 -= from_top;
            for _ in from_top..excess {
                self.pop_bottom();
            }
            while self.history_len() > self.max_history {
                if self.cold.pop_front().is_none() {
                    let slot = self.lines.pop_front().expect("history is not empty");
                    self.free.push(slot);
                }
                self.first_line += 1;
            }
        } else {
            let extra = rows - self.rows;
            let pulled = self.history_len().min(extra as usize) as u16;
            self.warm((pulled as usize).saturating_sub(self.screen_start()));
            self.rows += pulled;
            cursor.1 += pulled;
            for _ in pulled..extra {
                let slot = self.alloc_slot();
                self.lines.push_back(slot);
                self.rows += 1;
            }
        }
    }

    fn pop_bottom(&mut self) {
        let slot = self.lines.pop_back().expect("screen is not empty");
        self.free.push(slot);
        self.rows -= 1;
    }

    /// Copy with every row cut or padded to `cols`.
    fn cut(&self, cols: u16, cursor: &mut (u16, u16)) -> Grid {
        let mut out = Grid::empty(cols, self.rows, self.max_history);
        let mut scratch = Vec::new();
        for index in 0..self.total_lines() {
            let row = self.line_in(index, &mut scratch);
            let n = row.cells().len().min(cols as usize);
            let slot = out.alloc_slot();
            let mut dst = out.slot_mut(slot);
            let cells = dst.cells_mut(n);
            cells.copy_from_slice(&row.cells()[..n]);
            if let Some(last) = cells.last_mut()
                && last.flags().contains(CellFlags::WIDE)
                && n == cols as usize
            {
                *last = Cell::new(0, last.style(), CellFlags::EMPTY);
            }
            dst.set_wrapped(row.wrapped());
            dst.copy_attrs(row.meta());
            out.lines.push_back(slot);
        }
        cursor.0 = cursor.0.min(cols - 1);
        out
    }

    /// Copy with soft-wrapped lines rewrapped to `cols`, keeping the current height.
    fn rewrapped(&self, cols: u16, cursor: &mut (u16, u16), anchors: &mut [(i64, u16)]) -> Grid {
        let history = self.history_len();
        let cursor_line = history + cursor.1 as usize;
        let mut end = self.total_lines();
        while end > cursor_line + 1 && self.line(end - 1).is_blank() {
            end -= 1;
        }

        let mut out = Rewrap::new(cols, self.rows, self.max_history);
        let mut new_cursor = None;
        let mut old_top = 0;
        // Anchors by old line index, and where they land in the rewrapped lines.
        let first_line = self.first_line as i64;
        let mut order: Vec<usize> = (0..anchors.len()).collect();
        order.sort_by_key(|&i| anchors[i].0);
        let mut landed: Vec<Option<(i64, usize)>> = vec![None; anchors.len()];
        let mut next_anchor = order.partition_point(|&i| anchors[i].0 < first_line);
        let mut scratch = Vec::new();
        for index in 0..end {
            let row = self.line_in(index, &mut scratch);
            if index == history {
                old_top = out.next_line();
            }
            out.carry_attrs(row.meta());
            let wrapped = row.wrapped() && index + 1 < end;
            let mut count = if wrapped {
                self.cols as usize
            } else {
                content_len(row)
            };
            let at_cursor = index == cursor_line;
            if at_cursor {
                count = count.max(cursor.0 as usize + 1);
            }
            let line_anchors = next_anchor
                ..next_anchor
                    + order[next_anchor..]
                        .partition_point(|&i| anchors[i].0 - first_line <= index as i64);
            next_anchor = line_anchors.end;
            for x in 0..count {
                let cell = row.cell(x as u16);
                let pos = if cell.flags().contains(CellFlags::WRAP_SPACER) {
                    out.next_pos()
                } else {
                    out.push(cell)
                };
                if at_cursor && x == cursor.0 as usize {
                    new_cursor = Some(pos);
                    out.stop = pos.0 + self.rows as usize;
                }
                for &a in &order[line_anchors.clone()] {
                    if anchors[a].1 as usize == x {
                        landed[a] = Some((pos.0 as i64, pos.1));
                    }
                }
            }
            for &a in &order[line_anchors] {
                let x = anchors[a].1 as usize;
                if x >= count {
                    let (line, col) = out.next_pos();
                    landed[a] = Some((line as i64, (col + x - count).min(cols as usize - 1)));
                }
            }
            if !wrapped {
                out.end_line();
            }
        }

        let (cursor_line, cursor_col) = new_cursor.expect("cursor line was rewrapped");
        let rows = self.rows as usize;
        let top = old_top.max(out.total.saturating_sub(rows)).min(cursor_line);
        let first = top.saturating_sub(self.max_history);
        while out.total < top + rows {
            out.new_line();
        }
        let mut kept = out.grid;
        // After the cursor's last possible screen row, only a scratch row remains.
        if out.total > out.stop {
            let slot = kept.lines.pop_back().expect("scratch row");
            kept.free.push(slot);
        }
        debug_assert_eq!(kept.lines.len(), top + rows - first);
        let old_cursor_line = (history + cursor.1 as usize) as i64;
        for (anchor, landed) in anchors.iter_mut().zip(landed) {
            let old = anchor.0 - first_line;
            let (index, col) = match landed {
                Some(at) => at,
                // Above the oldest line: they keep their distance from it.
                None if old < 0 => (old, anchor.1 as usize),
                // Blank lines below the cursor: they keep their distance from it.
                None => (
                    cursor_line as i64 + old - old_cursor_line,
                    anchor.1 as usize,
                ),
            };
            *anchor = (
                first_line + index - first as i64,
                col.min(cols as usize - 1) as u16,
            );
        }
        *cursor = (
            cursor_col.min(cols as usize - 1) as u16,
            (cursor_line - top) as u16,
        );
        kept
    }
}

/// Length of `row` without trailing blank cells.
fn content_len(row: RowView<'_>) -> usize {
    let cells = row.cells();
    cells
        .iter()
        .rposition(|c| *c != Cell::BLANK)
        .map_or(0, |i| i + 1)
}

/// Writes cells into new rows of a given width, wrapping as it goes.
struct Rewrap {
    grid: Grid,
    /// Logical output count, including discarded rows. Anchors use these indices.
    total: usize,
    /// Exclusive upper bound once the cursor has landed.
    stop: usize,
    col: usize,
    /// A line is open and accepts more cells.
    open: bool,
    /// Shell marks and line size of an old row for the line its first cell starts.
    attrs: Option<RowMeta>,
}

impl Rewrap {
    fn new(cols: u16, rows: u16, history: usize) -> Self {
        Rewrap {
            grid: Grid::empty(cols, rows, history),
            total: 0,
            stop: usize::MAX,
            col: 0,
            open: false,
            attrs: None,
        }
    }

    fn cols(&self) -> usize {
        self.grid.cols as usize
    }

    fn new_line(&mut self) {
        // Recycle old history as we go. Never evict the cursor for lines
        // below it: keep counting those but reuse a single scratch slot.
        if self.total > self.stop {
            let slot = self.grid.lines.pop_back().expect("scratch row");
            self.grid.free.push(slot);
        } else if self.total < self.stop
            && self.grid.lines.len()
                == self
                    .grid
                    .max_history
                    .saturating_add(self.grid.rows as usize)
        {
            let slot = self.grid.lines.pop_front().expect("full grid");
            self.grid.free.push(slot);
        }
        self.total += 1;
        let slot = self.grid.alloc_slot();
        self.grid.lines.push_back(slot);
        self.col = 0;
        self.open = true;
        if let Some(meta) = self.attrs.take() {
            self.current().copy_attrs(meta);
        }
    }

    /// Puts the shell marks and line size of an old row on the line where its
    /// first cell lands.
    fn carry_attrs(&mut self, meta: RowMeta) {
        if !meta.has_attrs() {
            return;
        }
        if self.open && self.col < self.cols() {
            self.current().copy_attrs(meta);
        } else {
            self.attrs = Some(meta);
        }
    }

    fn current(&mut self) -> super::RowMut<'_> {
        let slot = *self.grid.lines.back().expect("a line is open");
        self.grid.slot_mut(slot)
    }

    /// Index of the line the next cell lands on.
    fn next_line(&self) -> usize {
        if self.open && self.col < self.cols() {
            self.total - 1
        } else {
            self.total
        }
    }

    /// Position the next narrow cell lands on.
    fn next_pos(&self) -> (usize, usize) {
        if self.open && self.col < self.cols() {
            (self.total - 1, self.col)
        } else {
            (self.total, 0)
        }
    }

    fn push(&mut self, cell: Cell) -> (usize, usize) {
        let mut cell = cell;
        if self.cols() < 2
            && cell
                .flags()
                .intersects(CellFlags::WIDE.union(CellFlags::WIDE_SPACER))
        {
            cell = Cell::new(0, cell.style(), CellFlags::EMPTY);
        }
        let width = if cell.flags().contains(CellFlags::WIDE) {
            2
        } else {
            1
        };
        if !self.open {
            self.new_line();
        } else if self.col + width > self.cols() {
            let (col, cols) = (self.col, self.cols());
            let mut row = self.current();
            if col < cols {
                row.cells_mut(col + 1)[col] =
                    Cell::new(0, crate::style::StyleId::DEFAULT, CellFlags::WRAP_SPACER);
            }
            row.set_wrapped(true);
            self.new_line();
        }
        let col = self.col;
        self.current().cells_mut(col + 1)[col] = cell;
        self.col += 1;
        (self.total - 1, col)
    }

    fn end_line(&mut self) {
        if !self.open {
            self.new_line();
        }
        self.open = false;
    }
}
