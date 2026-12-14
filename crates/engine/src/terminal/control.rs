//! C0 controls and the cursor motions shared by several control functions.

use super::Terminal;
use super::cursor::PenCell;
use super::event::Event;

impl Terminal {
    #[inline]
    pub(super) fn execute(&mut self, byte: u8) {
        match byte {
            0x07 => self.events.push(Event::Bell),
            0x08 => self.backspace(),
            0x09 => self.tab_forward(1),
            0x0a..=0x0c => {
                self.index();
                if self.modes.newline {
                    self.carriage_return();
                }
            }
            0x0d => self.carriage_return(),
            0x0e => self.charsets.invoke(1),
            0x0f => self.charsets.invoke(0),
            _ => {}
        }
    }

    fn backspace(&mut self) {
        self.cursor_back(1);
    }

    pub(super) fn carriage_return(&mut self) {
        self.cursor.pending_wrap = false;
        self.cursor.x = if self.cursor.x >= self.margins.left {
            self.margins.left
        } else {
            0
        };
        self.fit_cursor();
    }

    /// IND / LF: down one row, scrolling at the bottom margin. Like every vertical motion it ends a
    /// pending wrap (xterm, ghostty, kitty).
    pub(super) fn index(&mut self) {
        self.cursor.pending_wrap = false;
        let y = self.cursor.y;
        if y == self.margins.bottom {
            if self.cursor.x >= self.margins.left && self.cursor.x <= self.margins.right {
                self.scroll_up(1, true);
            }
        } else if y + 1 < self.rows() {
            self.cursor.y += 1;
            self.fit_cursor();
        }
        self.enter_paragraph();
    }

    /// RI: up one row, scrolling down at the top margin; it ends a pending wrap too.
    pub(super) fn reverse_index(&mut self) {
        self.cursor.pending_wrap = false;
        let y = self.cursor.y;
        if y == self.margins.top {
            if self.cursor.x >= self.margins.left && self.cursor.x <= self.margins.right {
                self.scroll_down(1);
            }
        } else if y > 0 {
            self.cursor.y -= 1;
            self.fit_cursor();
        }
    }

    pub(super) fn tab_forward(&mut self, n: u16) {
        let limit = self.right_edge();
        for _ in 0..n {
            self.cursor.x = self.tabs.next(self.cursor.x, limit);
        }
    }

    pub(super) fn tab_back(&mut self, n: u16) {
        let limit = if self.modes.origin {
            self.margins.left
        } else {
            0
        };
        for _ in 0..n {
            self.cursor.x = self.tabs.prev(self.cursor.x, limit);
        }
        self.cursor.pending_wrap = false;
    }

    pub(super) fn cursor_up(&mut self, n: u16) {
        let top = if self.cursor.y >= self.margins.top {
            self.margins.top
        } else {
            0
        };
        self.cursor.y = self.cursor.y.saturating_sub(n).max(top);
        self.cursor.pending_wrap = false;
        self.fit_cursor();
    }

    pub(super) fn cursor_down(&mut self, n: u16) {
        let bottom = if self.cursor.y <= self.margins.bottom {
            self.margins.bottom
        } else {
            self.rows() - 1
        };
        self.cursor.y = self.cursor.y.saturating_add(n).min(bottom);
        self.cursor.pending_wrap = false;
        self.fit_cursor();
    }

    pub(super) fn cursor_forward(&mut self, n: u16) {
        let right = self.right_edge();
        self.cursor.x = self.cursor.x.saturating_add(n).min(right);
        self.cursor.pending_wrap = false;
    }

    pub(super) fn cursor_back(&mut self, n: u16) {
        let left = if self.cursor.x >= self.margins.left {
            self.margins.left
        } else {
            0
        };
        if self.modes.autowrap && (self.modes.reverse_wrap || self.modes.reverse_wrap_extended) {
            self.reverse_wrap_back(n.max(1), left);
            return self.fit_cursor();
        }
        self.cursor.x = self.cursor.x.saturating_sub(n).max(left);
        self.cursor.pending_wrap = false;
    }

    /// BS and CUB under reverse wraparound (45), as xterm: past the left margin the cursor
    /// continues at the right margin of the line above if that line wrapped onto this one.
    /// The extended form (1045) wraps across any line and from the top margin to the bottom.
    fn reverse_wrap_back(&mut self, mut count: u16, left: u16) {
        let extended = self.modes.reverse_wrap_extended;
        let m = self.margins;
        if self.cursor.pending_wrap {
            self.cursor.pending_wrap = false;
            count -= 1;
            if count == 0 {
                return;
            }
        }
        if self.cursor.x == left && !extended && self.cursor.y <= m.top {
            self.cursor.y = m.top;
            return;
        }
        loop {
            let amount = (self.cursor.x - left).min(count);
            count -= amount;
            self.cursor.x -= amount;
            if count == 0 {
                return;
            }
            if self.cursor.y == m.top {
                if !extended {
                    return;
                }
                (self.cursor.x, self.cursor.y) = (m.right, m.bottom);
            } else if self.cursor.y == 0 || !extended && !self.grid.row(self.cursor.y - 1).wrapped()
            {
                return;
            } else {
                (self.cursor.x, self.cursor.y) = (m.right, self.cursor.y - 1);
            }
            count -= 1;
        }
    }

    /// CUP: zero-based `row`/`col`, relative to the margins in origin mode.
    pub(super) fn goto(&mut self, row: u16, col: u16) {
        let (top, bottom, left, right) = if self.modes.origin {
            (
                self.margins.top,
                self.margins.bottom,
                self.margins.left,
                self.margins.right,
            )
        } else {
            (0, self.rows() - 1, 0, self.cols() - 1)
        };
        self.cursor.y = top.saturating_add(row).min(bottom);
        self.cursor.x = left.saturating_add(col).min(right);
        self.cursor.pending_wrap = false;
        self.fit_cursor();
    }

    pub(super) fn goto_row(&mut self, row: u16) {
        let col = if self.modes.origin {
            self.cursor.x.saturating_sub(self.margins.left)
        } else {
            self.cursor.x
        };
        self.goto(row, col);
    }

    pub(super) fn goto_col(&mut self, col: u16) {
        let row = if self.modes.origin {
            self.cursor.y.saturating_sub(self.margins.top)
        } else {
            self.cursor.y
        };
        self.goto(row, col);
    }

    /// DECSC.
    pub(super) fn save_cursor(&mut self) {
        let mut pen = self.cursor.pen;
        pen.id = PenCell::NONE;
        pen.link = 0;
        self.saved[self.alt_active as usize] = super::cursor::SavedCursor {
            x: self.cursor.x,
            y: self.cursor.y,
            pending_wrap: self.cursor.pending_wrap,
            pen,
            origin: self.modes.origin,
            charsets: self.charsets,
        };
    }

    /// DECRC.
    pub(super) fn restore_cursor(&mut self) {
        let saved = self.saved[self.alt_active as usize];
        self.cursor.x = saved.x.min(self.cols() - 1);
        self.cursor.y = saved.y.min(self.rows() - 1);
        self.cursor.pending_wrap = saved.pending_wrap;
        // OSC 8 spans are independent of cursor save/restore.
        self.cursor.pen = super::cursor::Pen {
            link: self.cursor.pen.link,
            ..saved.pen
        };
        self.modes.origin = saved.origin;
        self.charsets = saved.charsets;
        self.fit_cursor();
    }
}
