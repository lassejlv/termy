//! Search over scrollback and screen, for literal text or a regular expression ([`regex`]).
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

mod regex;

use crate::cell::{Cell, CellFlags};
use crate::grid::{Grid, RowView};
use crate::intern::Interner;
use std::ops::Range;

use regex::Regex;
pub use regex::RegexError;
use regex::vm::Vm;

/// A cell position: `line` counts every line the screen has had, scrollback
/// included (see [`crate::Terminal::lines`]); `col` is a column.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Point {
    pub line: u64,
    pub col: u16,
}

checkpoint!(Point { line, col });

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

/// A prepared search: a piece of text, or a regular expression.
#[derive(Clone, Debug)]
pub struct Query {
    /// The text as code points, folded when `fold`.
    chars: Vec<char>,
    /// KMP fallback lengths for overlapping literal matches.
    prefix: Vec<usize>,
    fold: bool,
    /// The text as bytes when it is all printable ASCII (folded when `fold`).
    ascii: Option<Vec<u8>>,
    /// A regular expression instead of text.
    regex: Option<Box<Regex>>,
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
            .all(|c| (' '..='~').contains(c) && !(fold && *c == 'k'))
            .then(|| chars.iter().map(|&c| c as u8).collect());
        Some(Query {
            prefix: prefixes(&chars),
            chars,
            fold,
            ascii,
            regex: None,
        })
    }

    /// A regular expression (see the search section of `ARCHITECTURE.md`). `Smart` case is insensitive
    /// unless a literal in the pattern has an uppercase letter; `(?i)` and `(?-i)` change it
    /// inside the pattern. An empty pattern is an error.
    pub fn regex(pattern: &str, case: Case) -> Result<Query, RegexError> {
        let fold = match case {
            Case::Sensitive => Some(false),
            Case::Insensitive => Some(true),
            Case::Smart => None,
        };
        let regex = Regex::new(pattern, fold)?;
        // Plain text that can't overlap itself has the same matches as a literal search,
        // which is faster.
        if let Some((text, fold)) = &regex.literal {
            let chars: Vec<char> = text.chars().collect();
            if prefixes(&chars).last() == Some(&0) {
                let case = if *fold {
                    Case::Insensitive
                } else {
                    Case::Sensitive
                };
                return Ok(Query::new(text, case).expect("a literal is not empty"));
            }
        }
        Ok(Query {
            chars: Vec::new(),
            prefix: Vec::new(),
            fold: false,
            ascii: None,
            regex: Some(Box::new(regex)),
        })
    }
}

fn prefixes(chars: &[char]) -> Vec<usize> {
    let mut prefix = vec![0; chars.len()];
    let mut n = 0;
    for i in 1..chars.len() {
        while n > 0 && chars[i] != chars[n] {
            n = prefix[n - 1];
        }
        n += usize::from(chars[i] == chars[n]);
        prefix[i] = n;
    }
    prefix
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
#[derive(Clone, Copy)]
pub(crate) struct Haystack<'a> {
    pub grid: &'a Grid,
    pub graphemes: &'a Interner<String>,
}

impl<'a> Haystack<'a> {
    /// The first match after `from` (`Forward`) or the last one before it
    /// (`Backward`); without `from`, from the first or last line.
    ///
    /// Literal searches stop at the first qualifying match going forward;
    /// backwards they scan bounded groups of rows, newest group first.
    pub fn find(&self, query: &Query, from: Option<Point>, direction: Direction) -> Option<Match> {
        if let Some(regex) = &query.regex {
            return self.find_regex(regex, from, direction);
        }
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
        let mut pick = None;
        if direction == Direction::Forward {
            self.literal_matches(start_index..total, query, |m| {
                if from.is_none_or(|p| m.start > p) {
                    pick = Some(m);
                    return false;
                }
                true
            });
        } else {
            let mut end = start_index + 1;
            let mut chunk = 1;
            while end > 0 && pick.is_none() {
                let first = end.saturating_sub(chunk);
                self.literal_matches(first..end, query, |m| {
                    if from.is_some_and(|p| m.start >= p) {
                        return false;
                    }
                    pick = Some(m);
                    true
                });
                end = first;
                chunk = chunk.saturating_mul(2);
            }
        }
        pick
    }

    /// The first regex match after `from` or the last one before it: the logical line
    /// around `from` is searched whole (matches depend on where earlier ones ended), then
    /// the lines after or before it.
    fn find_regex(
        &self,
        regex: &Regex,
        from: Option<Point>,
        direction: Direction,
    ) -> Option<Match> {
        let total = self.grid.total_lines();
        if total == 0 {
            return None;
        }
        let origin = self.grid.first_line();
        let index = match from {
            Some(p) if p.line < origin => 0,
            Some(p) => ((p.line - origin) as usize).min(total - 1),
            None if direction == Direction::Forward => 0,
            None => total - 1,
        };
        let mut vm = Vm::new(&regex.program);
        let mut line = self.line_around(index);
        loop {
            let mut pick = None;
            self.regex_line(&mut vm, line, |m| match direction {
                Direction::Forward if from.is_none_or(|p| m.start > p) => {
                    pick = Some(m);
                    false
                }
                Direction::Forward => true,
                Direction::Backward if from.is_none_or(|p| m.start < p) => {
                    pick = Some(m);
                    true
                }
                Direction::Backward => false,
            });
            if pick.is_some() || vm.spent() {
                return pick;
            }
            line = match direction {
                Direction::Forward if line.1 + 1 < total => self.line_around(line.1 + 1),
                Direction::Backward if line.0 > 0 => self.line_around(line.0 - 1),
                _ => return None,
            };
        }
    }

    /// Every match, oldest first.
    pub fn find_all(&self, query: &Query) -> Vec<Match> {
        let mut found = Vec::new();
        self.visit(query, 0..self.grid.total_lines(), |m| {
            found.push(m);
            true
        });
        found
    }

    /// Count newest first, until the display limit and the current match have
    /// both been reached. The ordinal is exact even beyond the display limit.
    pub fn rank(&self, query: &Query, current: Match, limit: usize) -> (usize, usize) {
        let mut count = 0;
        let mut newer = 0;
        let mut found = false;
        let mut end = self.grid.total_lines();
        let mut chunk = 128;
        let mut vm = query.regex.as_ref().map(|r| Vm::new(&r.program));
        while end != 0 && (!found || count < limit) {
            let mut record = |m: Match| {
                count += 1;
                newer += usize::from(m.start > current.start);
                found |= m == current;
                true
            };
            if let Some(vm) = &mut vm {
                let line = self.line_around(end - 1);
                if !self.regex_line(vm, line, &mut record) {
                    break;
                }
                end = line.0;
            } else {
                let start = end.saturating_sub(chunk);
                self.literal_matches(start..end, query, record);
                end = start;
                chunk = chunk.saturating_mul(2);
            }
        }
        (if found { newer + 1 } else { 0 }, count.min(limit))
    }

    /// Include enough preceding text for matches which wrap into the viewport.
    /// A literal needs at most k-1 non-spacer cells, a regex the whole line.
    pub fn first_candidate(&self, query: &Query, mut top: usize) -> usize {
        let mut remaining = query.chars.len().saturating_sub(1);
        while top > 0
            && (query.regex.is_some() || remaining > 0)
            && self.grid.meta(top - 1).wrapped()
        {
            top -= 1;
            if query.regex.is_none() {
                let row = self.grid.line(top);
                for col in (0..row.cols()).rev() {
                    if !row
                        .cell(col)
                        .flags()
                        .intersects(CellFlags::WIDE_SPACER.union(CellFlags::WRAP_SPACER))
                    {
                        remaining -= 1;
                        if remaining == 0 {
                            break;
                        }
                    }
                }
            }
        }
        top
    }

    /// Visit matches starting on these rows. For regexes, start at a logical
    /// line boundary and share one VM work budget across all rows.
    pub fn visit(&self, query: &Query, rows: Range<usize>, mut keep: impl FnMut(Match) -> bool) {
        let total = self.grid.total_lines();
        if let Some(regex) = &query.regex {
            let mut vm = Vm::new(&regex.program);
            let mut first = rows.start;
            while first < rows.end {
                let mut last = first;
                while last + 1 < total && self.grid.meta(last).wrapped() {
                    last += 1;
                }
                let mut more = true;
                if !self.regex_line(&mut vm, (first, last), |m| {
                    more = m.start.line < self.grid.first_line() + rows.end as u64 && keep(m);
                    more
                }) || !more
                {
                    break;
                }
                first = last + 1;
            }
        } else {
            self.literal_matches(rows, query, keep);
        }
    }

    /// Row `index` and how many of its cells hold text: all of them when its
    /// line continues on the next row.
    fn row_cells(&self, index: usize) -> (RowView<'a>, usize) {
        let grid: &'a Grid = self.grid;
        let row = grid.line(index);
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

    fn literal_matches(&self, rows: Range<usize>, query: &Query, keep: impl FnMut(Match) -> bool) {
        match query.ascii.as_deref() {
            Some(needle) if needle.len() <= 16 => {
                self.ascii_matches(rows, needle, query.fold, keep)
            }
            _ => self.text_matches(rows, query, keep),
        }
    }

    /// Printable ASCII text, matched cell by cell straight from the grid.
    fn ascii_matches(
        &self,
        rows: Range<usize>,
        needle: &[u8],
        fold: bool,
        mut keep: impl FnMut(Match) -> bool,
    ) {
        let first = Candidate::new(needle[0], fold);
        let mut scratch = Vec::new();
        for index in rows {
            let row = self.grid.line_in(index, &mut scratch);
            let n = if self.continues(index, row) {
                row.cols() as usize
            } else {
                row.cells().len()
            };
            let cells = &row.cells()[..n.min(row.cells().len())];
            #[cfg(target_arch = "x86_64")]
            if index >= self.grid.cold_lines() && index + 4 < self.grid.total_lines() {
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
                            && !keep(Match {
                                start: self.point(index, x),
                                end: self.point(end.0, end.1),
                            })
                        {
                            return;
                        }
                    }
                }
                start = block;
            }
            if needle[0] == b' ' {
                for x in cells.len()..cells.len() + blank_tail {
                    if let Some(end) = self.ascii_rest((index, row, n), x, needle, fold)
                        && !keep(Match {
                            start: self.point(index, x),
                            end: self.point(end.0, end.1),
                        })
                    {
                        return;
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

    /// Stream code points through the prefix automaton, retaining only the
    /// last needle's worth of cell boundaries, even across many soft wraps.
    fn text_matches(&self, rows: Range<usize>, query: &Query, mut keep: impl FnMut(Match) -> bool) {
        let k = query.chars.len();
        let mut starts = vec![None; k];
        let mut matched = 0;
        let mut next = 0;
        let mut tail = k - 1;
        let mut scratch = Vec::new();
        for index in rows.start..self.grid.total_lines() {
            if index >= rows.end && matched == 0 {
                break;
            }
            let row = self.grid.line_in(index, &mut scratch);
            let wraps = self.continues(index, row);
            let n = if wraps {
                row.cols() as usize
            } else {
                row.cells().len()
            };
            for x in 0..n {
                let cell = row.cell(x as u16);
                if cell
                    .flags()
                    .intersects(CellFlags::WIDE_SPACER.union(CellFlags::WRAP_SPACER))
                {
                    continue;
                }
                let point = self.point(index, x);
                let mut push = |c: char, first: bool, last: bool| {
                    if index >= rows.end {
                        if tail == 0 {
                            return false;
                        }
                        tail -= 1;
                    }
                    let c = if query.fold { fold_char(c) } else { c };
                    starts[next] = (first && index < rows.end).then_some(point);
                    next += 1;
                    if next == k {
                        next = 0;
                    }
                    while matched > 0 && c != query.chars[matched] {
                        matched = query.prefix[matched - 1];
                    }
                    matched += usize::from(c == query.chars[matched]);
                    if matched == k {
                        matched = query.prefix[k - 1];
                        if last && let Some(start) = starts[next] {
                            return keep(Match { start, end: point });
                        }
                    }
                    true
                };
                if let Some(cluster) = self.cluster(cell) {
                    for (i, c) in cluster.char_indices() {
                        if !push(c, i == 0, i + c.len_utf8() == cluster.len()) {
                            return;
                        }
                    }
                } else if !push(cell.char().unwrap_or(' '), true, true) {
                    return;
                }
            }
            if !wraps {
                matched = 0;
            }
        }
    }

    fn cluster(&self, cell: Cell) -> Option<&'a str> {
        if !cell.flags().contains(CellFlags::GRAPHEME) {
            return None;
        }
        let graphemes: &'a Interner<String> = self.graphemes;
        Some(
            graphemes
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
