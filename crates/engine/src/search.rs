//! Literal search over scrollback and screen.
//!
//! Lines are searched as text: a cell contributes its character or grapheme
//! cluster, a blank cell within a row's written part a space, and wide and
//! wrap spacers nothing; a soft-wrapped row continues the line it wraps from,
//! so a match can span rows. A match starts and ends on cell boundaries.
//! Case-insensitive search folds each code point to its lowercase form when
//! that is a single code point.
//!
//! Positions are absolute line numbers that stay valid while output scrolls
//! lines into and out of scrollback; a width change renumbers lines.

use crate::cell::{Cell, CellFlags};
use crate::grid::{Grid, RowView};
use crate::intern::Interner;
use std::ops::Range;

/// A cell position: `line` counts every line the screen has had, scrollback
/// included (see [`crate::Terminal::lines`]); `col` is a column.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Point {
    pub line: u64,
    pub col: u16,
}

/// A match from its first cell to its last cell, inclusive; a wide character
/// at the end ends on its first column.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Match {
    pub start: Point,
    pub end: Point,
}

/// Letter case handling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Case {
    Sensitive,
    Insensitive,
    /// Insensitive unless the text has an uppercase letter.
    Smart,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// Toward newer lines.
    Forward,
    /// Toward older lines.
    Backward,
}

/// A prepared search for one piece of text.
#[derive(Clone, Debug)]
pub struct Query {
    /// The text as code points, folded when `fold`.
    chars: Vec<char>,
    fold: bool,
    /// The text as bytes when it is all printable ASCII (folded when `fold`).
    ascii: Option<Vec<u8>>,
}

impl Query {
    /// `None` for empty text.
    pub fn new(text: &str, case: Case) -> Option<Query> {
        if text.is_empty() {
            return None;
        }
        let fold = match case {
            Case::Sensitive => false,
            Case::Insensitive => true,
            Case::Smart => !text.chars().any(char::is_uppercase),
        };
        let chars: Vec<char> = text
            .chars()
            .map(|c| if fold { fold_char(c) } else { c })
            .collect();
        let ascii = chars
            .iter()
            .all(|c| (' '..='~').contains(c))
            .then(|| chars.iter().map(|&c| c as u8).collect());
        Some(Query { chars, fold, ascii })
    }
}

/// `c` lowercased when that is one code point.
fn fold_char(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(l), None) => l,
        _ => c,
    }
}

/// The lines of one screen and the clusters its cells refer to.
pub(crate) struct Haystack<'a> {
    pub grid: &'a Grid,
    pub graphemes: &'a Interner<String>,
}

/// One logical line: the rows from `first` (index into the grid's lines)
/// through `last`, every row but the last soft-wrapped.
#[derive(Clone, Copy)]
struct Logical {
    first: usize,
    last: usize,
}

impl Haystack<'_> {
    /// The first match after `from` (`Forward`) or the last one before it
    /// (`Backward`); without `from`, from the first or last line.
    pub fn find(&self, query: &Query, from: Option<Point>, direction: Direction) -> Option<Match> {
        let total = self.grid.total_lines();
        if total == 0 {
            return None;
        }
        let origin = self.grid.first_line();
        let start_index = match from {
            Some(p) if p.line < origin => 0,
            Some(p) => ((p.line - origin) as usize).min(total - 1),
            None if direction == Direction::Forward => 0,
            None => total - 1,
        };
        let mut line = self.logical(start_index);
        let mut found = Vec::new();
        loop {
            found.clear();
            self.matches_in(line, query, &mut found);
            let pick = match direction {
                Direction::Forward => found.iter().find(|m| from.is_none_or(|p| m.start > p)),
                Direction::Backward => found
                    .iter()
                    .rev()
                    .find(|m| from.is_none_or(|p| m.start < p)),
            };
            if let Some(&m) = pick {
                return Some(m);
            }
            line = match direction {
                Direction::Forward if line.last + 1 < total => self.logical(line.last + 1),
                Direction::Backward if line.first > 0 => self.logical(line.first - 1),
                _ => return None,
            };
        }
    }

    /// Every match, oldest first.
    pub fn find_all(&self, query: &Query) -> Vec<Match> {
        let mut found = Vec::new();
        let total = self.grid.total_lines();
        if let Some(needle) = &query.ascii {
            // Row by row in one pass: matches cross into the rows a row wraps into.
            self.ascii_matches(0..total, needle, query.fold, &mut found);
            return found;
        }
        let mut first = 0;
        while first < total {
            let mut last = first;
            while last + 1 < total && self.grid.line(last).wrapped() {
                last += 1;
            }
            self.matches_in(Logical { first, last }, query, &mut found);
            first = last + 1;
        }
        found
    }

    /// The logical line containing line `index`.
    fn logical(&self, index: usize) -> Logical {
        let mut first = index;
        while first > 0 && self.grid.line(first - 1).wrapped() {
            first -= 1;
        }
        let mut last = index;
        while last + 1 < self.grid.total_lines() && self.grid.line(last).wrapped() {
            last += 1;
        }
        Logical { first, last }
    }

    /// Row `index` and how many of its cells hold text: all of them when its
    /// line continues on the next row.
    fn row_cells(&self, index: usize) -> (RowView<'_>, usize) {
        let row = self.grid.line(index);
        let n = if self.continues(index, row) {
            row.cols() as usize
        } else {
            row.cells().len()
        };
        (row, n)
    }

    fn continues(&self, index: usize, row: RowView<'_>) -> bool {
        row.wrapped() && index + 1 < self.grid.total_lines()
    }

    fn point(&self, index: usize, col: usize) -> Point {
        Point {
            line: self.grid.first_line() + index as u64,
            col: col as u16,
        }
    }

    /// Appends the matches in `line`, in order.
    fn matches_in(&self, line: Logical, query: &Query, out: &mut Vec<Match>) {
        match &query.ascii {
            Some(needle) => self.ascii_matches(line.first..line.last + 1, needle, query.fold, out),
            None => self.text_matches(line, query, out),
        }
    }

    /// Printable ASCII text, matched cell by cell straight from the grid.
    fn ascii_matches(&self, rows: Range<usize>, needle: &[u8], fold: bool, out: &mut Vec<Match>) {
        let first = Candidate::new(needle[0], fold);
        for index in rows {
            let (row, n) = self.row_cells(index);
            let cells = &row.cells()[..n.min(row.cells().len())];
            #[cfg(target_arch = "x86_64")]
            if index + 4 < self.grid.total_lines() {
                let ahead = self.grid.line(index + 4).cells();
                for chunk in ahead.chunks(8) {
                    // SAFETY: a prefetch is only a hint.
                    unsafe {
                        std::arch::x86_64::_mm_prefetch::<{ std::arch::x86_64::_MM_HINT_T0 }>(
                            chunk.as_ptr().cast(),
                        )
                    };
                }
            }
            // Columns past the written part are blank: spaces.
            let blank_tail = n - cells.len();
            // Blocks of 16 cells; the last one overlaps the one before it
            // instead of leaving a tail, and cells already scanned are skipped.
            let mut start = 0;
            while start < cells.len() {
                let block = (start + 16).min(cells.len());
                let any = match cells.get(block.saturating_sub(16)..block) {
                    Some(window) if window.len() == 16 => first.any(window.try_into().unwrap()),
                    _ => cells[start..].iter().any(|&c| first.matches(c)),
                };
                if any {
                    for (x, &cell) in cells.iter().enumerate().take(block).skip(start) {
                        if first.matches(cell)
                            && let Some(end) = self.ascii_rest((index, row, n), x, needle, fold)
                        {
                            out.push(Match {
                                start: self.point(index, x),
                                end: self.point(end.0, end.1),
                            });
                        }
                    }
                }
                start = block;
            }
            if needle[0] == b' ' {
                for x in cells.len()..cells.len() + blank_tail {
                    if let Some(end) = self.ascii_rest((index, row, n), x, needle, fold) {
                        out.push(Match {
                            start: self.point(index, x),
                            end: self.point(end.0, end.1),
                        });
                    }
                }
            }
        }
    }

    /// Where `needle` ends (row index and column of its last cell) when it
    /// starts at column `x` of a row (its index, view and text length).
    fn ascii_rest(
        &self,
        (mut index, mut row, mut n): (usize, RowView<'_>, usize),
        mut x: usize,
        needle: &[u8],
        fold: bool,
    ) -> Option<(usize, usize)> {
        // A spacer reads as nothing, so no match starts on one.
        if ascii_byte(row.cell(x as u16), fold) != needle[0] {
            return None;
        }
        for &want in &needle[1..] {
            x += 1;
            loop {
                if x == n {
                    if !self.continues(index, row) {
                        return None;
                    }
                    index += 1;
                    (row, n) = self.row_cells(index);
                    x = 0;
                }
                let cell = row.cell(x as u16);
                if cell
                    .flags()
                    .intersects(CellFlags::WIDE_SPACER.union(CellFlags::WRAP_SPACER))
                {
                    x += 1;
                    continue;
                }
                break;
            }
            if ascii_byte(row.cell(x as u16), fold) != want {
                return None;
            }
        }
        Some((index, x))
    }

    /// Any text: the line's cells unrolled into code points.
    fn text_matches(&self, line: Logical, query: &Query, out: &mut Vec<Match>) {
        // (code point, row index, column, first code point of its cell)
        let mut text: Vec<(char, usize, usize, bool)> = Vec::new();
        for index in line.first..=line.last {
            let (row, n) = self.row_cells(index);
            for x in 0..n {
                let cell = row.cell(x as u16);
                if cell
                    .flags()
                    .intersects(CellFlags::WIDE_SPACER.union(CellFlags::WRAP_SPACER))
                {
                    continue;
                }
                let mut first = true;
                let mut push = |c: char| {
                    let c = if query.fold { fold_char(c) } else { c };
                    text.push((c, index, x, first));
                    first = false;
                };
                match self.cluster(cell) {
                    Some(cluster) => cluster.chars().for_each(&mut push),
                    None => push(cell.char().unwrap_or(' ')),
                }
            }
        }
        let k = query.chars.len();
        for start in 0..text.len().saturating_sub(k - 1) {
            let window = &text[start..start + k];
            let ends_cell = text.get(start + k).is_none_or(|next| next.3);
            if window[0].3
                && ends_cell
                && window.iter().map(|u| u.0).eq(query.chars.iter().copied())
            {
                let last = window[k - 1];
                out.push(Match {
                    start: self.point(window[0].1, window[0].2),
                    end: self.point(last.1, last.2),
                });
            }
        }
    }

    fn cluster(&self, cell: Cell) -> Option<&str> {
        if !cell.flags().contains(CellFlags::GRAPHEME) {
            return None;
        }
        Some(
            self.graphemes
                .try_get(cell.content())
                .map_or("\u{fffd}", String::as_str),
        )
    }
}

/// The byte a cell reads as in ASCII matching: its character when that is
/// printable ASCII (a space for a blank), 0xff for anything else.
#[inline]
fn ascii_byte(cell: Cell, fold: bool) -> u8 {
    let special = CellFlags::GRAPHEME
        .union(CellFlags::WIDE_SPACER)
        .union(CellFlags::WRAP_SPACER);
    let content = cell.content();
    if cell.flags().intersects(special) || content >= 0x7f {
        return 0xff;
    }
    let b = if content == 0 { b' ' } else { content as u8 };
    if fold { b.to_ascii_lowercase() } else { b }
}

/// Cells that may start a match of an ASCII needle beginning with one byte:
/// only the content is compared, so the scan vectorizes; a cluster id that
/// equals the byte is ruled out when the match is checked.
#[derive(Clone, Copy)]
struct Candidate {
    a: u32,
    b: u32,
}

impl Candidate {
    fn new(byte: u8, fold: bool) -> Self {
        let (a, b) = match byte {
            b' ' => (b' ', 0),
            b'a'..=b'z' if fold => (byte, byte.to_ascii_uppercase()),
            _ => (byte, byte),
        };
        Candidate {
            a: a as u32,
            b: b as u32,
        }
    }

    #[inline]
    fn matches(self, cell: Cell) -> bool {
        let c = cell.content();
        (c == self.a) | (c == self.b)
    }

    /// Whether any of 16 cells matches.
    #[inline]
    fn any(self, cells: &[Cell; 16]) -> bool {
        // SAFETY: SSE2 is part of the x86_64 baseline.
        #[cfg(target_arch = "x86_64")]
        return unsafe {
            if self.a == self.b {
                sse2::any(cells, self.a, None)
            } else {
                sse2::any(cells, self.a, Some(self.b))
            }
        };
        #[cfg(not(target_arch = "x86_64"))]
        cells.iter().any(|&c| self.matches(c))
    }
}

#[cfg(target_arch = "x86_64")]
mod sse2 {
    use std::arch::x86_64::*;

    use crate::cell::Cell;

    /// Compares the 32-bit lanes of two cells at a time with `a` (and `b`);
    /// lanes 0 and 2 are the cells' contents, the other two are ignored.
    #[inline]
    #[target_feature(enable = "sse2")]
    pub(super) fn any(cells: &[Cell; 16], a: u32, b: Option<u32>) -> bool {
        let a = _mm_set1_epi32(a as i32);
        let b = b.map(|b| _mm_set1_epi32(b as i32));
        let mut hits = _mm_setzero_si128();
        let ptr = cells.as_ptr().cast::<__m128i>();
        for k in 0..8 {
            // SAFETY: 16 cells are 8 x 16 bytes and k < 8; `Cell` is a
            // transparent u64 and the load is unaligned.
            let v = unsafe { _mm_loadu_si128(ptr.add(k)) };
            hits = _mm_or_si128(hits, _mm_cmpeq_epi32(v, a));
            if let Some(b) = b {
                hits = _mm_or_si128(hits, _mm_cmpeq_epi32(v, b));
            }
        }
        _mm_movemask_ps(_mm_castsi128_ps(hits)) & 0b0101 != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Terminal, TerminalOptions};

    #[test]
    fn ascii_scan_agrees_with_the_general_path() {
        const PIECES: &[&str] = &[
            "ab",
            "Ab",
            "a b",
            " ",
            "  ",
            "ba",
            "aB",
            "中",
            "e\u{301}",
            "\u{1f600}",
            "\r\n",
            "\x1b[3C",
            "x",
            "bb",
        ];
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as usize % n
        };
        for _ in 0..300 {
            let cols = 3 + next(10) as u16;
            let mut t = Terminal::new(TerminalOptions {
                cols,
                rows: 4,
                scrollback_lines: 20,
                ..Default::default()
            });
            let input: String = (0..80).map(|_| PIECES[next(PIECES.len())]).collect();
            t.feed(input.as_bytes());
            for needle in ["a", "b", "ab", "ba", "a b", " a", "b ", "  ", "bb a", "x"] {
                for case in [Case::Sensitive, Case::Insensitive] {
                    let fast = Query::new(needle, case).unwrap();
                    let general = Query {
                        ascii: None,
                        ..fast.clone()
                    };
                    let haystack = t.haystack();
                    assert_eq!(
                        haystack.find_all(&fast),
                        haystack.find_all(&general),
                        "{needle:?} {case:?} in {input:?} at {cols} columns"
                    );
                }
            }
        }
    }
}
