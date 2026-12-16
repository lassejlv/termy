//! Row access. A row stores how many leading cells are initialized; the
//! cells past that length are blank whatever the slab holds, so clearing or
//! recycling a row is O(1).

use crate::cell::{Cell, CellFlags};

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct RowMeta {
    /// Initialized cells; the rest of the row is blank.
    pub len: u16,
    /// `WRAPPED` and the row's [`ShellMarks`].
    pub flags: u16,
    /// Exit status recorded with [`ShellMarks::DONE`] (with `HAS_EXIT`).
    pub exit: u8,
    pub size: LineSize,
}

checkpoint!(RowMeta {
    len,
    flags,
    exit,
    size
});

impl RowMeta {
    pub fn valid_display(self, cols: u16) -> bool {
        let width = if self.size.is_double() {
            (cols / 2).max(1)
        } else {
            cols
        };
        self.len <= width
            && self.flags & !(WRAPPED | MARK_BITS) == 0
            && (self.exit == 0 || self.exit_status().is_some())
            && (self.marks().contains(ShellMarks::DONE)
                || self.exit_status().is_none()
                    && !self.marks().contains(ShellMarks::DONE_AT_START))
    }

    /// Has shell marks, BiDi modes or a line size, which [`RowMut::copy_attrs`] copies.
    pub fn has_attrs(self) -> bool {
        self.flags & MARK_BITS != 0 || self.size != LineSize::Single
    }

    pub fn wrapped(self) -> bool {
        self.flags & WRAPPED != 0
    }

    pub fn marks(self) -> ShellMarks {
        ShellMarks(self.flags & ShellMarks::ALL)
    }

    pub fn exit_status(self) -> Option<u8> {
        (self.flags & HAS_EXIT != 0).then_some(self.exit)
    }
}

/// How a row is drawn: VT100 double-width and double-height lines (DECDWL,
/// DECDHL). A double row holds `cols / 2` columns, which renderers draw two
/// cells wide (and, for double height, two rows tall: this row shows the top
/// or the bottom half).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineSize {
    #[default]
    Single,
    DoubleWidth,
    DoubleHeightTop,
    DoubleHeightBottom,
}

checkpoint_enum!(LineSize { 0 => Single, 1 => DoubleWidth, 2 => DoubleHeightTop, 3 => DoubleHeightBottom });

impl LineSize {
    pub fn is_double(self) -> bool {
        self != LineSize::Single
    }
}

/// The line continues on the next row (soft wrap).
const WRAPPED: u16 = 1;
/// `RowMeta::exit` holds an exit status.
const HAS_EXIT: u16 = 1 << 6;
/// The BiDi modes the paragraph starting on the row was written under (`terminal/bidi.rs`).
const BIDI_SHIFT: u16 = 9;
const BIDI_BITS: u16 = 0b1111 << BIDI_SHIFT;
/// The bits [`RowMut::copy_attrs`] copies.
const MARK_BITS: u16 = ShellMarks::ALL | HAS_EXIT | BIDI_BITS;

/// Shell integration marks on a row (OSC 133), set where the cursor was.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShellMarks(u16);

impl ShellMarks {
    pub const NONE: Self = Self(0);
    /// A prompt starts (OSC 133;A).
    pub const PROMPT: Self = Self(1 << 1);
    /// The command line starts (OSC 133;B).
    pub const INPUT: Self = Self(1 << 2);
    /// Command output starts (OSC 133;C).
    pub const OUTPUT: Self = Self(1 << 3);
    /// A command finished (OSC 133;D).
    pub const DONE: Self = Self(1 << 4);
    /// The command finished at the start of the row, after its last line of output.
    pub const DONE_AT_START: Self = Self(1 << 5);
    /// A secondary prompt starts (OSC 133;A or P with k=s or k=c: PS2, continuation lines).
    pub const CONTINUATION: Self = Self(1 << 7);
    /// A mark the program set (OSC 1337 SetMark), for jumping back to.
    pub const BOOKMARK: Self = Self(1 << 8);
    const ALL: u16 = 0b1_1011_1110;

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// Read-only view of one row. A double row shows its first `cols / 2` cells;
/// the ones past them stay stored and come back when it is single again.
#[derive(Clone, Copy, Debug)]
pub struct RowView<'a> {
    cells: &'a [Cell],
    cols: u16,
    meta: RowMeta,
}

impl<'a> RowView<'a> {
    /// A row of `cols` columns; `cells` holds at least its `meta.len` written ones.
    pub(crate) fn new(cells: &'a [Cell], cols: u16, meta: RowMeta) -> Self {
        let mut len = meta.len;
        if meta.size.is_double() {
            len = len.min((cols / 2).max(1));
            // A wide character across the middle (after a resize) is hidden whole.
            if len < meta.len && cells[len as usize - 1].flags().contains(CellFlags::WIDE) {
                len -= 1;
            }
        }
        RowView {
            cells: &cells[..len as usize],
            cols,
            meta,
        }
    }

    /// The initialized cells. Columns from `cells().len()` up to `cols()` are [`Cell::BLANK`].
    pub fn cells(&self) -> &'a [Cell] {
        self.cells
    }

    pub fn cell(&self, x: u16) -> Cell {
        self.cells.get(x as usize).copied().unwrap_or(Cell::BLANK)
    }

    pub fn cols(&self) -> u16 {
        self.cols
    }

    /// The line continues on the next row (it was soft-wrapped).
    pub fn wrapped(&self) -> bool {
        self.meta.wrapped()
    }

    /// Shell integration marks on this row.
    pub fn marks(&self) -> ShellMarks {
        self.meta.marks()
    }

    /// The exit status of the command that finished on this row (OSC 133;D
    /// with a status; 255 stands for 255 and above, and for negative ones).
    pub fn exit_status(&self) -> Option<u8> {
        self.meta.exit_status()
    }

    /// DECDWL/DECDHL: double rows use only their first `cols / 2` cells.
    pub fn line_size(&self) -> LineSize {
        self.meta.size
    }

    /// The BiDi modes of the paragraph that starts on this row, as `terminal/bidi.rs` packs them.
    pub(crate) fn bidi(&self) -> u8 {
        ((self.meta.flags & BIDI_BITS) >> BIDI_SHIFT) as u8
    }

    pub(crate) fn meta(&self) -> RowMeta {
        self.meta
    }

    pub(crate) fn is_blank(&self) -> bool {
        self.cells.iter().all(|c| *c == Cell::BLANK)
    }
}

/// Mutable access to one row.
pub(crate) struct RowMut<'a> {
    cells: &'a mut [Cell],
    meta: &'a mut RowMeta,
}

impl<'a> RowMut<'a> {
    pub fn new(cells: &'a mut [Cell], meta: &'a mut RowMeta) -> Self {
        RowMut { cells, meta }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.meta.len as usize
    }

    pub fn set_wrapped(&mut self, wrapped: bool) {
        self.meta.flags = self.meta.flags & !WRAPPED | if wrapped { WRAPPED } else { 0 };
    }

    /// Adds shell integration marks; `exit` goes with [`ShellMarks::DONE`].
    pub fn add_marks(&mut self, marks: ShellMarks, exit: Option<u8>) {
        self.meta.flags |= marks.0;
        if marks.contains(ShellMarks::DONE) {
            self.meta.flags &= !HAS_EXIT;
            if let Some(exit) = exit {
                self.meta.flags |= HAS_EXIT;
                self.meta.exit = exit;
            }
        }
    }

    /// Copies the shell integration marks, exit status and line size of `meta`.
    pub fn copy_attrs(&mut self, meta: RowMeta) {
        self.meta.flags = self.meta.flags & !MARK_BITS | meta.flags & MARK_BITS;
        self.meta.exit = meta.exit;
        self.meta.size = meta.size;
    }

    /// Clears the shell marks and makes the row single width.
    pub fn clear_attrs(&mut self) {
        self.meta.flags &= !MARK_BITS;
        self.meta.size = LineSize::Single;
    }

    pub fn set_line_size(&mut self, size: LineSize) {
        self.meta.size = size;
    }

    pub fn set_bidi(&mut self, modes: u8) {
        self.meta.flags =
            self.meta.flags & !BIDI_BITS | (u16::from(modes) << BIDI_SHIFT) & BIDI_BITS;
    }

    /// Cells `..end`, materializing blanks past the initialized length.
    #[inline]
    pub fn cells_mut(&mut self, end: usize) -> &mut [Cell] {
        let len = self.len();
        if end > len {
            self.cells[len..end].fill(Cell::BLANK);
            self.meta.len = end as u16;
        }
        &mut self.cells[..end]
    }

    /// Cells `start..end` for the caller to overwrite entirely; only the gap
    /// between the initialized length and `start` is blanked.
    #[inline]
    pub fn cells_for_write(&mut self, start: usize, end: usize) -> &mut [Cell] {
        let len = self.len();
        if start > len {
            self.cells[len..start].fill(Cell::BLANK);
        }
        self.meta.len = self.meta.len.max(end as u16);
        &mut self.cells[start..end]
    }

    /// The cells from `start` to the end of the row, for the caller to overwrite a
    /// prefix of and then report with [`RowMut::wrote`]. Blanks the gap between
    /// the initialized length and `start`.
    #[inline]
    pub fn tail_from(&mut self, start: usize) -> &mut [Cell] {
        let len = self.len();
        if start > len {
            self.cells[len..start].fill(Cell::BLANK);
            self.meta.len = start as u16;
        }
        &mut self.cells[start..]
    }

    /// Records that the cells before `end` hold written content.
    #[inline]
    pub fn wrote(&mut self, end: usize) {
        self.meta.len = self.meta.len.max(end as u16);
    }

    /// After overwriting the cells before `x`, blanks a wide-character spacer
    /// at `x` whose first half was overwritten.
    #[inline]
    pub fn clear_orphan_spacer(&mut self, x: usize) {
        if x < self.len() && self.cells[x].flags().contains(CellFlags::WIDE_SPACER) {
            self.cells[x] = Cell::new(0, self.cells[x].style(), CellFlags::EMPTY);
        }
    }

    /// Blanks the whole row and clears its wrap flag, marks and line size.
    pub fn clear(&mut self, blank: Cell) {
        self.meta.flags = 0;
        self.meta.size = LineSize::Single;
        if blank == Cell::BLANK {
            self.meta.len = 0;
        } else {
            self.cells.fill(blank);
            self.meta.len = self.cells.len() as u16;
        }
    }

    /// Fills `start..end` with `blank`.
    pub fn erase(&mut self, start: usize, end: usize, blank: Cell) {
        if start >= end {
            return;
        }
        self.split_wide(start);
        self.split_wide(end);
        if blank == Cell::BLANK && end >= self.len() {
            self.meta.len = self.meta.len.min(start as u16);
        } else {
            self.cells_mut(end)[start..end].fill(blank);
        }
    }

    /// Fills the cells of `start..end` that are not protected (DECSEL/DECSED).
    pub fn erase_unprotected(&mut self, start: usize, end: usize, blank: Cell) {
        let end = end.min(self.len());
        for x in start..end {
            if !self.cells[x].flags().contains(CellFlags::PROTECTED) {
                self.split_wide(x);
                self.split_wide(x + 1);
                self.cells[x] = blank;
            }
        }
    }

    /// Makes column `x` a character boundary: when it holds the second half of a
    /// wide character, both halves are cleared (keeping their style).
    #[inline]
    pub fn split_wide(&mut self, x: usize) {
        if x > 0 && x < self.len() && self.cells[x].flags().contains(CellFlags::WIDE_SPACER) {
            self.cells[x - 1] = Cell::new(0, self.cells[x - 1].style(), CellFlags::EMPTY);
            self.cells[x] = Cell::new(0, self.cells[x].style(), CellFlags::EMPTY);
        }
    }

    /// ICH: shifts `x..end` right by `n`, dropping cells pushed past `end`, and fills the gap with `blank`.
    pub fn insert_blanks(&mut self, x: usize, n: usize, end: usize, blank: Cell) {
        let n = n.min(end - x);
        self.split_wide(x);
        self.split_wide(end - n);
        let cells = self.cells_mut(end);
        cells.copy_within(x..end - n, x + n);
        cells[x..x + n].fill(blank);
    }

    /// DCH: removes `n` cells at `x`, shifting `x + n..end` left and filling the tail with `blank`.
    pub fn delete_cells(&mut self, x: usize, n: usize, end: usize, blank: Cell) {
        let n = n.min(end - x);
        self.split_wide(x);
        self.split_wide(x + n);
        let cells = self.cells_mut(end);
        cells.copy_within(x + n..end, x);
        cells[end - n..end].fill(blank);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::StyleId;

    fn ch(c: char) -> Cell {
        Cell::new(c as u32, StyleId::DEFAULT, CellFlags::EMPTY)
    }

    fn text(cells: &[Cell], meta: RowMeta) -> String {
        let view = RowView::new(cells, cells.len() as u16, meta);
        (0..view.cols())
            .map(|x| view.cell(x).char().unwrap_or('.'))
            .collect()
    }

    #[test]
    fn erase_to_end_truncates_without_writing() {
        let mut cells = [ch('x'); 6];
        let mut meta = RowMeta {
            len: 6,
            ..RowMeta::default()
        };
        let mut row = RowMut::new(&mut cells, &mut meta);
        row.erase(2, 6, Cell::BLANK);
        assert_eq!(row.len(), 2);
        assert_eq!(cells[3], ch('x'));
        assert_eq!(text(&cells, meta), "xx....");
    }

    #[test]
    fn materializes_blanks_before_writing() {
        let mut cells = [ch('x'); 6];
        let mut meta = RowMeta::default();
        let mut row = RowMut::new(&mut cells, &mut meta);
        row.cells_mut(4)[3] = ch('a');
        assert_eq!(text(&cells, meta), "...a..");
    }

    #[test]
    fn insert_and_delete() {
        let mut cells = [Cell::BLANK; 6];
        let mut meta = RowMeta::default();
        let mut row = RowMut::new(&mut cells, &mut meta);
        for (i, c) in "abcdef".chars().enumerate() {
            row.cells_mut(i + 1)[i] = ch(c);
        }
        row.insert_blanks(1, 2, 5, Cell::BLANK);
        row.delete_cells(0, 1, 6, Cell::BLANK);
        assert_eq!(text(&cells, meta), "..bcf.");
    }

    #[test]
    fn splitting_a_wide_char_clears_both_halves() {
        let mut cells = [ch('a'); 4];
        cells[1] = Cell::new('中' as u32, StyleId(3), CellFlags::WIDE);
        cells[2] = Cell::new(0, StyleId(3), CellFlags::WIDE_SPACER);
        let mut meta = RowMeta {
            len: 4,
            ..RowMeta::default()
        };
        let mut row = RowMut::new(&mut cells, &mut meta);
        row.erase(2, 3, Cell::BLANK);
        assert_eq!(cells[1], Cell::new(0, StyleId(3), CellFlags::EMPTY));
        assert_eq!(text(&cells, meta), "a..a");
    }
}
