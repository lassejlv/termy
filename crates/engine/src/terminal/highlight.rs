//! Mouse highlight tracking (DEC mode 1001, xterm): a button press is reported as in mode
//! 1000; the program answers with XTHIMOUSE, giving where the highlight starts and the rows it
//! may cover; the terminal highlights from there to the mouse until the button is released,
//! then reports the region. Without an answer, or with func 0, the release is reported as in
//! mode 1000 (xterm waits instead, and hangs if the program never answers).

use super::Terminal;
use crate::input::{MouseAction, MouseEncoding, MouseEvent};
use crate::parser::Params;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Highlight {
    /// Screen cells (x, y).
    start: (u16, u16),
    end: (u16, u16),
    /// The rows the end may be on.
    rows: (u16, u16),
}

impl Terminal {
    /// XTHIMOUSE `CSI func ; startx ; starty ; firstrow ; lastrow T`, under mode 1001: a
    /// non-zero func starts the highlight at (startx, starty); its end stays on rows firstrow
    /// to lastrow - 1 (1-based). func 0 aborts.
    pub(super) fn start_highlight(&mut self, params: &Params) {
        if self.modes.mouse_tracking != 1001 {
            return;
        }
        self.end_highlight();
        if params.get(0).unwrap_or(0) == 0 {
            return;
        }
        let (cols, rows) = (self.cols(), self.rows());
        let at = |i: usize, max: u16| params.get(i).unwrap_or(1).clamp(1, max) - 1;
        let start = (at(1, cols), at(2, rows));
        let first = at(3, rows);
        let last = params
            .get(4)
            .unwrap_or(0)
            .saturating_sub(2)
            .clamp(first, rows - 1);
        self.highlight = Some(Highlight {
            start,
            end: start,
            rows: (first, last),
        });
        self.mark_row(start.1);
    }

    /// Hands a mouse event to a running highlight (mode 1001, after XTHIMOUSE): motion moves
    /// its end, a release reports `CSI t` (start and end the same) or `CSI T` (start, end,
    /// mouse) and ends it. Returns whether the event was the highlight's: then don't encode it.
    pub fn mouse_highlight(&mut self, ev: &MouseEvent) -> bool {
        let Some(h) = self.highlight.as_mut() else {
            return false;
        };
        let end = (
            ev.col.min(self.grid.cols() - 1),
            ev.row.clamp(h.rows.0, h.rows.1),
        );
        match ev.action {
            MouseAction::Motion => {
                let old = std::mem::replace(&mut h.end, end);
                let (a, b) = (old.1.min(end.1), old.1.max(end.1));
                for y in a..=b {
                    self.mark_row(y);
                }
                true
            }
            MouseAction::Release => {
                let start = h.start;
                self.end_highlight();
                let mut report = Vec::with_capacity(16);
                if start == end {
                    report.extend_from_slice(b"\x1b[t");
                    self.highlight_coords(&mut report, &[end.0, end.1]);
                } else {
                    report.extend_from_slice(b"\x1b[T");
                    let coords = [start.0, start.1, end.0, end.1, ev.col, ev.row];
                    self.highlight_coords(&mut report, &coords);
                }
                self.reply_bytes(&report);
                true
            }
            MouseAction::Press => {
                self.end_highlight();
                false
            }
        }
    }

    /// The highlighted cells while a highlight runs: its start and end (screen x, y) in
    /// reading order. Draw them like a selection.
    pub fn mouse_highlight_range(&self) -> Option<((u16, u16), (u16, u16))> {
        let h = self.highlight?;
        let (a, b) = ((h.start.1, h.start.0), (h.end.1, h.end.0));
        let (first, last) = if a <= b { (a, b) } else { (b, a) };
        Some(((first.1, first.0), (last.1, last.0)))
    }

    pub(super) fn end_highlight(&mut self) {
        if let Some(h) = self.highlight.take() {
            let (a, b) = (h.start.1.min(h.end.1), h.start.1.max(h.end.1));
            for y in a..=b.min(self.rows() - 1) {
                self.mark_row(y);
            }
        }
    }

    /// 1-based coordinates as X10 bytes (32 + n, at most 255), or UTF-8 under mode 1005.
    fn highlight_coords(&self, out: &mut Vec<u8>, coords: &[u16]) {
        let utf8 = self.input_modes().mouse_encoding == MouseEncoding::Utf8;
        for &c in coords {
            let n = 32 + 1 + c as u32;
            if utf8 {
                let ch = char::from_u32(n.min(2047)).unwrap_or(' ');
                out.extend_from_slice(ch.encode_utf8(&mut [0; 4]).as_bytes());
            } else {
                out.push(n.min(255) as u8);
            }
        }
    }
}

crate::snapshot::record!(Highlight { start, end, rows }, |v| v.rows.0 <= v.rows.1
    && v.rows.1 < Terminal::MAX_SIZE);
