//! Mouse selection over the terminal's lines: cells, words (double click) or whole lines
//! (triple click), kept in the engine's absolute line numbers so it stays on its text while
//! the view scrolls through history and while a full scrollback drops its oldest lines.

use termy_engine::{CellFlags, Point, RowView, Terminal};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Cell,
    Word,
    Line,
}

impl Unit {
    pub fn from_clicks(clicks: u32) -> Unit {
        match clicks {
            0 | 1 => Unit::Cell,
            2 => Unit::Word,
            _ => Unit::Line,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    anchor: Point,
    unit: Unit,
    /// First and last selected cells, inclusive, after expanding to whole words or lines.
    /// `None` while a cell selection hasn't left the cell it started in.
    pub span: Option<(Point, Point)>,
}

/// Characters that end a word for double-click selection, besides whitespace.
const WORD_BREAKS: &str = "\"'`()[]{}<>|;,│";

impl Selection {
    pub fn start(t: &Terminal, at: Point, unit: Unit) -> Selection {
        let mut s = Selection {
            anchor: at,
            unit,
            span: None,
        };
        if unit != Unit::Cell {
            s.span = Some(expand(t, at, at, unit));
        }
        s
    }

    pub fn extend(&mut self, t: &Terminal, to: Point) {
        if self.unit == Unit::Cell && to == self.anchor && self.span.is_none() {
            return;
        }
        let (a, b) = if to < self.anchor {
            (to, self.anchor)
        } else {
            (self.anchor, to)
        };
        self.span = Some(expand(t, a, b, self.unit));
    }

    /// The selected columns of absolute `line` as `start..end`, if any.
    pub fn columns(&self, line: u64, cols: u16) -> Option<(u16, u16)> {
        let (a, b) = self.span?;
        if line < a.line || line > b.line {
            return None;
        }
        let start = if line == a.line { a.col } else { 0 };
        let end = if line == b.line {
            b.col.saturating_add(1).min(cols)
        } else {
            cols
        };
        (end > start).then_some((start, end))
    }

    /// The lines the selection covers, inclusive.
    pub fn lines(&self) -> Option<(u64, u64)> {
        self.span.map(|(a, b)| (a.line, b.line))
    }

    /// The oldest line the selection reaches, its anchor while it covers nothing yet.
    pub fn first_line(&self) -> u64 {
        self.span.map_or(self.anchor.line, |(a, _)| a.line)
    }

    /// The selected text: lines joined by `\n` except where the terminal wrapped one line onto
    /// the next, and trailing blanks dropped where a line ends.
    pub fn text(&self, t: &Terminal) -> String {
        let Some((a, b)) = self.span else {
            return String::new();
        };
        let cols = t.cols();
        let mut out = String::new();
        for line in a.line..=b.line {
            let Some(row) = t.line_row(line) else {
                continue;
            };
            let (c0, c1) = self.columns(line, cols).unwrap_or((0, 0));
            let c0 = if c0 > 0 && row.cell(c0).flags().contains(CellFlags::WIDE_SPACER) {
                c0 - 1
            } else {
                c0
            };
            let start = out.len();
            for x in c0..c1 {
                push_cell(&mut out, t, &row, x);
            }
            let continues = row.wrapped() && c1 == cols;
            if !continues {
                let keep = out[start..].trim_end_matches(' ').len();
                out.truncate(start + keep);
            }
            if line != b.line && !continues {
                out.push('\n');
            }
        }
        out
    }
}

fn push_cell(out: &mut String, t: &Terminal, row: &RowView<'_>, x: u16) {
    let cell = row.cell(x);
    if cell
        .flags()
        .intersects(CellFlags::WIDE_SPACER.union(CellFlags::WRAP_SPACER))
    {
        return;
    }
    match t.grapheme(&cell) {
        Some(cluster) => out.push_str(cluster),
        None => out.push(cell.char().filter(|_| !cell.is_empty()).unwrap_or(' ')),
    }
}

/// Whether absolute `line` continues on the next line (a soft wrap).
fn wraps(t: &Terminal, line: u64) -> bool {
    t.line_row(line).is_some_and(|row| row.wrapped())
}

/// Grows `a..=b` to whole words or lines.
fn expand(t: &Terminal, a: Point, b: Point, unit: Unit) -> (Point, Point) {
    let last = t.cols().saturating_sub(1);
    match unit {
        Unit::Cell => (a, b),
        Unit::Word => {
            let edge = |p: Point, forward| {
                t.line_row(p.line)
                    .map_or(p.col, |row| word_edge(t, &row, p.col, forward))
            };
            (
                Point {
                    line: a.line,
                    col: edge(a, false),
                },
                Point {
                    line: b.line,
                    col: edge(b, true),
                },
            )
        }
        Unit::Line => {
            let lines = t.lines();
            let mut first = a.line;
            while first > lines.start && wraps(t, first - 1) {
                first -= 1;
            }
            let mut end = b.line;
            while end + 1 < lines.end && wraps(t, end) {
                end += 1;
            }
            (
                Point {
                    line: first,
                    col: 0,
                },
                Point {
                    line: end,
                    col: last,
                },
            )
        }
    }
}

/// The first (or last, with `forward`) column of the word around `col`; a single cell when
/// `col` is a break or blank.
fn word_edge(t: &Terminal, row: &RowView<'_>, col: u16, forward: bool) -> u16 {
    let class = |x: u16| {
        let cell = row.cell(x);
        if cell.flags().contains(CellFlags::WIDE_SPACER) {
            return 1;
        }
        if t.grapheme(&cell).is_some() {
            return 1;
        }
        match cell.char() {
            None => 0,
            Some(c) if c.is_whitespace() || cell.is_empty() => 0,
            Some(c) if WORD_BREAKS.contains(c) => 2,
            Some(_) => 1,
        }
    };
    let here = class(col);
    if here != 1 {
        return col;
    }
    let mut x = col;
    if forward {
        while x + 1 < t.cols() && class(x + 1) == 1 {
            x += 1;
        }
    } else {
        while x > 0 && class(x - 1) == 1 {
            x -= 1;
        }
    }
    x
}
