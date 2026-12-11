//! Regular expressions over the haystack: a cursor that reads a logical line (soft-wrapped
//! rows together) as code points with their cells, the leftmost-first, non-overlapping
//! iteration of matches along a line, and the skip to the next cell where the pattern's
//! literal prefix could start.

use super::super::{Haystack, Match, fold_char};
use super::compile::Program;
use super::vm::Vm;
use crate::cell::{Cell, CellFlags};
use crate::grid::RowView;

/// One code point of a line and the cell it belongs to.
#[derive(Clone, Copy, Debug)]
pub(super) struct Unit {
    pub c: char,
    /// Row index and column of its cell.
    pub at: (usize, u16),
    /// It is the first code point of its cell: a match may start before it and end after
    /// the one before it.
    pub first: bool,
}

/// A position in a logical line, read code point by code point.
#[derive(Clone, Copy)]
pub(super) struct Cursor<'h> {
    hay: Haystack<'h>,
    /// The line's first and last rows.
    first_row: usize,
    last_row: usize,
    index: usize,
    row: RowView<'h>,
    /// Cells of `row` that hold text.
    n: usize,
    x: usize,
    /// Byte offset into the current cell's cluster.
    sub: usize,
    /// The code point before the position, `None` at the line's start.
    prev: Option<char>,
    /// The last skip found the whole prefix at the position, no cluster in it.
    exact: bool,
}

impl<'h> Cursor<'h> {
    /// At the start of the logical line whose rows are `first..=last`.
    pub fn new(hay: Haystack<'h>, first: usize, last: usize) -> Self {
        let (row, n) = hay.row_cells(first);
        Cursor {
            hay,
            first_row: first,
            last_row: last,
            index: first,
            row,
            n,
            x: 0,
            sub: 0,
            prev: None,
            exact: false,
        }
    }

    /// At the start of cell `(index, x)` of the same line, whose row and text length are
    /// `row` and `n`.
    fn seek(&mut self, index: usize, (row, n): (RowView<'h>, usize), x: usize) {
        (self.row, self.n) = (row, n);
        self.index = index;
        self.x = x;
        self.sub = 0;
        self.prev = self.char_before();
    }

    pub fn prev(&self) -> Option<char> {
        self.prev
    }

    /// The last skip landed on the program's whole prefix (every code point of it a cell).
    pub fn exact(&self) -> bool {
        self.exact
    }

    /// Moves past spacers and row ends to the next cell with text; false at the line's end.
    fn settle(&mut self) -> bool {
        loop {
            if self.x == self.n {
                if self.index == self.last_row {
                    return false;
                }
                self.index += 1;
                (self.row, self.n) = self.hay.row_cells(self.index);
                self.x = 0;
                continue;
            }
            let cell = self.row.cell(self.x as u16);
            if cell
                .flags()
                .intersects(CellFlags::WIDE_SPACER.union(CellFlags::WRAP_SPACER))
            {
                self.x += 1;
                continue;
            }
            return true;
        }
    }

    pub fn peek(&mut self) -> Option<Unit> {
        if !self.settle() {
            return None;
        }
        let cell = self.row.cell(self.x as u16);
        let c = match self.hay.cluster(cell) {
            Some(cluster) => cluster[self.sub..].chars().next().unwrap_or(' '),
            None => cell.char().unwrap_or(' '),
        };
        Some(Unit {
            c,
            at: (self.index, self.x as u16),
            first: self.sub == 0,
        })
    }

    /// Steps past the code point `peek` returned.
    pub fn advance(&mut self, unit: Unit) {
        self.prev = Some(unit.c);
        let cell = self.row.cell(self.x as u16);
        if let Some(cluster) = self.hay.cluster(cell) {
            self.sub += unit.c.len_utf8();
            if self.sub < cluster.len() {
                return;
            }
        }
        self.sub = 0;
        self.x += 1;
    }

    /// The last code point before the start of the current cell, or `None` at the line's
    /// start.
    fn char_before(&self) -> Option<char> {
        let (mut index, mut x) = (self.index, self.x);
        let mut row = self.row;
        loop {
            if x == 0 {
                if index == self.first_row {
                    return None;
                }
                index -= 1;
                let n;
                (row, n) = self.hay.row_cells(index);
                x = n;
                continue;
            }
            x -= 1;
            let cell = row.cell(x as u16);
            if cell
                .flags()
                .intersects(CellFlags::WIDE_SPACER.union(CellFlags::WRAP_SPACER))
            {
                continue;
            }
            return Some(match self.hay.cluster(cell) {
                Some(cluster) => cluster.chars().next_back().unwrap_or(' '),
                None => cell.char().unwrap_or(' '),
            });
        }
    }

    /// Moves to the next cell (this one included, when at its start) where a match could
    /// start, by the program's literal prefixes or its first code points; false when the line
    /// has none. Stays when the program gives nothing to skip by.
    pub fn skip(&mut self, program: &Program) -> bool {
        self.exact = false;
        match program.prefixes.as_slice() {
            [prefix] => self.skip_to(prefix, program.prefix_fold),
            _ if program.first.is_some() => self.skip_by(program),
            _ => true,
        }
    }

    /// Cell by cell to one whose code point may start a match and where one of the
    /// prefixes (if any) could start.
    fn skip_by(&mut self, program: &Program) -> bool {
        if self.sub > 0 {
            self.sub = 0;
            self.x += 1;
        }
        let spacers = CellFlags::WIDE_SPACER.union(CellFlags::WRAP_SPACER);
        let (mut index, mut x) = (self.index, self.x);
        loop {
            let (row, n) = self.hay.row_cells(index);
            let cells = row.cells();
            while x < n {
                let cell = cells.get(x).copied().unwrap_or(Cell::BLANK);
                let flags = cell.flags();
                let hit = if flags.contains(CellFlags::GRAPHEME) {
                    true
                } else {
                    !flags.intersects(spacers) && program.may_start_content(cell.content())
                };
                if hit
                    && (program.prefixes.is_empty()
                        || program.prefixes.iter().any(|p| {
                            self.prefix_at((index, row, n), x, p, program.prefix_fold)
                                .is_some()
                        }))
                {
                    self.seek(index, (row, n), x);
                    return true;
                }
                x += 1;
            }
            if index == self.last_row {
                return false;
            }
            index += 1;
            x = 0;
        }
    }

    /// Moves to the next cell (this one included, when at its start) where `prefix` could
    /// start; false when the line has none. A cluster always could: the code points of the
    /// cell are left to the matcher.
    fn skip_to(&mut self, prefix: &[u8], fold: bool) -> bool {
        if self.sub > 0 {
            self.sub = 0;
            self.x += 1;
        }
        let first = Candidate::new(prefix[0], fold);
        let (mut index, mut x) = (self.index, self.x);
        loop {
            let (row, n) = self.hay.row_cells(index);
            let cells = &row.cells()[..n.min(row.cells().len())];
            while x < cells.len() {
                let block = (x + 16).min(cells.len());
                let any = match cells.get(x..x + 16) {
                    Some(window) => first.any(window.try_into().unwrap()),
                    None => cells[x..block].iter().any(|&c| first.matches(c)),
                };
                if any {
                    for (col, &cell) in cells.iter().enumerate().take(block).skip(x) {
                        if first.matches(cell)
                            && let Some(exact) = self.prefix_at((index, row, n), col, prefix, fold)
                        {
                            self.seek(index, (row, n), col);
                            self.exact = exact;
                            return true;
                        }
                    }
                }
                x = block;
            }
            if prefix[0] == b' ' {
                // Columns past the written part of a row that continues are spaces.
                for col in cells.len().max(x)..n {
                    if let Some(exact) = self.prefix_at((index, row, n), col, prefix, fold) {
                        self.seek(index, (row, n), col);
                        self.exact = exact;
                        return true;
                    }
                }
            }
            if index == self.last_row {
                return false;
            }
            index += 1;
            x = 0;
        }
    }

    /// Whether `prefix` could start at cell `x` of a row (its index, view and text length):
    /// `None` on a mismatch, `Some(true)` when it is there, `Some(false)` when it reaches a
    /// cluster first (the matcher decides).
    fn prefix_at(
        &self,
        (mut index, mut row, mut n): (usize, RowView<'h>, usize),
        mut x: usize,
        prefix: &[u8],
        fold: bool,
    ) -> Option<bool> {
        for &want in prefix {
            loop {
                if x == n {
                    if index == self.last_row {
                        return None;
                    }
                    index += 1;
                    (row, n) = self.hay.row_cells(index);
                    x = 0;
                    continue;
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
            let cell = row.cell(x as u16);
            if cell.flags().contains(CellFlags::GRAPHEME) {
                return Some(false);
            }
            let c = cell.char().unwrap_or(' ');
            let c = if fold { fold_char(c) } else { c };
            if c != want as char {
                return None;
            }
            x += 1;
        }
        Some(true)
    }
}

/// Cells that may start a match: the prefix's first byte (both cases when folded, and the
/// Kelvin sign, which folds to `k`), or any cluster.
#[derive(Clone, Copy)]
struct Candidate {
    a: u32,
    b: u32,
    c: u32,
}

impl Candidate {
    fn new(byte: u8, fold: bool) -> Self {
        let (a, b, c) = match byte {
            b' ' => (0x20, 0, 0),
            b'k' if fold => (u32::from(b'k'), u32::from(b'K'), 0x212a),
            b'a'..=b'z' if fold => {
                let upper = u32::from(byte.to_ascii_uppercase());
                (u32::from(byte), upper, upper)
            }
            _ => (u32::from(byte), u32::from(byte), u32::from(byte)),
        };
        Candidate { a, b, c }
    }

    #[inline]
    fn matches(self, cell: Cell) -> bool {
        let content = cell.content();
        content == self.a
            || content == self.b
            || content == self.c
            || cell.flags().contains(CellFlags::GRAPHEME)
    }

    /// Whether any of 16 cells matches.
    #[inline]
    fn any(self, cells: &[Cell; 16]) -> bool {
        #[cfg(target_arch = "x86_64")]
        // SAFETY: SSE2 is part of the x86_64 baseline.
        return unsafe { sse2::any(cells, self.a, self.b, self.c) };
        #[cfg(not(target_arch = "x86_64"))]
        cells.iter().any(|&c| self.matches(c))
    }
}

#[cfg(target_arch = "x86_64")]
mod sse2 {
    use std::arch::x86_64::*;

    use crate::cell::{Cell, CellFlags};

    /// Lanes 0 and 2 of each pair of cells are their contents, compared with `a`, `b` and
    /// `c`; lanes 1 and 3 hold the flags, tested for `GRAPHEME`.
    #[inline]
    #[target_feature(enable = "sse2")]
    pub(super) fn any(cells: &[Cell; 16], a: u32, b: u32, c: u32) -> bool {
        let (a, b, c) = (
            _mm_set1_epi32(a as i32),
            _mm_set1_epi32(b as i32),
            _mm_set1_epi32(c as i32),
        );
        let bit = (u32::from(CellFlags::GRAPHEME.0) << 16) as i32;
        let grapheme = _mm_set_epi32(bit, 0, bit, 0);
        let mut hits = _mm_setzero_si128();
        let mut clusters = _mm_setzero_si128();
        let ptr = cells.as_ptr().cast::<__m128i>();
        for k in 0..8 {
            // SAFETY: 16 cells are 8 x 16 bytes and k < 8; `Cell` is a transparent u64 and
            // the load is unaligned.
            let v = unsafe { _mm_loadu_si128(ptr.add(k)) };
            let eq = _mm_or_si128(
                _mm_or_si128(_mm_cmpeq_epi32(v, a), _mm_cmpeq_epi32(v, b)),
                _mm_cmpeq_epi32(v, c),
            );
            hits = _mm_or_si128(hits, eq);
            clusters = _mm_or_si128(clusters, _mm_and_si128(v, grapheme));
        }
        let content = _mm_movemask_ps(_mm_castsi128_ps(hits)) & 0b0101 != 0;
        let none = _mm_movemask_ps(_mm_castsi128_ps(_mm_cmpeq_epi32(
            clusters,
            _mm_setzero_si128(),
        ))) == 0b1111;
        content || !none
    }
}

impl<'h> Haystack<'h> {
    /// The rows of the logical line around row `index`: its first and last.
    pub(in crate::search) fn line_around(&self, index: usize) -> (usize, usize) {
        let mut first = index;
        while first > 0 && self.grid.line(first - 1).wrapped() {
            first -= 1;
        }
        let total = self.grid.total_lines();
        let mut last = index;
        while last + 1 < total && self.grid.line(last).wrapped() {
            last += 1;
        }
        (first, last)
    }

    /// The matches on the logical line `first..=last`, in order, as long as `keep` says to
    /// go on; false when the search ran out of work.
    pub(in crate::search) fn regex_line(
        &self,
        vm: &mut Vm<'_>,
        (first, last): (usize, usize),
        mut keep: impl FnMut(Match) -> bool,
    ) -> bool {
        let mut cursor = Cursor::new(*self, first, last);
        loop {
            let Some(found) = vm.run(&mut cursor) else {
                return !vm.spent();
            };
            if let Some(m) = found.matched(self)
                && !keep(m)
            {
                return true;
            }
            // Leftmost-first, non-overlapping: the next search starts where this one ended,
            // or a cell later after an empty match.
            cursor = found.resume;
            if found.empty {
                let Some(unit) = cursor.peek() else {
                    return true;
                };
                cursor.advance(unit);
                while cursor.peek().is_some_and(|u| !u.first) {
                    let unit = cursor.peek().unwrap();
                    cursor.advance(unit);
                }
            }
        }
    }
}
