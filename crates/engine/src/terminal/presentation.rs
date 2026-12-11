//! Presentation state reports and restores (VT510): DECRQPSR asks for the cursor information
//! (DECCIR) or the tab stops (DECTABSR), and DECRSPS puts either back; DECST8C resets the tab
//! stops; xterm's XTSAVE / XTRESTORE keep DEC private mode values.

use super::Terminal;
use super::charset::Charset;
use crate::parser::Params;
use crate::style::{Attrs, Underline};

/// Most modes XTSAVE keeps.
const MAX_SAVED_MODES: usize = 64;

impl Terminal {
    /// DECRQPSR `CSI Ps $ w`: 1 DECCIR, 2 DECTABSR.
    pub(super) fn report_presentation(&mut self, ps: u16) {
        match ps {
            1 => {
                let report = self.cursor_information();
                self.reply(format_args!("\x1bP1$u{report}\x1b\\"));
            }
            2 => {
                let stops: Vec<String> = (0..self.cols())
                    .filter(|&x| self.tabs.is_set(x))
                    .map(|x| (x + 1).to_string())
                    .collect();
                self.reply(format_args!("\x1bP2$u{}\x1b\\", stops.join("/")));
            }
            _ => {}
        }
    }

    /// `Pr;Pc;Pp;Srend;Satt;Sflag;Pgl;Pgr;Scss;Sdesig`.
    fn cursor_information(&self) -> String {
        let attrs = self.cursor.pen.style.attrs;
        let flag = |on: bool, bit: u8| if on { bit } else { 0 };
        let rend = 0x40
            | flag(attrs.contains(Attrs::BOLD), 1)
            | flag(attrs.underline() != Underline::None, 2)
            | flag(attrs.contains(Attrs::BLINK), 4)
            | flag(attrs.contains(Attrs::INVERSE), 8);
        let att = 0x40 | flag(self.cursor.pen.protected, 1);
        let (gl, shift, sets) = self.charsets.state();
        let sflag = 0x40
            | flag(self.modes.origin, 1)
            | flag(shift == Some(2), 2)
            | flag(shift == Some(3), 4)
            | flag(self.cursor.pending_wrap, 8);
        let css = 0x40 | (0..4).fold(0, |acc, g| acc | flag(sets[g].is_96(), 1 << g));
        let desig: String = sets.iter().map(|s| s.designator()).collect();
        format!(
            "{};{};1;{};{};{};{gl};2;{};{desig}",
            self.cursor.y + 1,
            self.cursor.x + 1,
            rend as char,
            att as char,
            sflag as char,
            css as char,
        )
    }

    /// DECRSPS `DCS 1 $ t` (`tabs` false) or `DCS 2 $ t`: what DECCIR or DECTABSR reported.
    pub(super) fn restore_presentation(&mut self, tabs: bool, data: &[u8]) {
        let Ok(text) = std::str::from_utf8(data) else {
            return;
        };
        if tabs {
            self.tabs.clear_all();
            for stop in text.split('/').filter_map(|s| s.parse::<u16>().ok()) {
                if stop > 0 {
                    self.tabs.set(stop - 1, true);
                }
            }
            return;
        }
        let fields: Vec<&str> = text.split(';').collect();
        let [row, col, _page, rend, att, sflag, gl, _gr, css, desig] = fields[..] else {
            return;
        };
        let byte = |s: &str| {
            s.bytes()
                .next()
                .filter(|b| (0x40..0x80).contains(b))
                .map(|b| b - 0x40)
        };
        let number = |s: &str| s.parse::<u16>().ok();
        let (Some(row), Some(col), Some(rend), Some(att), Some(sflag), Some(gl), Some(css)) = (
            number(row),
            number(col),
            byte(rend),
            byte(att),
            byte(sflag),
            number(gl),
            byte(css),
        ) else {
            return;
        };
        let attrs = &mut self.cursor.pen.style.attrs;
        attrs.set(Attrs::BOLD, rend & 1 != 0);
        attrs.set_underline(if rend & 2 != 0 {
            Underline::Single
        } else {
            Underline::None
        });
        attrs.set(Attrs::BLINK, rend & 4 != 0);
        attrs.set(Attrs::INVERSE, rend & 8 != 0);
        self.cursor.pen.protected = att & 1 != 0;
        self.cursor.pen.id = Default::default();
        self.modes.origin = sflag & 1 != 0;
        let shift = match sflag & 6 {
            2 => Some(2),
            4 => Some(3),
            _ => None,
        };
        let mut sets = [Charset::Ascii; 4];
        let mut finals = desig.bytes().filter(|b| !(0x20..0x30).contains(b));
        for (g, set) in sets.iter_mut().enumerate() {
            if let Some(f) = finals.next() {
                *set = if css & (1 << g) != 0 {
                    Charset::from_final_96(f)
                } else {
                    Charset::from_final(f)
                };
            }
        }
        self.charsets.restore(gl.min(3) as u8, shift, sets);
        let (cols, rows) = (self.cols(), self.rows());
        self.cursor.x = col.clamp(1, cols) - 1;
        self.cursor.y = row.clamp(1, rows) - 1;
        self.fit_cursor();
        let end = self.line_end(self.cursor.y);
        self.cursor.pending_wrap = sflag & 8 != 0 && self.cursor.x == end;
    }

    /// DECST8C `CSI ? 5 W`: tab stops every eight columns.
    pub(super) fn reset_tab_stops(&mut self) {
        self.tabs = super::tabs::TabStops::new(self.cols());
    }

    /// XTSAVE `CSI ? Pm s`: remembers the listed DEC private modes, one value each.
    pub(super) fn save_dec_modes(&mut self, params: &Params) {
        for mode in params.iter().map(|g| g[0] as u16) {
            let value = self.dec_mode_value(mode);
            if !matches!(value, 1 | 2) {
                continue;
            }
            self.saved_modes.retain(|(m, _)| *m != mode);
            if self.saved_modes.len() == MAX_SAVED_MODES {
                self.saved_modes.remove(0);
            }
            self.saved_modes.push((mode, value == 1));
        }
    }

    /// XTRESTORE `CSI ? Pm r`: sets the listed modes to what XTSAVE remembered.
    pub(super) fn restore_dec_modes(&mut self, params: &Params) {
        for mode in params.iter().map(|g| g[0] as u16) {
            if let Some(&(_, on)) = self.saved_modes.iter().find(|(m, _)| *m == mode) {
                self.set_dec_mode(mode, on);
            }
        }
    }
}
