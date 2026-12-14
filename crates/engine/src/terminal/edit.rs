//! Scrolling, erasing, and inserting or deleting characters and lines.

use super::{Margins, Terminal};
use crate::cell::Cell;
use crate::cell::CellFlags;
use crate::grid::{LineSize, ShellMarks};
use crate::style::StyleId;

impl Terminal {
    fn full_width(&self) -> bool {
        self.margins.left == 0 && self.margins.right == self.cols() - 1
    }

    /// Scrolls the scroll region up by `n`. With `linefeed`, lines leaving a
    /// full-width region at the top of the screen go to scrollback.
    /// Images in the region scroll with it (IL and DL leave them, as in kitty).
    pub(super) fn scroll_up(&mut self, n: u16, linefeed: bool) {
        let (top, bottom) = (self.margins.top, self.margins.bottom);
        let to_history = self.scroll_region_up(top, n, linefeed);
        self.images_scrolled(top, bottom, -(n.min(bottom - top + 1) as i64), to_history);
    }

    pub(super) fn scroll_down(&mut self, n: u16) {
        let (top, bottom) = (self.margins.top, self.margins.bottom);
        self.scroll_region_down(top, n);
        self.images_scrolled(top, bottom, n.min(bottom - top + 1) as i64, false);
    }

    /// Scrolls rows `top..=bottom margin` within the left/right margins up by `n`; true when
    /// the lines leaving went to scrollback.
    fn scroll_region_up(&mut self, top: u16, n: u16, linefeed: bool) -> bool {
        let blank = self.blank();
        let Margins {
            bottom,
            left,
            right,
            ..
        } = self.margins;
        let mut to_history = false;
        if self.full_width() {
            let pushed = self.grid.scroll_up(top, bottom, n, blank, linefeed);
            if pushed > 0 && self.display_offset > 0 {
                self.display_offset = (self.display_offset + pushed).min(self.grid.history_len());
            }
            to_history = pushed > 0;
        } else {
            let n = n.min(bottom - top + 1);
            let (l, r) = (left as usize, right as usize + 1);
            for y in top..=bottom {
                let mut row = self.grid.row_mut(y);
                row.split_wide(l);
                row.split_wide(r);
            }
            for y in top..bottom + 1 - n {
                self.grid.copy_cells(y + n, y, l, r);
            }
            for y in bottom + 1 - n..=bottom {
                self.grid.row_mut(y).erase(l, r, blank);
            }
        }
        self.mark_scrolled(top, bottom, n as i32);
        to_history
    }

    /// Scrolls rows `top..=bottom margin` within the left/right margins down by `n`.
    fn scroll_region_down(&mut self, top: u16, n: u16) {
        let blank = self.blank();
        let Margins {
            bottom,
            left,
            right,
            ..
        } = self.margins;
        if self.full_width() {
            self.grid.scroll_down(top, bottom, n, blank);
        } else {
            let n = n.min(bottom - top + 1);
            let (l, r) = (left as usize, right as usize + 1);
            for y in top..=bottom {
                let mut row = self.grid.row_mut(y);
                row.split_wide(l);
                row.split_wide(r);
            }
            for y in (top + n..=bottom).rev() {
                self.grid.copy_cells(y - n, y, l, r);
            }
            for y in top..top + n {
                self.grid.row_mut(y).erase(l, r, blank);
            }
        }
        self.mark_scrolled(top, bottom, -(n as i32));
    }

    /// Damage for rows `top..=bottom` moved up by `delta` (down when negative):
    /// nothing more once everything is to be redrawn.
    #[inline(always)]
    fn mark_scrolled(&mut self, top: u16, bottom: u16, delta: i32) {
        if !self.damage.is_all() {
            self.mark_moved(top, bottom, delta);
        }
    }

    /// A scroll hint when the moved rows are whole viewport rows.
    fn mark_moved(&mut self, top: u16, bottom: u16, delta: i32) {
        if self.display_offset == 0 && self.full_width() {
            self.damage.scroll_rows(top, bottom, delta);
        } else if top == 0 && bottom == self.rows() - 1 {
            self.damage.mark_all();
        } else {
            self.mark_rows(top, bottom);
        }
    }

    fn in_margins(&self) -> bool {
        let (x, y, m) = (self.cursor.x, self.cursor.y, self.margins);
        y >= m.top && y <= m.bottom && x >= m.left && x <= m.right
    }

    /// IL.
    pub(super) fn insert_lines(&mut self, n: u16) {
        if self.in_margins() {
            self.scroll_region_down(self.cursor.y, n);
            self.cursor.x = self.margins.left;
            self.fit_cursor();
        }
        self.cursor.pending_wrap = false;
    }

    /// DL.
    pub(super) fn delete_lines(&mut self, n: u16) {
        if self.in_margins() {
            self.scroll_region_up(self.cursor.y, n, false);
            self.cursor.x = self.margins.left;
            self.fit_cursor();
        }
        self.cursor.pending_wrap = false;
    }

    /// ICH.
    pub(super) fn insert_chars(&mut self, n: u16) {
        let x = self.cursor.x;
        if x >= self.margins.left && x <= self.margins.right {
            let blank = self.blank();
            let end = self.margins.right.min(self.line_end(self.cursor.y)) as usize + 1;
            self.grid
                .row_mut(self.cursor.y)
                .insert_blanks(x as usize, n as usize, end, blank);
            self.mark_cells(self.cursor.y, x as usize, end);
        }
        self.cursor.pending_wrap = false;
    }

    /// DCH.
    pub(super) fn delete_chars(&mut self, n: u16) {
        let x = self.cursor.x;
        if x >= self.margins.left && x <= self.margins.right {
            let blank = self.blank();
            let end = self.margins.right.min(self.line_end(self.cursor.y)) as usize + 1;
            self.grid
                .row_mut(self.cursor.y)
                .delete_cells(x as usize, n as usize, end, blank);
            self.mark_cells(self.cursor.y, x as usize, end);
        }
        self.cursor.pending_wrap = false;
    }

    /// ECH.
    pub(super) fn erase_chars(&mut self, n: u16) {
        let blank = self.blank();
        let x = self.cursor.x as usize;
        let end = (x + n as usize).min(self.line_end(self.cursor.y) as usize + 1);
        self.grid.row_mut(self.cursor.y).erase(x, end, blank);
        self.images_covered(self.cursor.y, x, end);
        self.mark_cells(self.cursor.y, x, end);
        self.cursor.pending_wrap = false;
    }

    fn erase_cells(&mut self, y: u16, start: usize, end: usize, blank: Cell, selective: bool) {
        let to_end = end == self.cols() as usize;
        let mut row = self.grid.row_mut(y);
        if selective {
            row.erase_unprotected(start, end, blank);
        } else {
            row.erase(start, end, blank);
        }
        if to_end {
            row.set_wrapped(false);
        }
        self.mark_cells(y, start, end);
        self.images_covered(y, start, end);
    }

    /// Erases whole rows; a plain erase also drops their shell marks.
    fn erase_rows(&mut self, rows: std::ops::Range<u16>, blank: Cell, selective: bool) {
        let cols = self.cols() as usize;
        for y in rows {
            self.erase_cells(y, 0, cols, blank, selective);
            if !selective {
                self.grid.row_mut(y).clear_attrs();
            }
        }
    }

    /// EL (`selective`: DECSEL).
    pub(super) fn erase_line(&mut self, mode: u16, selective: bool) {
        let blank = self.blank();
        let (x, y, cols) = (self.cursor.x as usize, self.cursor.y, self.cols() as usize);
        match mode {
            0 => self.erase_cells(y, x, cols, blank, selective),
            1 => self.erase_cells(y, 0, x + 1, blank, selective),
            2 => self.erase_cells(y, 0, cols, blank, selective),
            _ => {}
        }
        self.cursor.pending_wrap = false;
    }

    /// ED (`selective`: DECSED).
    pub(super) fn erase_display(&mut self, mode: u16, selective: bool) {
        let blank = self.blank();
        let (x, y, cols) = (self.cursor.x as usize, self.cursor.y, self.cols() as usize);
        match mode {
            0 => {
                self.erase_cells(y, x, cols, blank, selective);
                self.erase_rows(y + 1..self.rows(), blank, selective);
            }
            1 => {
                self.erase_rows(0..y, blank, selective);
                self.erase_cells(y, 0, x + 1, blank, selective);
            }
            2 => {
                self.images_erased(false);
                self.erase_rows(0..self.rows(), blank, selective);
            }
            3 => {
                self.images_erased(true);
                let primary = if self.alt_active {
                    &mut self.inactive
                } else {
                    &mut self.grid
                };
                primary.clear_history();
                if !self.alt_active && self.display_offset > 0 {
                    self.display_offset = 0;
                    self.damage.mark_all();
                }
            }
            _ => {}
        }
        self.cursor.pending_wrap = false;
    }

    /// Clears the scrollback and the screen but for the line the cursor is on, which moves to
    /// the top row with the cursor: the clear of iTerm2's and Ghostty's Cmd+K. At a prompt
    /// (OSC 133) the whole prompt stays, from the row it starts on; elsewhere the cursor's
    /// line, wrapped rows included. On the alternate screen only the scrollback goes, so a
    /// full-screen program keeps its screen.
    pub fn clear_keeping_cursor_line(&mut self) {
        self.invalidate_content();
        if !self.alt_active {
            let y = self.cursor.y;
            let start = (0..=y)
                .rev()
                .take_while(|&r| r == y || !self.grid.row(r).marks().contains(ShellMarks::OUTPUT))
                .find(|&r| self.grid.row(r).marks().contains(ShellMarks::PROMPT))
                .filter(|_| self.at_prompt())
                .unwrap_or_else(|| self.first_line_row(y));
            if start > 0 {
                let blank = self.blank();
                let bottom = self.rows() - 1;
                self.grid.scroll_up(0, bottom, start, blank, false);
                self.cursor.y -= start;
            }
            self.clear_selection();
            self.damage.mark_all();
        }
        self.erase_display(3, false);
    }

    /// DECALN: fills the screen with single-width rows of `E`, resets margins and
    /// homes the cursor.
    pub(super) fn screen_alignment(&mut self) {
        let cols = self.cols() as usize;
        let e = Cell::new('E' as u32, StyleId::DEFAULT, CellFlags::EMPTY);
        for y in 0..self.rows() {
            let mut row = self.grid.row_mut(y);
            row.cells_mut(cols).fill(e);
            row.set_wrapped(false);
            row.set_line_size(LineSize::Single);
        }
        self.margins = Margins::full(self.cols(), self.rows());
        self.cursor.x = 0;
        self.cursor.y = 0;
        self.cursor.pending_wrap = false;
        self.damage.mark_all();
    }

    /// Switches to the alternate screen, optionally clearing it.
    pub(super) fn enter_alt_screen(&mut self, clear: bool) {
        let pointer = self.pointer_shape();
        if !self.alt_active {
            self.parked = super::geometry::Parked {
                position: (self.cursor.x, self.cursor.y),
                wrap: self.cursor.pending_wrap,
                saved_on_entry: clear,
                resized: false,
            };
            if self.inactive.rows() == 0 {
                self.inactive = crate::grid::Grid::new(self.cols(), self.rows(), 0);
            }
            std::mem::swap(&mut self.grid, &mut self.inactive);
            self.alt_active = true;
            self.display_offset = 0;
            self.selection.clear();
        }
        if clear {
            for y in 0..self.rows() {
                self.grid.row_mut(y).clear(Cell::BLANK);
            }
            self.graphics.clear_screen(1);
        }
        self.damage.mark_all();
        self.fit_cursor();
        self.pointer_shape_changed(pointer);
    }

    pub(super) fn exit_alt_screen(&mut self, release: bool) {
        let pointer = self.pointer_shape();
        if self.alt_active {
            std::mem::swap(&mut self.grid, &mut self.inactive);
            self.alt_active = false;
            if self.parked.resized {
                (self.cursor.x, self.cursor.y) = self.parked.position;
                self.cursor.pending_wrap = self.parked.wrap;
            }
            if release {
                self.inactive = crate::grid::Grid::unallocated();
                self.graphics.clear_screen(1);
            }
            self.selection.clear();
            self.damage.mark_all();
            self.fit_cursor();
        }
        self.pointer_shape_changed(pointer);
    }
}
