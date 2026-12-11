//! Mouse selection over the terminal's lines: cells, words (double click) or whole lines
//! (triple click), kept in absolute line numbers so it stays on its text while the view scrolls
//! through history.

use termy_engine::{CellFlags, RowView, Terminal};

/// A cell by absolute line (0 is the oldest line of scrollback) and column.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Point {
    pub line: usize,
    pub col: u16,
}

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
    pub fn start(t: &mut Terminal, at: Point, unit: Unit) -> Selection {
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

    pub fn extend(&mut self, t: &mut Terminal, to: Point) {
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

    /// The selected columns of `line` as `start..end`, if any.
    pub fn columns(&self, line: usize, cols: u16) -> Option<(u16, u16)> {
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
    pub fn lines(&self) -> Option<(usize, usize)> {
        self.span.map(|(a, b)| (a.line, b.line))
    }

    /// Moves the selection by `delta` lines (negative: towards older lines), as when the oldest
    /// line of a full scrollback is dropped. Returns false when it would leave the buffer.
    pub fn shift(&mut self, delta: isize) -> bool {
        let mv = |p: &mut Point| match p.line.checked_add_signed(delta) {
            Some(line) => {
                p.line = line;
                true
            }
            None => false,
        };
        let mut ok = mv(&mut self.anchor);
        if let Some((a, b)) = &mut self.span {
            ok &= mv(a) && mv(b);
        }
        ok
    }

    /// The selected text: rows' trailing blanks dropped, lines joined by `\n` except where the
    /// terminal wrapped one line onto the next.
    pub fn text(&self, t: &mut Terminal) -> String {
        let Some((a, b)) = self.span else {
            return String::new();
        };
        let cols = t.cols();
        let mut out = String::new();
        for line in a.line..=b.line {
            let (c0, c1) = self.columns(line, cols).unwrap_or((0, 0));
            let wrapped = with_line(t, line, |row, t| {
                let start = out.len();
                for x in c0..c1 {
                    push_cell(&mut out, t, &row, x);
                }
                let keep = out[start..].trim_end_matches(' ').len();
                out.truncate(start + keep);
                row.wrapped()
            });
            if line != b.line && !(wrapped && c1 == cols) {
                out.push('\n');
            }
        }
        out
    }
}

fn push_cell(out: &mut String, t: &Terminal, row: &RowView<'_>, x: u16) {
    let cell = row.cell(x);
    if cell.flags().contains(CellFlags::WIDE_SPACER) {
        return;
    }
    match t.grapheme(&cell) {
        Some(cluster) => out.push_str(cluster),
        None => out.push(cell.char().filter(|_| !cell.is_empty()).unwrap_or(' ')),
    }
}

/// Grows `a..=b` to whole words or lines.
fn expand(t: &mut Terminal, a: Point, b: Point, unit: Unit) -> (Point, Point) {
    let last = t.cols().saturating_sub(1);
    match unit {
        Unit::Cell => (a, b),
        Unit::Word => {
            let start = with_line(t, a.line, |row, t| word_edge(t, &row, a.col, false));
            let end = with_line(t, b.line, |row, t| word_edge(t, &row, b.col, true));
            (
                Point {
                    line: a.line,
                    col: start,
                },
                Point {
                    line: b.line,
                    col: end,
                },
            )
        }
        Unit::Line => {
            let mut first = a.line;
            while first > 0 && with_line(t, first - 1, |row, _| row.wrapped()) {
                first -= 1;
            }
            let mut end = b.line;
            let bottom = t.history_len() + usize::from(t.rows()) - 1;
            while end < bottom && with_line(t, end, |row, _| row.wrapped()) {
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

/// Runs `f` on absolute line `line`, scrolling the viewport to it and back when it isn't on
/// screen (the engine reads rows through the viewport).
pub fn with_line<R>(
    t: &mut Terminal,
    line: usize,
    f: impl FnOnce(RowView<'_>, &Terminal) -> R,
) -> R {
    let rows = usize::from(t.rows());
    let history = t.history_len();
    let offset = t.display_offset();
    let line = line.min(history + rows - 1);
    let top = history - offset;
    if (top..top + rows).contains(&line) {
        return f(t.viewport_row((line - top) as u16), t);
    }
    let target = history.saturating_sub(line);
    let delta = target as isize - offset as isize;
    t.scroll_display(delta);
    let y = line + target - history;
    let r = f(t.viewport_row(y as u16), t);
    t.scroll_display(-delta);
    r
}

/// The absolute line shown on viewport row `y`.
pub fn line_of(t: &Terminal, y: u16) -> usize {
    t.history_len() - t.display_offset() + usize::from(y)
}
