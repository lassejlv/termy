//! The window as programs see it: XTWINOPS (title stack, size reports,
//! resizing) and the column modes DECCOLM and DECSCPP.
//!
//! Programs may resize the screen only while DEC private mode 40 allows it,
//! as with xterm's "allow 80/132 columns"; otherwise `reset`, which sends
//! DECCOLM, would shrink every window to 80 columns. An allowed request
//! resizes the screen at once, so the output after it lands at the new size,
//! and `Event::ResizeRequest` asks the embedder to resize the window and the
//! PTY to match.

use super::{Event, Margins, Terminal};
use crate::parser::Params;

/// Largest screen dimension a program may ask for.
const MAX_REQUESTED: u16 = 1000;

impl Terminal {
    /// XTWINOPS.
    pub(super) fn window_op(&mut self, params: &Params) {
        let (rows, cols) = (self.rows(), self.cols());
        let (cell_w, cell_h) = self.cell_pixels;
        // Pixel sizes are answered once the host has told us the cell size.
        let pixels = cell_w > 0 && cell_h > 0;
        match params.get(0).unwrap_or(0) {
            8 => {
                // Omitted or zero dimensions stay as they are.
                let size = |i, current| match params.get(i) {
                    None | Some(0) => current,
                    Some(n) => n.min(MAX_REQUESTED),
                };
                self.request_size(size(2, cols), size(1, rows));
            }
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

    /// DECCOLM: 132 or 80 columns. As on a VT100 the screen is cleared, the
    /// margins reset and the cursor homed, whether or not the width changes.
    pub(super) fn set_column_mode(&mut self, wide: bool) {
        self.request_size(if wide { 132 } else { 80 }, self.rows());
        self.margins = Margins::full(self.cols(), self.rows());
        self.erase_display(2, false);
        self.goto(0, 0);
    }

    /// DECSCPP: 80 (also for 0) or 132 columns.
    pub(super) fn set_columns_per_page(&mut self, cols: u16) {
        match cols {
            0 | 80 => self.request_size(80, self.rows()),
            132 => self.request_size(132, self.rows()),
            _ => {}
        }
    }

    fn request_size(&mut self, cols: u16, rows: u16) {
        if !self.modes.allow_resize || (cols, rows) == (self.cols(), self.rows()) {
            return;
        }
        self.resize(cols, rows);
        self.events.push(Event::ResizeRequest { cols, rows });
    }
}
