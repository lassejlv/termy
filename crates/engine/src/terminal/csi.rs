//! Control sequence dispatch (CSI).

use super::cursor::PenCell;
use super::{Margins, Terminal};
use crate::parser::Params;

/// Parameter `i`, with 0 or missing read as `default`.
#[inline]
fn arg(params: &Params, i: usize, default: u16) -> u16 {
    match params.get(i) {
        None | Some(0) => default,
        Some(v) => v,
    }
}

impl Terminal {
    pub(super) fn csi(&mut self, params: &Params, intermediates: &[u8], action: u8) {
        if intermediates.is_empty() {
            self.csi_plain(params, action);
        } else {
            self.csi_marked(params, intermediates, action);
        }
    }

    /// Control sequences without intermediates: one jump on the final byte.
    #[inline]
    fn csi_plain(&mut self, params: &Params, action: u8) {
        if action == b'm' {
            return self.sgr(params);
        }
        let n = arg(params, 0, 1);
        let raw = params.get(0).unwrap_or(0);
        match action {
            b'@' => self.insert_chars(n),
            b'A' => self.cursor_up(n),
            b'B' | b'e' => self.cursor_down(n),
            b'C' | b'a' => self.cursor_forward(n),
            b'D' => self.cursor_back(n),
            b'E' => {
                self.cursor_down(n);
                self.carriage_return();
            }
            b'F' => {
                self.cursor_up(n);
                self.carriage_return();
            }
            b'G' | b'`' => self.goto_col(n - 1),
            b'H' | b'f' => self.goto(n - 1, arg(params, 1, 1) - 1),
            b'I' => self.tab_forward(n),
            b'J' => self.erase_display(raw, false),
            b'K' => self.erase_line(raw, false),
            b'L' => self.insert_lines(n),
            b'M' => self.delete_lines(n),
            b'P' => self.delete_chars(n),
            b'S' => self.scroll_up(n, false),
            b'T' if params.len() <= 1 => self.scroll_down(n),
            b'X' => self.erase_chars(n),
            b'Z' => self.tab_back(n),
            b'b' => self.repeat_last(n),
            b'c' if raw == 0 => self.reply(format_args!("\x1b[?62;22c")),
            b'd' => self.goto_row(n - 1),
            b'g' => match raw {
                0 => self.tabs.set(self.cursor.x, false),
                3 => self.tabs.clear_all(),
                _ => {}
            },
            b'h' | b'l' => {
                for p in params.iter() {
                    self.set_ansi_mode(p[0] as u16, action == b'h');
                }
            }
            b'n' => self.device_status(raw),
            b'r' => self.set_top_bottom_margins(n, arg(params, 1, self.rows())),
            b's' if self.modes.left_right_margins => {
                self.set_left_right_margins(n, arg(params, 1, self.cols()));
            }
            b's' => self.save_cursor(),
            b't' => self.window_op(params),
            b'u' => self.restore_cursor(),
            b'x' if raw <= 1 => self.reply(format_args!("\x1b[{};1;1;128;128;1;0x", raw + 2)),

            _ => {}
        }
    }

    /// Private and intermediate forms (`CSI ? ...`, `CSI > ...`, `CSI ... $ p`), rarer.
    #[inline(never)]
    fn csi_marked(&mut self, params: &Params, intermediates: &[u8], action: u8) {
        let n = arg(params, 0, 1);
        let raw = params.get(0).unwrap_or(0);
        match (intermediates, action) {
            ([b'?'], b'J') => self.erase_display(raw, true),
            ([b'?'], b'K') => self.erase_line(raw, true),
            ([b'>'], b'c') if raw == 0 => self.reply(format_args!("\x1b[>1;10;0c")),
            ([b'='], b'c') if raw == 0 => self.reply(format_args!("\x1bP!|00000000\x1b\\")),
            ([b'?'], b'h' | b'l') => {
                for p in params.iter() {
                    self.set_dec_mode(p[0] as u16, action == b'h');
                }
            }
            ([b'?'], b'n') => self.dec_device_status(raw),
            ([b'!'], b'p') => self.soft_reset(),
            ([b'$'], b'p') => self.report_ansi_mode(raw),
            ([b'?', b'$'], b'p') => self.report_dec_mode(raw),
            ([b' '], b'q') => self.set_cursor_style(raw),
            ([b'"'], b'q') => {
                self.cursor.pen.protected = raw == 1;
                self.cursor.pen.id = PenCell::NONE;
            }
            ([b'>'], b'q') if raw == 0 => {
                self.reply(format_args!(
                    "\x1bP>|termy({})\x1b\\",
                    env!("CARGO_PKG_VERSION")
                ));
            }
            ([b'?'], b'u') => {
                let flags = self.kitty[self.alt_active as usize].current();
                self.reply(format_args!("\x1b[?{flags}u"));
            }
            ([b'>'], b'u') => self.kitty[self.alt_active as usize].push(raw as u8),
            ([b'<'], b'u') => self.kitty[self.alt_active as usize].pop(n),
            ([b'='], b'u') => {
                self.kitty[self.alt_active as usize].modify(raw as u8, arg(params, 1, 1))
            }
            _ => {}
        }
    }

    fn device_status(&mut self, request: u16) {
        match request {
            5 => self.reply(format_args!("\x1b[0n")),
            6 => {
                let (row, col) = self.report_position();
                self.reply(format_args!("\x1b[{row};{col}R"));
            }
            _ => {}
        }
    }

    fn dec_device_status(&mut self, request: u16) {
        match request {
            6 => {
                let (row, col) = self.report_position();
                self.reply(format_args!("\x1b[?{row};{col};1R"));
            }
            15 => self.reply(format_args!("\x1b[?13n")),
            25 => self.reply(format_args!("\x1b[?20n")),
            26 => self.reply(format_args!("\x1b[?27;1;0;0n")),
            _ => {}
        }
    }

    /// One-based cursor position, relative to the margins in origin mode.
    fn report_position(&self) -> (u16, u16) {
        let (mut row, mut col) = (self.cursor.y, self.cursor.x);
        if self.modes.origin {
            row = row.saturating_sub(self.margins.top);
            col = col.saturating_sub(self.margins.left);
        }
        (row + 1, col + 1)
    }

    fn set_top_bottom_margins(&mut self, top: u16, bottom: u16) {
        let bottom = bottom.min(self.rows());
        if top < bottom {
            self.margins.top = top - 1;
            self.margins.bottom = bottom - 1;
            self.goto(0, 0);
        }
    }

    fn set_left_right_margins(&mut self, left: u16, right: u16) {
        let right = right.min(self.cols());
        if left < right {
            self.margins.left = left - 1;
            self.margins.right = right - 1;
            self.goto(0, 0);
        }
    }

    /// XTWINOPS: title stack and size report.
    fn window_op(&mut self, params: &Params) {
        let (rows, cols) = (self.rows(), self.cols());
        let (cell_w, cell_h) = self.cell_pixels;
        // Pixel sizes are answered once the host has told us the cell size.
        let pixels = cell_w > 0 && cell_h > 0;
        match params.get(0).unwrap_or(0) {
            14 if pixels => {
                let (h, w) = (rows as u32 * cell_h as u32, cols as u32 * cell_w as u32);
                self.reply(format_args!("\x1b[4;{h};{w}t"));
            }
            16 if pixels => self.reply(format_args!("\x1b[6;{cell_h};{cell_w}t")),
            18 => self.reply(format_args!("\x1b[8;{rows};{cols}t")),
            19 => self.reply(format_args!("\x1b[9;{rows};{cols}t")),
            22 => {
                if self.title_stack.len() == super::MAX_TITLE_STACK {
                    self.title_stack.remove(0);
                }
                self.title_stack.push(self.title.clone());
            }
            23 => {
                if let Some(title) = self.title_stack.pop() {
                    self.set_title(title);
                }
            }
            _ => {}
        }
    }

    /// DECSTR.
    pub(super) fn soft_reset(&mut self) {
        self.modes.soft_reset();
        self.margins = Margins::full(self.cols(), self.rows());
        self.cursor.pen = Default::default();
        self.cursor.pending_wrap = false;
        self.charsets = Default::default();
        self.saved[self.alt_active as usize] = Default::default();
        self.cursor_shape = self.default_cursor_shape;
        self.cursor_blink = self.default_cursor_blink;
    }

    /// DECSCUSR.
    fn set_cursor_style(&mut self, style: u16) {
        use super::CursorShape::*;
        let (shape, blink) = match style {
            0 => (self.default_cursor_shape, self.default_cursor_blink),
            1 => (Block, true),
            2 => (Block, false),
            3 => (Underline, true),
            4 => (Underline, false),
            5 => (Bar, true),
            6 => (Bar, false),
            _ => return,
        };
        self.cursor_shape = shape;
        self.cursor_blink = blink;
    }
}
