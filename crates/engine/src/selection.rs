//! Selection: the cells the user marked, kept in absolute line numbers ([`Point`]) so it stays
//! on its text while the view scrolls and while a full scrollback drops its oldest lines.
//!
//! Four modes: [`SelectionMode::Simple`] from cell to cell (a wide character is taken whole),
//! `Word` (double click) grown to whole words across soft wraps, `Line` (triple click) grown to
//! whole logical lines, and `Block`, a rectangle of columns. A word is a run of cells that are
//! neither blank nor one of the terminal's word separators (`TerminalOptions::word_separators`,
//! [`DEFAULT_WORD_SEPARATORS`] by default). The terminal ends a selection when its first line
//! leaves the scrollback, when the screen switches, and when a resize changes the width
//! (reflow renumbers the lines); a height change keeps it. Clearing it when output overwrites
//! it is the renderer's call.

use crate::cell::CellFlags;
use crate::grid::RowView;
use crate::search::Point;
use crate::terminal::Terminal;

/// Characters besides whitespace that end a word for [`SelectionMode::Word`].
pub const DEFAULT_WORD_SEPARATORS: &str = "\"'`()[]{}<>|;,│";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SelectionMode {
    /// Cell to cell, wrapping onto the lines between.
    Simple,
    /// Whole words at both ends.
    Word,
    /// Whole logical lines (soft-wrapped rows together).
    Line,
    /// A rectangle: the same columns on every line.
    Block,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    mode: SelectionMode,
    /// Where it started.
    anchor: Point,
    /// First and last selected cells, inclusive (for `Block`, the top-left and bottom-right
    /// corners); `None` while a simple or block selection hasn't left the cell it started in.
    span: Option<(Point, Point)>,
}

impl Selection {
    pub fn mode(&self) -> SelectionMode {
        self.mode
    }

    /// First and last selected cells, inclusive; the corners of a block. `None` while nothing
    /// is covered yet.
    pub fn range(&self) -> Option<(Point, Point)> {
        self.span
    }

    /// Whether the cell at `p` is selected.
    #[inline]
    pub fn contains(&self, p: Point) -> bool {
        let Some((a, b)) = self.span else {
            return false;
        };
        match self.mode {
            SelectionMode::Block => {
                (a.line..=b.line).contains(&p.line) && (a.col..=b.col).contains(&p.col)
            }
            _ => a <= p && p <= b,
        }
    }

    /// The selected columns of `line` as `start..end`, for a row `cols` wide.
    #[inline]
    pub fn columns(&self, line: u64, cols: u16) -> Option<(u16, u16)> {
        let (a, b) = self.span?;
        if line < a.line || line > b.line {
            return None;
        }
        let (start, end) = match self.mode {
            SelectionMode::Block => (a.col, b.col.saturating_add(1)),
            _ => (
                if line == a.line { a.col } else { 0 },
                if line == b.line {
                    b.col.saturating_add(1)
                } else {
                    cols
                },
            ),
        };
        let end = end.min(cols);
        (end > start).then_some((start, end))
    }

    /// The oldest line it reaches.
    fn first_line(&self) -> u64 {
        self.span.map_or(self.anchor.line, |(a, _)| a.line)
    }
}

/// A terminal's selection and the characters that end its words.
#[derive(Clone, Debug)]
pub(crate) struct SelectionState {
    current: Option<Selection>,
    separators: String,
}

crate::snapshot::tags!(SelectionMode {
    Simple,
    Word,
    Line,
    Block
});
crate::snapshot::record!(Point { line, col });
crate::snapshot::record!(Selection { mode, anchor, span });

impl Terminal {
    pub(crate) fn restore_selection(
        &mut self,
        selection: Option<Selection>,
    ) -> crate::snapshot::Result<()> {
        let valid = |p: Point| self.lines().contains(&p.line) && p.col < self.cols();
        if let Some(s) = selection {
            crate::snapshot::check(
                valid(s.anchor) && s.span.is_none_or(|(a, b)| a <= b && valid(a) && valid(b)),
            )?;
        }
        self.selection.current = selection;
        Ok(())
    }
}

impl SelectionState {
    pub(crate) fn new(separators: String) -> SelectionState {
        SelectionState {
            current: None,
            separators,
        }
    }

    /// Ends the selection (screen switch, width change), keeping the separators.
    pub(crate) fn clear(&mut self) {
        self.current = None;
    }
}

impl Terminal {
    /// The selection, unless there is none or its first line has left the scrollback.
    pub fn selection(&self) -> Option<&Selection> {
        let first = self.lines().start;
        self.selection
            .current
            .as_ref()
            .filter(|s| s.first_line() >= first)
    }

    /// Starts a selection at `at` (an absolute line, see [`Terminal::lines`]; points past
    /// the lines or columns are clamped to them): a word or line mode one covers its word or
    /// line at once.
    pub fn select(&mut self, at: Point, mode: SelectionMode) {
        let at = self.clamp(at);
        let span = match mode {
            SelectionMode::Simple | SelectionMode::Block => None,
            _ => Some(self.expand(at, at, mode)),
        };
        self.selection.current = Some(Selection {
            mode,
            anchor: at,
            span,
        });
    }

    /// Extends the selection from where it started to `to`.
    pub fn select_to(&mut self, to: Point) {
        let Some(&sel) = self.selection() else {
            self.selection.current = None;
            return;
        };
        let to = self.clamp(to);
        let simple = matches!(sel.mode, SelectionMode::Simple | SelectionMode::Block);
        let span = if simple && to == sel.anchor && sel.span.is_none() {
            None
        } else if sel.mode == SelectionMode::Block {
            let (a, b) = (sel.anchor, to);
            Some((
                Point {
                    line: a.line.min(b.line),
                    col: a.col.min(b.col),
                },
                Point {
                    line: a.line.max(b.line),
                    col: a.col.max(b.col),
                },
            ))
        } else {
            let (a, b) = if to < sel.anchor {
                (to, sel.anchor)
            } else {
                (sel.anchor, to)
            };
            Some(self.expand(a, b, sel.mode))
        };
        self.selection.current = Some(Selection { span, ..sel });
    }

    pub fn clear_selection(&mut self) {
        self.selection.clear();
    }

    /// The characters besides whitespace that end a word.
    pub fn word_separators(&self) -> &str {
        &self.selection.separators
    }

    pub fn set_word_separators(&mut self, separators: &str) {
        separators.clone_into(&mut self.selection.separators);
    }

    /// The selected text. Wide characters and grapheme clusters come whole, soft-wrapped rows
    /// join without a newline (keeping the blanks at the wrap), and every other line ends with
    /// a newline and loses its trailing blanks; a block gives its columns of each line.
    pub fn selection_text(&self) -> String {
        self.selection_text_in(self.lines())
    }

    /// The selected text within a window of absolute rows, without copying the rest.
    pub fn selection_text_in(&self, lines: std::ops::Range<u64>) -> String {
        let mut out = String::new();
        let Some(sel) = self.selection() else {
            return out;
        };
        let Some((a, b)) = sel.span else {
            return out;
        };
        let cols = self.cols();
        let end = (b.line + 1).min(lines.end);
        for line in a.line.max(lines.start)..end {
            let Some(row) = self.line_row(line) else {
                continue;
            };
            let (c0, c1) = sel.columns(line, cols).unwrap_or((0, 0));
            let c0 = if c0 > 0 && row.cell(c0).flags().contains(CellFlags::WIDE_SPACER) {
                c0 - 1
            } else {
                c0
            };
            let start = out.len();
            for x in c0..c1 {
                self.push_cell(&mut out, &row, x);
            }
            let joins = sel.mode != SelectionMode::Block && row.wrapped() && c1 == cols;
            if !joins {
                out.truncate(start + out[start..].trim_end_matches(' ').len());
                if line + 1 < end {
                    out.push('\n');
                }
            }
        }
        out
    }

    fn push_cell(&self, out: &mut String, row: &RowView<'_>, x: u16) {
        let cell = row.cell(x);
        if cell
            .flags()
            .intersects(CellFlags::WIDE_SPACER.union(CellFlags::WRAP_SPACER))
        {
            return;
        }
        match self.grapheme(&cell) {
            Some(cluster) => out.push_str(cluster),
            None => out.push(cell.char().filter(|_| !cell.is_empty()).unwrap_or(' ')),
        }
    }

    /// `p` moved onto the nearest existing line and column, so a selection never spans
    /// lines that don't exist (walking those made `selection_text` run for ever).
    fn clamp(&self, p: Point) -> Point {
        let lines = self.lines();
        Point {
            line: p.line.clamp(lines.start, lines.end - 1),
            col: p.col.min(self.cols() - 1),
        }
    }

    /// Grows `a..=b` (`a <= b`) to what `mode` selects.
    fn expand(&self, a: Point, b: Point, mode: SelectionMode) -> (Point, Point) {
        match mode {
            SelectionMode::Simple | SelectionMode::Block => (self.cell_start(a), self.cell_end(b)),
            SelectionMode::Word => (self.word_edge(a, false), self.word_edge(b, true)),
            SelectionMode::Line => {
                let lines = self.lines();
                let mut first = a.line;
                while first > lines.start && self.wraps(first - 1) {
                    first -= 1;
                }
                let mut last = b.line;
                while last + 1 < lines.end && self.wraps(last) {
                    last += 1;
                }
                (
                    Point {
                        line: first,
                        col: 0,
                    },
                    Point {
                        line: last,
                        col: self.cols() - 1,
                    },
                )
            }
        }
    }

    /// Whether absolute `line` continues on the next one (a soft wrap).
    fn wraps(&self, line: u64) -> bool {
        self.line_row(line).is_some_and(|row| row.wrapped())
    }

    fn flags(&self, p: Point) -> CellFlags {
        self.line_row(p.line)
            .map_or(CellFlags::EMPTY, |row| row.cell(p.col).flags())
    }

    /// `p`, moved onto the wide character whose right half it is.
    fn cell_start(&self, p: Point) -> Point {
        if p.col > 0 && self.flags(p).contains(CellFlags::WIDE_SPACER) {
            Point {
                col: p.col - 1,
                ..p
            }
        } else {
            p
        }
    }

    /// `p`, moved onto the right half of the wide character it starts.
    fn cell_end(&self, p: Point) -> Point {
        if p.col + 1 < self.cols() && self.flags(p).contains(CellFlags::WIDE) {
            Point {
                col: p.col + 1,
                ..p
            }
        } else {
            p
        }
    }

    fn class(&self, p: Point) -> Class {
        let Some(row) = self.line_row(p.line) else {
            return Class::Blank;
        };
        let cell = row.cell(p.col);
        if cell
            .flags()
            .intersects(CellFlags::WIDE_SPACER.union(CellFlags::WRAP_SPACER))
        {
            return Class::Spacer;
        }
        if self.grapheme(&cell).is_some() {
            return Class::Word;
        }
        match cell.char() {
            Some(c) if !cell.is_empty() && !c.is_whitespace() => {
                if self.selection.separators.contains(c) {
                    Class::Separator
                } else {
                    Class::Word
                }
            }
            _ => Class::Blank,
        }
    }

    /// The next cell toward newer (`forward`) or older text, across a soft wrap.
    fn step(&self, p: Point, forward: bool) -> Option<Point> {
        let last = self.cols() - 1;
        if forward {
            if p.col < last {
                return Some(Point {
                    col: p.col + 1,
                    ..p
                });
            }
            (p.line + 1 < self.lines().end && self.wraps(p.line)).then(|| Point {
                line: p.line + 1,
                col: 0,
            })
        } else {
            if p.col > 0 {
                return Some(Point {
                    col: p.col - 1,
                    ..p
                });
            }
            (p.line > self.lines().start && self.wraps(p.line - 1)).then(|| Point {
                line: p.line - 1,
                col: last,
            })
        }
    }

    /// The first (or last, with `forward`) cell of the word around `p`, following it across
    /// soft wraps; `p` itself when it is a blank or a separator.
    fn word_edge(&self, p: Point, forward: bool) -> Point {
        let p = self.cell_start(p);
        if self.class(p) != Class::Word {
            return p;
        }
        let mut edge = p;
        let mut at = p;
        while let Some(next) = self.step(at, forward) {
            match self.class(next) {
                Class::Word => edge = next,
                Class::Spacer => {}
                _ => break,
            }
            at = next;
        }
        if forward { self.cell_end(edge) } else { edge }
    }
}

/// What a cell is to word selection.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Blank,
    Separator,
    Word,
    /// The right half of a wide character, or the blank a wide character left at a wrap:
    /// part of whatever is around it.
    Spacer,
}
