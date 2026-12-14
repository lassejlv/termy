//! Escape sequences, including VT52 mode.

use super::charset::Charset;
use super::{Event, Progress, Terminal, TerminalOptions};
use crate::grid::LineSize;

impl Terminal {
    pub(super) fn esc(&mut self, intermediates: &[u8], byte: u8) {
        if self.modes.vt52 {
            if intermediates.is_empty() {
                self.vt52_esc(byte);
            }
            return;
        }
        match (intermediates, byte) {
            ([], b'7') => self.save_cursor(),
            ([], b'8') => self.restore_cursor(),
            ([], b'D') => self.index(),
            ([], b'E') => {
                self.index();
                self.carriage_return();
            }
            ([], b'H') => self.tabs.set(self.cursor.x, true),
            ([], b'M') => self.reverse_index(),
            ([], b'6') => self.back_index(),
            ([], b'9') => self.forward_index(),
            ([], b'Z') => self.reply(format_args!("\x1b[?62;4;22c")),
            ([], b'c') => self.full_reset(),
            // S7C1T / S8C1T: replies with 7-bit or 8-bit introducers.
            ([b' '], b'F') => self.modes.c1_8bit = false,
            ([b' '], b'G') => self.modes.c1_8bit = true,
            ([], b'=') => self.modes.app_keypad = true,
            ([], b'>') => self.modes.app_keypad = false,
            ([], b'N') => self.charsets.single_shift(2),
            ([], b'O') => self.charsets.single_shift(3),
            ([], b'n') => self.charsets.invoke(2),
            ([], b'o') => self.charsets.invoke(3),
            ([b'#'], b'3') => self.set_line_size(LineSize::DoubleHeightTop),
            ([b'#'], b'4') => self.set_line_size(LineSize::DoubleHeightBottom),
            ([b'#'], b'5') => self.set_line_size(LineSize::Single),
            ([b'#'], b'6') => self.set_line_size(LineSize::DoubleWidth),
            ([b'#'], b'8') => self.screen_alignment(),
            ([g @ (b'(' | b')' | b'*' | b'+')], set) => {
                self.charsets
                    .designate((g - b'(') as usize, Charset::from_final(set));
            }
            ([g @ (b'-' | b'.' | b'/')], set) => {
                self.charsets
                    .designate((g - b',') as usize, Charset::from_final_96(set));
            }
            _ => {}
        }
    }

    fn vt52_esc(&mut self, byte: u8) {
        match byte {
            b'A' => self.cursor_up(1),
            b'B' => self.cursor_down(1),
            b'C' => self.cursor_forward(1),
            b'D' => self.cursor_back(1),
            b'F' => self.charsets.designate(0, Charset::DecSpecial),
            b'G' => self.charsets.designate(0, Charset::Ascii),
            b'H' => self.goto(0, 0),
            b'I' => self.reverse_index(),
            b'J' => self.erase_display(0, false),
            b'K' => self.erase_line(0, false),
            b'Y' => self.modes.vt52_address = Some(None),
            b'Z' => self.reply(format_args!("\x1b/Z")),
            b'=' => self.modes.app_keypad = true,
            b'>' => self.modes.app_keypad = false,
            b'<' => self.modes.vt52 = false,
            _ => {}
        }
    }

    /// Consumes the row and column characters of VT52 `ESC Y`.
    pub(super) fn vt52_address(&mut self, c: char) {
        let value = (c as u32).saturating_sub(0x20).min(u16::MAX as u32) as u16;
        match self.modes.vt52_address {
            Some(None) => self.modes.vt52_address = Some(Some(value)),
            Some(Some(row)) => {
                // Out-of-range coordinates leave that coordinate unchanged, as on a VT100.
                self.modes.vt52_address = None;
                if row < self.rows() {
                    self.cursor.y = row;
                }
                if value < self.cols() {
                    self.cursor.x = value;
                }
                self.cursor.pending_wrap = false;
                self.fit_cursor();
            }
            None => {}
        }
    }

    /// RIS: back to the initial state, keeping size, options, the cell size and color
    /// scheme the embedder set, and pending output.
    pub(super) fn full_reset(&mut self) {
        let opts = TerminalOptions {
            cols: self.cols(),
            rows: self.rows(),
            scrollback_lines: self.history_lines,
            scrollback_bytes: self.history_bytes,
            cursor_shape: self.default_cursor_shape,
            cursor_blink: self.default_cursor_blink,
            palette: self.default_palette.clone(),
            word_separators: self.word_separators().to_owned(),
            link_budget: self.links.budget(),
            clipboard: self.clipboard,
            security: self.security,
            image_memory_limit: self.graphics.limit(),
            bidi: self.bidi.enabled,
            utf8: self.utf8,
        };
        let output = std::mem::take(&mut self.output);
        let title = std::mem::take(&mut self.title);
        let cwd = self.cwd.take();
        let had_status = !self.status.is_empty();
        let had_progress = self.progress != Progress::default();
        if self.tab_color.is_some() {
            self.events.push(Event::TabColor(None));
        }
        if !self.contexts.is_empty() {
            self.events.push(Event::Contexts);
        }
        if !self.badge.is_empty() {
            self.events.push(Event::Badge(String::new()));
        }
        self.set_logging(false);
        let events = std::mem::take(&mut self.events);
        let pointer = self.pointer_shape();
        let (cell_pixels, color_scheme) = (self.cell_pixels, self.color_scheme);
        let (icon, window, font) = (
            std::mem::take(&mut self.icon),
            self.window,
            self.font.take(),
        );
        // User-defined keys live in the terminal's setup, as on a VT220.
        let udk = std::mem::take(&mut self.udk);
        let regis_reports = self.regis_reports;
        let mut fresh = Terminal::new(opts);
        fresh.content_generation = self.content_generation.wrapping_add(1);
        fresh.graphics.continue_after_reset(&self.graphics);
        *self = fresh;
        self.regis_reports = regis_reports;
        (self.icon, self.window, self.font, self.udk) = (icon, window, font, udk);
        self.output = output;
        self.events = events;
        self.title = title;
        self.cwd = cwd;
        // What the embedder told the terminal about its window.
        (self.cell_pixels, self.color_scheme) = (cell_pixels, color_scheme);
        if had_status {
            self.events.push(Event::ProgramStatus);
        }
        if had_progress {
            self.events.push(Event::Progress(Progress::default()));
        }
        self.pointer_shape_changed(pointer);
    }
}
