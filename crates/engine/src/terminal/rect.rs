//! Rectangular areas and columns (VT420 and up): DECCRA copy, DECFRA fill, DECERA and DECSERA
//! erase, DECCARA and DECRARA attribute changes under DECSACE, the DECRQCRA checksum (with
//! xterm's XTCHECKSUM), and DECIC / DECDC / DECBI / DECFI column editing. Coordinates are
//! 1-based, relative to the margins in origin mode, and clipped to the page; there is one page.

use super::Terminal;
use crate::cell::{Cell, CellFlags};
use crate::parser::Params;
use crate::style::{Attrs, Underline};

/// A rectangle of screen cells, inclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Rect {
    pub top: u16,
    pub left: u16,
    pub bottom: u16,
    pub right: u16,
}

/// DECCARA and DECRARA attributes, by SGR number.
const CHANGEABLE: [(u16, Attrs); 7] = [
    (1, Attrs::BOLD),
    (2, Attrs::FAINT),
    (3, Attrs::ITALIC),
    (5, Attrs::BLINK),
    (7, Attrs::INVERSE),
    (8, Attrs::INVISIBLE),
    (9, Attrs::STRIKE),
];

impl Terminal {
    /// The rectangle in parameters `first` to `first + 3` (top, left, bottom, right);
    /// `None` when it is empty.
    pub(super) fn rect(&self, params: &Params, first: usize) -> Option<Rect> {
        self.corners(params, first)
            .filter(|r| r.top <= r.bottom && r.left <= r.right)
    }

    /// The corners in parameters `first` to `first + 3`, unchecked.
    fn corners(&self, params: &Params, first: usize) -> Option<Rect> {
        let get = |i: usize| params.get(first + i).filter(|&v| v > 0);
        let (origin, m) = (self.modes.origin, self.margins);
        let (oy, ox) = if origin { (m.top, m.left) } else { (0, 0) };
        let (max_y, max_x) = if origin {
            (m.bottom, m.right)
        } else {
            (self.rows() - 1, self.cols() - 1)
        };
        let at = |v: Option<u16>, offset: u16, default: u16, max: u16| {
            v.map_or(default, |v| (v - 1).saturating_add(offset))
                .min(max)
        };
        Some(Rect {
            top: at(get(0), oy, oy, max_y),
            left: at(get(1), ox, ox, max_x),
            bottom: at(get(2), oy, max_y, max_y),
            right: at(get(3), ox, max_x, max_x),
        })
    }

    /// DECCRA `CSI Pts;Pls;Pbs;Prs;Pps;Ptd;Pld;Ppd $ v`.
    pub(super) fn copy_rect(&mut self, params: &Params) {
        let Some(src) = self.rect(params, 0) else {
            return;
        };
        // Only the destination's top-left corner is given.
        let Some(dst) = self.corners(params, 5) else {
            return;
        };
        let (max_y, max_x) = (self.rows() - 1, self.cols() - 1);
        let rows = (src.bottom - src.top).min(max_y - dst.top);
        let cols = (src.right - src.left).min(max_x - dst.left) as usize + 1;
        let copied: Vec<Vec<Cell>> = (0..=rows)
            .map(|dy| {
                let row = self.grid.row(src.top + dy);
                (0..cols).map(|dx| row.cell(src.left + dx as u16)).collect()
            })
            .collect();
        for (dy, cells) in copied.into_iter().enumerate() {
            let y = dst.top + dy as u16;
            let x = dst.left as usize;
            let mut row = self.grid.row_mut(y);
            row.split_wide(x);
            row.split_wide(x + cols);
            row.cells_for_write(x, x + cols).copy_from_slice(&cells);
            self.mark_row(y);
        }
    }

    /// DECFRA `CSI Pch;Pt;Pl;Pb;Pr $ x`: the character in the pen's rendition.
    pub(super) fn fill_rect(&mut self, params: &Params) {
        let ch = params.get(0).unwrap_or(0) as u32;
        if !matches!(ch, 0x20..=0x7e | 0xa0..=0xff) {
            return;
        }
        let Some(r) = self.rect(params, 1) else {
            return;
        };
        let cell = self.pen_cell().with(ch, CellFlags::EMPTY);
        self.write_rect(r, |_| cell);
    }

    /// DECERA `CSI Pt;Pl;Pb;Pr $ z` and DECSERA `CSI Pt;Pl;Pb;Pr $ {` (unprotected cells).
    pub(super) fn erase_rect(&mut self, params: &Params, selective: bool) {
        let Some(r) = self.rect(params, 0) else {
            return;
        };
        let blank = self.blank();
        self.write_rect(r, |old| {
            if selective && old.flags().contains(CellFlags::PROTECTED) {
                old
            } else {
                blank
            }
        });
    }

    fn write_rect(&mut self, r: Rect, mut f: impl FnMut(Cell) -> Cell) {
        let (x0, x1) = (r.left as usize, r.right as usize + 1);
        for y in r.top..=r.bottom {
            let mut row = self.grid.row_mut(y);
            row.split_wide(x0);
            row.split_wide(x1);
            for cell in row.cells_for_write(x0, x1) {
                *cell = f(*cell);
            }
            self.mark_row(y);
        }
    }

    /// DECSACE `CSI Ps * x`: 2 makes DECCARA and DECRARA work on the rectangle, 0 and 1 on
    /// the stream of cells from its first to its last corner.
    pub(super) fn select_attribute_extent(&mut self, ps: u16) {
        self.modes.rect_extent = ps == 2;
    }

    /// DECCARA `CSI Pt;Pl;Pb;Pr;Ps.. $ r` (`reverse`: DECRARA `$ t`).
    pub(super) fn change_rect_attributes(&mut self, params: &Params, reverse: bool) {
        let rect = self.modes.rect_extent;
        // A stream may end left of where it starts, on a later row.
        let Some(r) = self
            .corners(params, 0)
            .filter(|r| r.top <= r.bottom && (r.left <= r.right || !rect && r.top < r.bottom))
        else {
            return;
        };
        let codes: Vec<u16> = params.iter().skip(4).map(|g| g[0] as u16).collect();
        let codes = if codes.is_empty() { vec![0] } else { codes };
        let cols = self.cols();
        for y in r.top..=r.bottom {
            let (x0, x1) = match (rect, y == r.top, y == r.bottom) {
                (true, _, _) => (r.left, r.right),
                (false, true, true) => (r.left, r.right),
                (false, true, false) => (r.left, cols - 1),
                (false, false, true) => (0, r.right),
                (false, false, false) => (0, cols - 1),
            };
            for x in x0..=x1 {
                let old = self.grid.row(y).cell(x);
                if old.flags().contains(CellFlags::WIDE_SPACER) {
                    continue;
                }
                if old.is_empty() && !rect {
                    continue;
                }
                let mut key = self
                    .styles
                    .try_get(old.style().0)
                    .copied()
                    .unwrap_or_default();
                for &code in &codes {
                    change_attrs(&mut key.style.attrs, code, reverse);
                }
                let id = self.intern_style(key);
                let content = if old.is_empty() { 0x20 } else { old.content() };
                let cell = Cell::new(content, id, old.flags());
                self.grid
                    .row_mut(y)
                    .cells_for_write(x as usize, x as usize + 1)[0] = cell;
            }
            self.mark_row(y);
        }
    }

    /// XTCHECKSUM `CSI Ps # y`: how DECRQCRA computes (xterm's bits).
    pub(super) fn set_checksum_extension(&mut self, ps: u16) {
        self.modes.checksum = ps as u8;
    }

    /// DECRQCRA `CSI Pi;Pg;Pt;Pl;Pb;Pr * y`: `DCS Pi ! ~ xxxx ST`, the negated 16-bit sum of
    /// the characters (spaces for cells nothing was written to) and their VT100 attributes
    /// (bold 0x80, blink 0x40, inverse 0x20, underline 0x10), as VT420 and xterm. XTCHECKSUM
    /// bits: 0 don't negate, 1 no attributes, 3 skip cells nothing was written to, 4 don't
    /// mask characters to 8 bits.
    pub(super) fn report_checksum(&mut self, params: &Params) {
        let id = params.get(0).unwrap_or(0);
        let ext = self.modes.checksum;
        let mut sum: u32 = 0;
        if let Some(r) = self.rect(params, 2) {
            for y in r.top..=r.bottom {
                let row = self.grid.row(y);
                for x in r.left..=r.right {
                    let cell = row.cell(x);
                    if cell.flags().contains(CellFlags::WIDE_SPACER) {
                        continue;
                    }
                    if cell.is_empty() && ext & 8 != 0 {
                        continue;
                    }
                    let mut ch = if cell.is_empty() {
                        0x20
                    } else if cell.flags().contains(CellFlags::GRAPHEME) {
                        self.grapheme(&cell)
                            .and_then(|g| g.chars().next())
                            .map_or(0x20, |c| c as u32)
                    } else {
                        cell.content()
                    };
                    if ext & 16 == 0 {
                        ch &= 0xff;
                    }
                    sum = sum.wrapping_add(ch);
                    if ext & 2 == 0 {
                        let attrs = self.style(cell.style()).attrs;
                        for (flag, value) in [
                            (Attrs::BOLD, 0x80),
                            (Attrs::BLINK, 0x40),
                            (Attrs::INVERSE, 0x20),
                        ] {
                            if attrs.contains(flag) {
                                sum = sum.wrapping_add(value);
                            }
                        }
                        if attrs.underline() != Underline::None {
                            sum = sum.wrapping_add(0x10);
                        }
                    }
                }
            }
        }
        if ext & 1 == 0 {
            sum = sum.wrapping_neg();
        }
        self.reply(format_args!("\x1bP{id}!~{:04X}\x1b\\", sum & 0xffff));
    }

    /// DECIC `CSI Pn ' }` (`insert`) and DECDC `CSI Pn ' ~`: columns at the cursor, inside
    /// the margins.
    pub(super) fn edit_columns(&mut self, n: u16, insert: bool) {
        let (x, m) = (self.cursor.x, self.margins);
        let y = self.cursor.y;
        if x < m.left || x > m.right || y < m.top || y > m.bottom {
            return;
        }
        self.shift_columns(x, n, insert);
    }

    fn shift_columns(&mut self, x: u16, n: u16, insert: bool) {
        let m = self.margins;
        let blank = self.blank();
        let end = m.right as usize + 1;
        for y in m.top..=m.bottom {
            let mut row = self.grid.row_mut(y);
            if insert {
                row.insert_blanks(x as usize, n as usize, end, blank);
            } else {
                row.delete_cells(x as usize, n as usize, end, blank);
            }
            self.mark_row(y);
        }
    }

    /// DECBI `ESC 6`: left one column, or at the left margin, the margins' columns move right.
    pub(super) fn back_index(&mut self) {
        self.cursor.pending_wrap = false;
        if self.cursor.x == self.margins.left {
            self.shift_columns(self.margins.left, 1, true);
        } else if self.cursor.x > 0 {
            self.cursor.x -= 1;
        }
    }

    /// DECFI `ESC 9`: right one column, or at the right margin, the margins' columns move left.
    pub(super) fn forward_index(&mut self) {
        self.cursor.pending_wrap = false;
        if self.cursor.x == self.margins.right {
            self.shift_columns(self.margins.left, 1, false);
        } else if self.cursor.x < self.line_end(self.cursor.y) {
            self.cursor.x += 1;
        }
    }
}

fn toggle_underline(attrs: &mut Attrs) {
    let next = match attrs.underline() {
        Underline::None => Underline::Single,
        _ => Underline::None,
    };
    attrs.set_underline(next);
}

fn change_attrs(attrs: &mut Attrs, code: u16, reverse: bool) {
    if reverse {
        // DECRARA reverses 1, 4, 5, 7 and 8 (0 all of them).
        let flip = |attrs: &mut Attrs, flag: Attrs| attrs.set(flag, !attrs.contains(flag));
        match code {
            0 => {
                for flag in [Attrs::BOLD, Attrs::BLINK, Attrs::INVERSE, Attrs::INVISIBLE] {
                    flip(attrs, flag);
                }
                toggle_underline(attrs);
            }
            4 => toggle_underline(attrs),
            _ => {
                if let Some((_, flag)) = CHANGEABLE.iter().find(|(c, _)| *c == code) {
                    flip(attrs, *flag);
                }
            }
        }
        return;
    }
    match code {
        0 => *attrs = Attrs::default(),
        4 => attrs.set_underline(Underline::Single),
        21 => attrs.set_underline(Underline::Double),
        24 => attrs.set_underline(Underline::None),
        22 => {
            attrs.set(Attrs::BOLD, false);
            attrs.set(Attrs::FAINT, false);
        }
        23 | 25 | 27 | 28 | 29 => {
            let flag = match code {
                23 => Attrs::ITALIC,
                25 => Attrs::BLINK,
                27 => Attrs::INVERSE,
                28 => Attrs::INVISIBLE,
                _ => Attrs::STRIKE,
            };
            attrs.set(flag, false);
        }
        _ => {
            if let Some((_, flag)) = CHANGEABLE.iter().find(|(c, _)| *c == code) {
                attrs.set(*flag, true);
            }
        }
    }
}
