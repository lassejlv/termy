//! Inline images on the screen: kitty graphics commands and sixel images applied to the terminal
//! (replies, cursor movement and scrolling after an image, damage), the hooks that keep
//! placements with their text, and the render API.

use super::Event;
use super::Terminal;
use crate::image::{
    CellSize, Effect, FileArgs, ImageId, ImagePlacement, ImageView, ScreenInfo, Viewport,
    placeholder,
};
use crate::parser::Params;
use crate::style::Color;

/// Cell size assumed until the host calls `set_cell_pixel_size`.
const DEFAULT_CELL: (u16, u16) = (10, 20);

pub(super) fn size_from_pixels(pixels: (u16, u16)) -> CellSize {
    let (w, h) = match pixels {
        (0, _) | (_, 0) => DEFAULT_CELL,
        size => size,
    };
    CellSize {
        width: w as u32,
        height: h as u32,
    }
}

/// The id a placeholder color encodes: an indexed color's index or an RGB color's 24 bits.
fn color_id(c: Color) -> u32 {
    match c {
        Color::Default => 0,
        Color::Indexed(i) => i as u32,
        Color::Rgb(r, g, b) => (r as u32) << 16 | (g as u32) << 8 | b as u32,
    }
}

impl Terminal {
    pub(super) fn cell_size(&self) -> CellSize {
        size_from_pixels(self.cell_pixels)
    }

    pub(super) fn screen_index(&self) -> usize {
        self.alt_active as usize
    }

    /// Absolute line of screen row 0.
    pub(super) fn screen_top(&self) -> i64 {
        (self.grid.first_line() + self.grid.history_len() as u64) as i64
    }

    fn screen_info(&self) -> ScreenInfo {
        let top = self.screen_top();
        ScreenInfo {
            index: self.screen_index(),
            top,
            // Kitty's cursor sits one past the last column while a wrap is pending.
            cursor_x: self.cursor.x + self.cursor.pending_wrap as u16,
            cursor_line: top + self.cursor.y as i64,
            cell: self.cell_size(),
        }
    }

    /// An APC string: kitty graphics commands start with `G`.
    pub(super) fn apc(&mut self, data: &[u8]) {
        if data.first() == Some(&b'G') {
            let params = data[1..].split(|&b| b == b';').next().unwrap_or_default();
            if params
                .split(|&b| b == b',')
                .any(|pair| matches!(pair, b"t=f" | b"t=t" | b"t=s"))
            {
                if self.events.mirrored {
                    return;
                }
                self.events.image_file = true;
            }
            let info = self.screen_info();
            let effect = self.graphics.kitty(data, &info);
            self.apply_image_effect(effect);
        }
    }

    /// OSC 1337 `File=`, `MultipartFile=`, `FilePart=` and `FileEnd`: iTerm2's inline images
    /// and file downloads.
    pub(super) fn iterm_file(&mut self, command: &[u8], value: &[u8]) {
        match command {
            b"File" => {
                let colon = value.iter().position(|&b| b == b':').unwrap_or(value.len());
                let args = FileArgs::parse(&value[..colon]);
                if let Some(data) = crate::base64::decode(value.get(colon + 1..).unwrap_or(&[])) {
                    self.iterm_show(args, data);
                }
            }
            b"MultipartFile" => self.graphics.iterm_begin(FileArgs::parse(value)),
            b"FilePart" => self.graphics.iterm_part(value),
            _ => {
                if let Some(upload) = self.graphics.iterm_end() {
                    self.iterm_show(upload.args, upload.data);
                }
            }
        }
    }

    /// An inline image at the cursor, which then ends right of its last row (iTerm2), or a
    /// download for the embedder.
    fn iterm_show(&mut self, args: FileArgs, data: Vec<u8>) {
        if !args.inline {
            let name = args.name;
            self.events.push(Event::FileDownload { name, data });
            return;
        }
        let info = self.screen_info();
        let session = (self.cols(), self.rows());
        let effect = self.graphics.decode_inline(args, data, &info, session);
        self.apply_image_effect(effect);
    }

    pub(crate) fn commit_upload(&mut self, decoded: crate::image::Decoded) {
        let info = self.screen_info();
        let size = (self.cols(), self.rows());
        let batch = decoded.is_batch();
        if batch && !self.holding_sync() {
            return;
        }
        let effect = self.graphics.commit(decoded, &info, size);
        if batch {
            self.complete_batch();
        } else {
            self.apply_image_effect(effect);
        }
    }

    fn apply_image_effect(&mut self, effect: Effect) {
        if let Some(reply) = effect.reply {
            self.reply_bytes(&reply);
        }
        // Like kitty, a placement that moves the cursor nowhere (an empty one) leaves it alone,
        // even below the scroll region.
        if let Some((cols, rows)) = effect.cursor_move
            && (cols > 0 || rows > 1)
        {
            let x = self.cursor.x as u64 + cols as u64;
            let y = self.cursor.y as u64 + rows.saturating_sub(1) as u64;
            self.cursor_after_image(x, y);
        }
        if effect.changed {
            self.damage.mark_all();
        }
    }

    /// Kitty's cursor placement after an image: past the right edge wraps to the next row, past
    /// the bottom margin scrolls, then the cursor is kept inside the screen (inside the margins
    /// under origin mode, if it landed in them).
    fn cursor_after_image(&mut self, mut x: u64, mut y: u64) {
        let (top, bottom) = (self.margins.top as u64, self.margins.bottom as u64);
        let in_margins = self.modes.origin && (top..=bottom).contains(&y);
        if x >= self.cols() as u64 {
            x = 0;
            y += 1;
        }
        // Kitty scrolls line by line, so every line goes to scrollback and placements move as
        // far as the cursor did, even past the height of the region.
        let mut over = y.saturating_sub(bottom);
        while over > 0 {
            let n = over.min(bottom - top + 1);
            self.scroll_up(n as u16, true);
            over -= n;
        }
        y = if in_margins {
            y.clamp(top, bottom)
        } else {
            y.min(self.rows() as u64 - 1)
        };
        self.cursor.x = x.min(self.cols() as u64 - 1) as u16;
        self.cursor.y = y as u16;
        self.cursor.pending_wrap = false;
        self.fit_cursor();
    }

    /// `DCS P1 ; P2 ; P3 q`: a sixel image starts at the cursor, or at the top-left corner when
    /// DECSDM (80) is set.
    pub(super) fn sixel_start(&mut self, p2: u16) {
        let top = self.screen_top();
        let (line, col) = if self.modes.sixel_display {
            (top, 0)
        } else {
            (top + self.cursor.y as i64, self.cursor.x)
        };
        self.graphics.sixel_start(p2, line, col);
    }

    /// The sixel image is complete. As in xterm the cursor goes to the image's last row at its
    /// first column (8452: just right of the image), scrolling the image up as needed; DECSDM
    /// leaves it alone.
    pub(super) fn sixel_finish(&mut self) {
        let cell = self.cell_size();
        let Some((cols, rows)) = self.graphics.sixel_finish(self.screen_index(), cell) else {
            return;
        };
        self.damage.mark_all();
        if self.modes.sixel_display {
            return;
        }
        let mut y = self.cursor.y as u64 + rows.max(1) as u64 - 1;
        let mut x = self.cursor.x as u64;
        if self.modes.sixel_right {
            x += cols as u64;
            if x > self.margins.right as u64 {
                x = self.margins.left as u64;
                y += 1;
            }
        }
        self.cursor_after_image(x, y);
    }

    /// Placements follow text that scrolled within the screen; lines that went to scrollback keep
    /// their numbers. As in kitty, a placement goes once it is wholly past the scrollback's
    /// capacity (the alternate screen has none), whether or not those lines still exist.
    #[inline]
    pub(super) fn images_scrolled(&mut self, top: u16, bottom: u16, delta: i64, to_history: bool) {
        if !self.graphics.is_empty(self.screen_index()) {
            self.scroll_images(top, bottom, delta, to_history);
        }
    }

    #[inline(never)]
    fn scroll_images(&mut self, top: u16, bottom: u16, delta: i64, to_history: bool) {
        let screen = self.screen_index();
        let base = self.screen_top();
        let limit = base - self.grid.max_history() as i64;
        if top == 0 && bottom == self.rows() - 1 {
            if to_history {
                self.graphics.drop_lines_before(screen, limit);
            } else {
                self.graphics.scroll_all(screen, delta, base, limit);
            }
        } else {
            // Kitty scrolls placements with the region only when they lie wholly inside it,
            // in screen rows, even when the lines leaving it went to scrollback.
            let old_base = if to_history { base + delta } else { base };
            let cell = self.cell_size();
            self.graphics
                .scroll_region(screen, (old_base, base), (top, bottom), delta, cell);
            self.graphics.drop_lines_before(screen, limit);
        }
        self.damage.mark_all();
    }

    /// Text or an erasure covered columns `x0..x1` of row `y`: sixel images under them lose
    /// those pixels, as in xterm.
    #[inline]
    pub(super) fn images_covered(&mut self, y: u16, x0: usize, x1: usize) {
        if self.graphics.has_sixels(self.screen_index()) {
            self.paint_over_sixels(y, x0, x1);
        }
    }

    #[cold]
    #[inline(never)]
    fn paint_over_sixels(&mut self, y: u16, x0: usize, x1: usize) {
        let (line, cell) = (self.screen_top() + y as i64, self.cell_size());
        self.graphics
            .erase_cells(self.screen_index(), line, x0 as u16, x1 as u16, cell);
        self.damage.mark_all();
    }

    /// ED 2 and 3 clear the images on the screen (and in scrollback for 3), as kitty does.
    pub(super) fn images_erased(&mut self, all: bool) {
        let info = self.screen_info();
        let before = self.graphics.generation();
        self.graphics.erase_display(&info, all);
        if self.graphics.generation() != before {
            self.damage.mark_all();
        }
    }

    /// XTSMGRAPHICS (`CSI ? Pi ; Pa ; Pv S`): color registers and the largest sixel image.
    pub(super) fn graphics_attributes(&mut self, params: &Params) {
        let item = params.get(0).unwrap_or(0);
        let action = params.get(1).unwrap_or(0);
        let max = crate::image::MAX_SIDE;
        match (item, action) {
            (1, 1..=4) => self.reply(format_args!("\x1b[?1;0;1024S")),
            (2, 1..=3) => {
                let cell = self.cell_size();
                let w = (self.cols() as u32 * cell.width).min(max);
                let h = (self.rows() as u32 * cell.height).min(max);
                self.reply(format_args!("\x1b[?2;0;{w};{h}S"));
            }
            (2, 4) => self.reply(format_args!("\x1b[?2;0;{max};{max}S")),
            (1 | 2, _) => self.reply(format_args!("\x1b[?{item};2;0S")),
            _ => self.reply(format_args!("\x1b[?{item};1;0S")),
        }
    }

    /// Placeholder runs on the viewport's rows, when the screen has virtual placements.
    pub(super) fn placeholder_runs(
        &self,
        view: &Viewport,
        limit: usize,
    ) -> Vec<(u16, placeholder::Run)> {
        let mut out = Vec::new();
        if limit == 0 || !self.graphics.wants_placeholders(self.screen_index()) {
            return out;
        }
        let mut runs = Vec::new();
        let mut scratch = Vec::new();
        let start = (view.top as u64 - self.grid.first_line()) as usize;
        for y in (0..view.rows).rev() {
            let row = self.grid.line_in(start + y as usize, &mut scratch);
            let cells = row.cells().iter().map(|cell| {
                let (first, rest) = match self.grapheme(cell) {
                    Some(text) => {
                        let mut chars = text.chars();
                        (chars.next(), chars.as_str())
                    }
                    None => (cell.char(), ""),
                };
                if first != Some(placeholder::PLACEHOLDER) {
                    return placeholder::Cell::default();
                }
                let style = self.style(cell.style());
                let mut rest = rest.chars();
                let mut next = || rest.next().map_or(0, placeholder::rowcolumn);
                placeholder::Cell {
                    placeholder: true,
                    id_low: color_id(style.fg),
                    placement: color_id(style.underline_color),
                    row: next(),
                    col: next(),
                    high: next(),
                }
            });
            runs.clear();
            placeholder::runs(cells, &mut runs);
            out.extend(runs.iter().rev().take(limit - out.len()).map(|&r| (y, r)));
            if out.len() == limit {
                break;
            }
        }
        out.reverse();
        out
    }

    fn viewport(&self) -> Viewport {
        Viewport {
            screen: self.screen_index(),
            top: self.screen_top() - self.display_offset as i64,
            rows: self.rows(),
            cell: self.cell_size(),
        }
    }

    /// The image placements visible in the viewport, in draw order (lowest z first), into `out`.
    pub fn image_placements(&self, out: &mut Vec<ImagePlacement>) {
        if let Some(display) = &self.display {
            display.visible(self, out);
            return;
        }
        let view = self.viewport();
        let runs = self.placeholder_runs(&view, usize::MAX);
        self.graphics.visible(&view, &runs, out);
    }

    /// The pixels of an image a placement shows.
    pub fn image(&self, id: ImageId) -> Option<ImageView<'_>> {
        if let Some(display) = &self.display {
            return display.image(id);
        }
        self.graphics.image(id)
    }

    /// Images held, every screen counted.
    pub fn image_count(&self) -> usize {
        if let Some(display) = &self.display {
            return display.len();
        }
        self.graphics.image_count()
    }

    /// Changes whenever images or placements change (including animation frames); renderers can
    /// skip image work while it stays the same.
    pub fn images_generation(&self) -> u64 {
        if let Some(display) = &self.display {
            return display.generation;
        }
        self.graphics.generation()
    }

    /// Advances the animations of images visible in the viewport to `now_ms` (any monotonic
    /// millisecond clock). Returns the milliseconds until the next frame is due, or `None` when
    /// nothing visible animates: the host only needs to wake (and call this again) then.
    pub fn animate_images(&mut self, now_ms: u64) -> Option<u64> {
        let view = self.viewport();
        let runs = self.placeholder_runs(&view, usize::MAX);
        let shown = self.graphics.shown(&view, &runs);
        let before = self.graphics.generation();
        let next = self
            .graphics
            .animate(now_ms, |id| shown.binary_search(&id).is_ok());
        if self.graphics.generation() != before {
            self.damage.mark_all();
        }
        next
    }
}

#[cfg(test)]
mod tests {
    use crate::{Terminal, TerminalOptions};

    #[test]
    fn upload_handoff_commits_before_later_text_and_keeps_sync_atomic() {
        let chunks = "\x1b_Ga=T,f=24,s=2,v=1,i=1,m=1;/wAA\x1b\\\x1b_Gm=0;AP8A\x1b\\";
        let inline = "\x1b]1337;File=inline=1:R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==\x07";
        for (start, end, expected) in [("", "", 2), ("\x1b[?2026h", "\x1b[?2026l", 1)] {
            let input = format!("old{start}\rnew{chunks}{inline}END{end}\x1b[6n");
            let mut reference = Terminal::new(TerminalOptions::default());
            reference.feed(input.as_bytes());
            assert_eq!(reference.image_count(), 2);
            for size in [1, 9, input.len()] {
                let mut t = Terminal::new(TerminalOptions::default());
                let mut jobs = 0;
                for chunk in input.as_bytes().chunks(size) {
                    let mut rest = chunk;
                    while !rest.is_empty() {
                        let (n, job) = t.feed_part(rest, true);
                        assert!(n > 0);
                        rest = &rest[n..];
                        if let Some(job) = job {
                            jobs += 1;
                            let prepared = job.prepare();
                            if !start.is_empty() {
                                assert_eq!(t.text(), "old");
                                assert_eq!(t.image_count(), 0);
                                assert!(t.synchronized_output());
                            }
                            t.commit_upload(prepared);
                        }
                    }
                }
                assert_eq!(jobs, expected);
                assert_eq!(t.text(), reference.text());
                assert_eq!(t.cursor(), reference.cursor());
                assert_eq!(t.image_count(), 2);
                let mut control = Terminal::new(TerminalOptions::default());
                control.feed(input.as_bytes());
                assert_eq!(t.take_output(), control.take_output());
                let mut view = Vec::new();
                t.image_placements(&mut view);
                for placement in view {
                    let id = placement.image;
                    assert_eq!(t.image(id).unwrap().rgba, control.image(id).unwrap().rgba);
                }
            }
        }
    }
}
