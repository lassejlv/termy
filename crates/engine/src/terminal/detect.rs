//! Link detection over the active screen (see [`crate::detect`]).

use super::Terminal;
use crate::cell::CellFlags;
use crate::detect::{DetectOptions, Detected, LogicalLine, scan};
use crate::search::Point;

impl Terminal {
    /// The working directory the shell last reported (OSC 7), against which detected
    /// relative paths resolve.
    pub fn cwd(&self) -> Option<&str> {
        self.cwd.as_deref()
    }

    /// The URL or path at cell `at` (absolute line, see [`Terminal::lines`]), if any. Scans the
    /// logical line `at` is on; `None` on a cell with an OSC 8 hyperlink.
    pub fn detect_at(&self, at: Point, options: DetectOptions) -> Option<Detected> {
        if self.display.is_some() {
            return None;
        }
        let index = usize::try_from(at.line.checked_sub(self.grid.first_line())?).ok()?;
        if index >= self.grid.total_lines() {
            return None;
        }
        let row = self.grid.line(index);
        if row
            .cells()
            .get(at.col as usize)
            .is_some_and(|c| c.flags().contains(CellFlags::HYPERLINK))
        {
            return None;
        }
        let line = LogicalLine::read(&self.grid, &self.graphemes, index);
        let i = line.index_of(at)?;
        let span = scan(&line.chars, options.urls, options.paths)
            .into_iter()
            .find(|s| s.start <= i && i < s.end)?;
        line.detected(span, self.cwd())
    }

    /// Every URL and path with a cell in the viewport, top to bottom.
    pub fn detect_viewport(&self, options: DetectOptions) -> Vec<Detected> {
        let mut found = Vec::new();
        if self.display.is_some() {
            return found;
        }
        let top = self.viewport_line(0);
        let bottom = top + self.rows() as u64;
        let first = self.grid.history_len() - self.display_offset;
        let mut index = first;
        while index < first + self.rows() as usize {
            let line = LogicalLine::read(&self.grid, &self.graphemes, index);
            for span in scan(&line.chars, options.urls, options.paths) {
                if let Some(d) = line.detected(span, self.cwd())
                    && d.end.line >= top
                    && d.start.line < bottom
                {
                    found.push(d);
                }
            }
            index = line.rows.1 + 1;
        }
        found
    }
}
