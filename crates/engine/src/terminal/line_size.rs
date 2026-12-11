//! Double-width and double-height lines (DECDWL, DECDHL, DECSWL): a row
//! attribute renderers scale by. On a double row, printing and the cursor
//! use only its first `cols / 2` columns.

use super::Terminal;
use crate::cell::Cell;
use crate::grid::LineSize;

impl Terminal {
    /// ESC # 3/4/5/6 on the cursor row. A change between single and double
    /// width blanks the right half, which goes off screen, as on a VT100.
    pub(super) fn set_line_size(&mut self, size: LineSize) {
        let y = self.cursor.y;
        let old = self.grid.row(y).line_size();
        if old == size {
            return;
        }
        let (cols, half) = (self.cols() as usize, self.half_width() as usize);
        let mut row = self.grid.row_mut(y);
        if old.is_double() != size.is_double() {
            row.erase(half, cols, Cell::BLANK);
        }
        row.set_line_size(size);
        self.mark_row(y);
        self.double_rows |= size.is_double();
        self.fit_cursor();
    }

    /// Columns of a double row.
    fn half_width(&self) -> u16 {
        (self.cols() / 2).max(1)
    }

    /// Last column of screen row `y`: before the middle on a double row.
    #[inline]
    pub(super) fn line_end(&self, y: u16) -> u16 {
        if self.double_rows && self.grid.row(y).line_size().is_double() {
            self.half_width() - 1
        } else {
            self.cols() - 1
        }
    }

    /// Moves the cursor back inside a double row it landed on.
    #[inline]
    pub(super) fn fit_cursor(&mut self) {
        if self.double_rows {
            let end = self.line_end(self.cursor.y);
            if self.cursor.x > end {
                self.cursor.x = end;
                self.cursor.pending_wrap = false;
            }
        }
    }
}
