//! The window as programs see it: XTWINOPS (title stack, size reports,
//! resizing), the column modes DECCOLM and DECSCPP, in-band size reports
//! (mode 2048) and the color scheme (`CSI ? 996 n`, mode 2031).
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

/// Whether the window is dark or light, for `CSI ? 996 n` and mode 2031.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ColorScheme {
    Dark,
    Light,
}

impl Terminal {
    /// The in-band size report (mode 2048): `CSI 48 ; rows ; cols ; height ; width t`, the
    /// text area in cells and pixels (0 until the cell size is set).
    pub(super) fn report_size(&mut self) {
        let (rows, cols) = (self.rows(), self.cols());
        let (cell_w, cell_h) = self.cell_pixels;
        let (h, w) = (rows as u32 * cell_h as u32, cols as u32 * cell_w as u32);
        self.reply(format_args!("\x1b[48;{rows};{cols};{h};{w}t"));
    }

    /// After the size in cells or pixels changed.
    pub(super) fn size_changed(&mut self) {
        if self.modes.in_band_resize {
            self.report_size();
        }
    }

    /// The scheme the embedder set ([`Terminal::set_color_scheme`]), else the one the
    /// background color suggests.
    pub fn color_scheme(&self) -> ColorScheme {
        self.color_scheme.unwrap_or_else(|| {
            let b = self.palette.background;
            let luma = 299 * b.r as u32 + 587 * b.g as u32 + 114 * b.b as u32;
            if luma < 128_000 {
                ColorScheme::Dark
            } else {
                ColorScheme::Light
            }
        })
    }

    /// Tells the terminal whether the window now looks dark or light (a theme or system
    /// appearance change); programs that enabled mode 2031 hear about it.
    pub fn set_color_scheme(&mut self, scheme: ColorScheme) {
        if self.color_scheme != Some(scheme) {
            self.color_scheme = Some(scheme);
            self.color_scheme_changed();
        }
    }

    /// The user's colors changed: report them under mode 2031.
    pub(super) fn color_scheme_changed(&mut self) {
        if self.modes.color_scheme_updates {
            self.report_color_scheme();
        }
    }

    /// `CSI ? 997 ; 1 n` (dark) or `; 2 n` (light).
    pub(super) fn report_color_scheme(&mut self) {
        let n = match self.color_scheme() {
            ColorScheme::Dark => 1,
            ColorScheme::Light => 2,
        };
        self.reply(format_args!("\x1b[?997;{n}n"));
    }
}
