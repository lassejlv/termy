//! One logical line of the grid as text, each character mapped back to its cell.

use super::{Detected, MAX_CHARS, Span, candidates};
use crate::cell::CellFlags;
use crate::grid::Grid;
use crate::intern::Interner;
use crate::search::Point;

pub(crate) struct LogicalLine {
    pub chars: Vec<char>,
    /// The cell each character comes from.
    cells: Vec<Point>,
    /// Characters from cells with an OSC 8 hyperlink.
    linked: Vec<bool>,
    /// Grid index of the line's first and last row read.
    pub rows: (usize, usize),
}

impl LogicalLine {
    /// The logical line around grid row `index`, at most [`MAX_CHARS`] of it around that row.
    pub fn read(grid: &Grid, graphemes: &Interner<String>, index: usize) -> LogicalLine {
        let total = grid.total_lines();
        let budget = (MAX_CHARS / grid.cols().max(1) as usize).max(1);
        let mut first = index;
        while first > 0 && index - first < budget / 2 && grid.line(first - 1).wrapped() {
            first -= 1;
        }
        let mut last = index;
        while last + 1 < total && last - first + 1 < budget && grid.line(last).wrapped() {
            last += 1;
        }
        let mut line = LogicalLine {
            chars: Vec::with_capacity((last - first + 1) * grid.cols() as usize),
            cells: Vec::new(),
            linked: Vec::new(),
            rows: (first, last),
        };
        let spacer = CellFlags::WIDE_SPACER.union(CellFlags::WRAP_SPACER);
        for i in first..=last {
            let row = grid.line(i);
            let continues = row.wrapped() && i + 1 < total;
            let cells = row.cells();
            let n = if continues {
                row.cols() as usize
            } else {
                cells.len()
            };
            let at = |x: usize| Point {
                line: grid.first_line() + i as u64,
                col: x as u16,
            };
            for x in 0..n {
                let Some(&cell) = cells.get(x) else {
                    line.push(' ', at(x), false);
                    continue;
                };
                let flags = cell.flags();
                if flags.intersects(spacer) {
                    continue;
                }
                let linked = flags.contains(CellFlags::HYPERLINK);
                if flags.contains(CellFlags::GRAPHEME) {
                    let cluster = graphemes
                        .try_get(cell.content())
                        .map_or("\u{fffd}", String::as_str);
                    for c in cluster.chars() {
                        line.push(c, at(x), linked);
                    }
                } else {
                    let c = match cell.content() {
                        0 => ' ',
                        v => char::from_u32(v).unwrap_or('\u{fffd}'),
                    };
                    line.push(c, at(x), linked);
                }
            }
        }
        line
    }

    fn push(&mut self, c: char, at: Point, linked: bool) {
        self.chars.push(c);
        self.cells.push(at);
        self.linked.push(linked);
    }

    /// The index of the first character from the cell at `p` (or the wide cell `p` is the
    /// spacer of).
    pub fn index_of(&self, p: Point) -> Option<usize> {
        self.cells.iter().position(|&c| c == p).or_else(|| {
            self.cells
                .iter()
                .position(|&c| c.line == p.line && c.col + 1 == p.col)
        })
    }

    /// `span` as a detection, or `None` when it touches an OSC 8 hyperlink.
    pub fn detected(&self, span: Span, cwd: Option<&str>) -> Option<Detected> {
        if self.linked[span.start..span.end].iter().any(|&l| l) {
            return None;
        }
        let candidates = match span.kind {
            super::Kind::Path => candidates(&span.target, cwd),
            super::Kind::Url => Vec::new(),
        };
        Some(Detected {
            kind: span.kind,
            start: self.cells[span.start],
            end: self.cells[span.end - 1],
            target: span.target,
            candidates,
            line: span.line,
            column: span.column,
        })
    }
}
