//! The active screen's lines: the scrollback viewport, absolute line
//! numbers, and search over them.

use super::Terminal;
use crate::grid::RowView;
use crate::search::{Direction, Haystack, Match, Point, Query};
use std::ops::Range;

impl Terminal {
    /// Row `y` of the viewport, which is scrolled `display_offset` lines into
    /// history. Panics when `y >= rows()`; see [`Terminal::try_viewport_row`].
    pub fn viewport_row(&self, y: u16) -> RowView<'_> {
        self.try_viewport_row(y).expect("viewport row out of range")
    }

    /// Row `y` of the viewport, or `None` when `y >= rows()`.
    pub fn try_viewport_row(&self, y: u16) -> Option<RowView<'_>> {
        (y < self.rows()).then(|| {
            self.grid
                .line(self.grid.history_len() - self.display_offset + y as usize)
        })
    }

    /// Scrolls the viewport through history; positive `delta` moves up (back in time).
    pub fn scroll_display(&mut self, delta: isize) {
        let max = self.grid.history_len() as isize;
        let offset = (self.display_offset as isize)
            .saturating_add(delta)
            .clamp(0, max) as usize;
        if offset != self.display_offset {
            // Scrolling back moves what is shown down.
            let moved = offset as i32 - self.display_offset as i32;
            self.display_offset = offset;
            self.damage.scroll_rows(0, self.rows() - 1, -moved);
        }
    }

    /// Lines the viewport is scrolled back into history.
    pub fn display_offset(&self) -> usize {
        self.display_offset
    }

    /// Lines of scrollback on the active screen.
    pub fn history_len(&self) -> usize {
        self.grid.history_len()
    }

    /// Absolute numbers of the active screen's lines, the oldest scrollback
    /// line first and the bottom row last (see [`Point`]).
    pub fn lines(&self) -> Range<u64> {
        let first = self.grid.first_line();
        first..first + self.grid.total_lines() as u64
    }

    /// Absolute line number of viewport row `y`.
    pub fn viewport_line(&self, y: u16) -> u64 {
        self.lines().end - self.rows() as u64 - self.display_offset as u64 + y as u64
    }

    /// The row of absolute `line` on the active screen, scrollback included; `None` for a line
    /// that has left the scrollback or doesn't exist yet. Reads history without scrolling the
    /// viewport (selections, copying).
    pub fn line_row(&self, line: u64) -> Option<RowView<'_>> {
        let index = usize::try_from(line.checked_sub(self.grid.first_line())?).ok()?;
        (index < self.grid.total_lines()).then(|| self.grid.line(index))
    }

    /// The viewport row showing absolute `line`, if it is visible.
    pub fn line_viewport_row(&self, line: u64) -> Option<u16> {
        let top = self.viewport_line(0);
        (top..top + self.rows() as u64)
            .contains(&line)
            .then(|| (line - top) as u16)
    }

    /// Scrolls the viewport as little as needed to show absolute `line`.
    pub fn scroll_to_line(&mut self, line: u64) {
        let top = self.viewport_line(0);
        let rows = self.rows() as u64;
        let delta = if line < top {
            isize::try_from(top - line).unwrap_or(isize::MAX)
        } else if line >= top + rows {
            isize::try_from(line - (top + rows - 1)).map_or(isize::MIN, |d| -d)
        } else {
            0
        };
        self.scroll_display(delta);
    }

    /// The first match of `query` after `from` toward newer lines, or the last
    /// one before it toward older lines, on the active screen; without `from`,
    /// from the oldest or the newest line. Scans line by line from `from`.
    pub fn search(
        &self,
        query: &Query,
        from: Option<Point>,
        direction: Direction,
    ) -> Option<Match> {
        self.haystack().find(query, from, direction)
    }

    /// Every match of `query` on the active screen, oldest first.
    pub fn search_all(&self, query: &Query) -> Vec<Match> {
        self.haystack().find_all(query)
    }

    /// One-based rank from newest (zero if no longer present), and total
    /// capped at `limit`, without allocating a list of scrollback matches.
    pub fn search_rank(&self, query: &Query, current: Match, limit: usize) -> (usize, usize) {
        self.haystack().rank(query, current, limit)
    }

    /// Up to `limit` matches intersecting the viewport, oldest first.
    pub fn search_visible(&self, query: &Query, limit: usize, out: &mut Vec<Match>) {
        out.clear();
        if limit == 0 {
            return;
        }
        let top = self.viewport_line(0);
        let index = self.history_len() - self.display_offset;
        let end = index + self.rows() as usize;
        let haystack = self.haystack();
        let first = haystack.first_candidate(query, index);
        haystack.visit(query, first..end, |m| {
            if m.end.line >= top {
                out.push(m);
            }
            out.len() < limit
        });
    }

    /// Packs up to `max_lines` lines of old scrollback into their compact form (a byte or two
    /// a character), and drops the cells unpacked for reading since the last call. Run it off
    /// the feed path, while output is quiet, until it returns `false` (no work left). A
    /// [`crate::Session`] does this on its IO thread.
    pub fn compact(&mut self, max_lines: usize) -> bool {
        let active = self.grid.compact(max_lines);
        self.inactive.compact(max_lines) || active
    }

    /// [`Terminal::compact`] has work.
    pub(crate) fn needs_compaction(&self) -> bool {
        self.grid.needs_compaction() || self.inactive.needs_compaction()
    }

    #[cfg(test)]
    pub(crate) fn cold_lines(&self) -> usize {
        self.grid.cold_lines() + self.inactive.cold_lines()
    }

    pub(crate) fn haystack(&self) -> Haystack<'_> {
        Haystack {
            grid: &self.grid,
            graphemes: &self.graphemes,
        }
    }
}
