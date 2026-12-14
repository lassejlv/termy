//! Grid limits, resize, and the inactive primary screen's live position.
use super::{Cluster, Margins, Terminal, cursor::resume_wrap};
use crate::Cell;

#[derive(Default)]
pub(super) struct Parked {
    pub position: (u16, u16),
    pub wrap: bool,
    pub resized: bool,
    pub saved_on_entry: bool,
}

checkpoint!(Parked {
    position,
    wrap,
    resized,
    saved_on_entry
});

// Charge a dense row plus its slot, row metadata and cold header. Compaction
// timing and feed fragmentation must not change which lines survive.
pub(super) fn history_limit(cols: u16, lines: usize, bytes: usize) -> usize {
    lines.min(bytes / (usize::from(cols) * size_of::<Cell>() + 64))
}

impl Terminal {
    /// Maximum extent on either axis.
    pub const MAX_SIZE: u16 = 4096;
    /// Maximum cells in each screen slab, excluding history.
    pub const MAX_CELLS: usize = 1 << 20;

    /// Clamp width first and cap height at the remaining cell budget.
    pub fn bounded_size(cols: u16, rows: u16) -> (u16, u16) {
        let cols = cols.clamp(1, Self::MAX_SIZE);
        let limit = (Self::MAX_CELLS / usize::from(cols)).min(usize::from(Self::MAX_SIZE));
        (cols, rows.clamp(1, limit as u16))
    }

    /// Retain the newest lines within both configured limits.
    pub fn set_scrollback_lines(&mut self, lines: usize) {
        self.history_lines = lines;
        self.update_history_limit();
    }

    /// Charge history by uncompressed size, even while packed.
    pub fn set_scrollback_bytes(&mut self, bytes: usize) {
        self.history_bytes = bytes;
        self.update_history_limit();
    }

    fn update_history_limit(&mut self) {
        let limit = history_limit(self.cols(), self.history_lines, self.history_bytes);
        let primary = if self.alt_active {
            &mut self.inactive
        } else {
            &mut self.grid
        };
        if primary.set_max_history(limit) {
            self.graphics
                .drop_lines_before(0, primary.first_line() as i64);
            self.invalidate_content();
            if !self.alt_active {
                self.display_offset = self.display_offset.min(self.grid.history_len());
                self.damage.mark_all();
            }
        }
    }

    /// Resizes the screen. The primary screen reflows soft-wrapped lines.
    pub fn resize(&mut self, cols: u16, rows: u16) {
        let (cols, rows) = Self::bounded_size(cols, rows);
        if cols == self.cols() && rows == self.rows() {
            return;
        }
        self.invalidate_content();
        if cols != self.cols() {
            self.selection.clear();
        }
        // The primary screen reflows around its cursor; while the alternate
        // screen is up, use the primary screen's own parked position.
        let mut active = (self.cursor.x, self.cursor.y);
        let mut saved = self.parked.position;
        let mut alt_saved = (self.saved[1].x, self.saved[1].y);
        let at_prompt = self.at_prompt();
        if at_prompt {
            self.clear_prompt_for_redraw(cols, &mut active);
        }
        let mut anchors = [self.graphics.anchors(0), self.graphics.anchors(1)];
        let limit = history_limit(cols, self.history_lines, self.history_bytes);
        let primary = if self.alt_active {
            &mut self.inactive
        } else {
            &mut self.grid
        };
        primary.prepare_resize(cols, limit);
        if self.alt_active {
            self.inactive
                .resize(cols, rows, &mut saved, true, &mut anchors[0]);
            self.grid
                .resize(cols, rows, &mut active, false, &mut anchors[1]);
        } else {
            self.grid
                .resize(cols, rows, &mut active, true, &mut anchors[0]);
            if self.inactive.rows() != 0 {
                self.inactive
                    .resize(cols, rows, &mut alt_saved, false, &mut anchors[1]);
            }
        }
        for (screen, anchors) in anchors.iter().enumerate() {
            self.graphics.set_anchors(screen, anchors);
        }
        (self.cursor.x, self.cursor.pending_wrap) =
            resume_wrap(active.0, self.cursor.pending_wrap, cols);
        self.cursor.y = active.1;
        if self.alt_active {
            if self.parked.saved_on_entry {
                (self.saved[0].x, self.saved[0].y) = saved;
            }
            (saved.0, self.parked.wrap) = resume_wrap(saved.0, self.parked.wrap, cols);
            self.parked.position = saved;
            self.parked.resized = true;
        }
        for saved in &mut self.saved {
            saved.clamp(cols, rows);
        }
        self.margins = Margins::full(cols, rows);
        self.tabs.resize(cols);
        self.damage.resize(cols, rows);
        self.display_offset = self.display_offset.min(self.grid.history_len());
        self.cluster = Cluster::default();
        self.fit_cursor();
        self.prompt_resized(at_prompt);
        self.size_changed();
    }
}
