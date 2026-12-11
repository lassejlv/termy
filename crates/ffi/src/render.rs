//! Reading the screen: rows of packed cells, styles, graphemes, hyperlinks, style runs and
//! damage.

use std::ffi::c_char;

use termy_engine::{
    Attrs, Cell, CellFlags, Color, LineSize, Palette, StyleId, Terminal, Underline,
};

use crate::abi::{Error, TermyResult, as_mut, call, query, slice, write, write_str};
use crate::palette::TermyRgb;
use crate::terminal::{TermyTerminal, terminal};

pub const TERMY_CELL_WIDE: u16 = CellFlags::WIDE.0;
pub const TERMY_CELL_WIDE_SPACER: u16 = CellFlags::WIDE_SPACER.0;
pub const TERMY_CELL_WRAP_SPACER: u16 = CellFlags::WRAP_SPACER.0;
pub const TERMY_CELL_GRAPHEME: u16 = CellFlags::GRAPHEME.0;
pub const TERMY_CELL_HYPERLINK: u16 = CellFlags::HYPERLINK.0;
pub const TERMY_CELL_PROTECTED: u16 = CellFlags::PROTECTED.0;

pub type TermyLineSize = u8;
pub const TERMY_LINE_SINGLE: TermyLineSize = 0;
pub const TERMY_LINE_DOUBLE_WIDTH: TermyLineSize = 1;
pub const TERMY_LINE_DOUBLE_HEIGHT_TOP: TermyLineSize = 2;
pub const TERMY_LINE_DOUBLE_HEIGHT_BOTTOM: TermyLineSize = 3;

pub const TERMY_ATTR_BOLD: u16 = Attrs::BOLD.bits();
pub const TERMY_ATTR_FAINT: u16 = Attrs::FAINT.bits();
pub const TERMY_ATTR_ITALIC: u16 = Attrs::ITALIC.bits();
pub const TERMY_ATTR_BLINK: u16 = Attrs::BLINK.bits();
pub const TERMY_ATTR_INVERSE: u16 = Attrs::INVERSE.bits();
pub const TERMY_ATTR_INVISIBLE: u16 = Attrs::INVISIBLE.bits();
pub const TERMY_ATTR_STRIKE: u16 = Attrs::STRIKE.bits();
pub const TERMY_ATTR_OVERLINE: u16 = Attrs::OVERLINE.bits();
const ATTR_FLAGS: u16 = 0xff;

pub const TERMY_UNDERLINE_NONE: u8 = 0;
pub const TERMY_UNDERLINE_SINGLE: u8 = 1;
pub const TERMY_UNDERLINE_DOUBLE: u8 = 2;
pub const TERMY_UNDERLINE_CURLY: u8 = 3;
pub const TERMY_UNDERLINE_DOTTED: u8 = 4;
pub const TERMY_UNDERLINE_DASHED: u8 = 5;

pub const TERMY_COLOR_DEFAULT: u8 = 0;
pub const TERMY_COLOR_INDEXED: u8 = 1;
pub const TERMY_COLOR_RGB: u8 = 2;

/// One cell exactly as the engine stores it: `termy_cell_t`. The top two bits of `flags`
/// are style id bits 16-17 (`TERMY_CELL_STYLE`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TermyCell {
    pub content: u32,
    pub style: u16,
    pub flags: u16,
}

// The engine packs a cell as content | style << 32 | flags << 48 | style >> 16 << 62 in one
// u64; on a little-endian target that is this struct's layout, so rows are handed out
// without copying.
const _: () = assert!(cfg!(target_endian = "little"));
const _: () = assert!(size_of::<Cell>() == 8 && size_of::<TermyCell>() == 8);
const _: () = assert!(align_of::<Cell>() == align_of::<u64>() && align_of::<TermyCell>() <= 8);

impl TermyCell {
    fn to_engine(self) -> Cell {
        // SAFETY: same size, every bit pattern is a valid `Cell` (a transparent u64).
        unsafe { std::mem::transmute::<TermyCell, Cell>(self) }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TermyRow {
    pub cells: *const TermyCell,
    pub len: u16,
    pub cols: u16,
    pub wrapped: bool,
    pub line_size: TermyLineSize,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TermyColor {
    pub tag: u8,
    pub index: u8,
    pub rgb: TermyRgb,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TermyStyle {
    pub attrs: u16,
    pub underline: u8,
    pub fg: TermyColor,
    pub bg: TermyColor,
    pub underline_color: TermyColor,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TermyRun {
    pub col: u16,
    pub width: u16,
    pub style: u32,
    pub text_offset: u32,
    pub text_len: u32,
}

fn row_in_range(t: &Terminal, y: u16) -> Result<(), Error> {
    if y >= t.rows() {
        return Err(Error::INVALID);
    }
    Ok(())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_row(
    t: *const TermyTerminal,
    y: u16,
    out: *mut TermyRow,
) -> TermyResult {
    call(|| {
        let t = unsafe { terminal(t) }?;
        row_in_range(t, y)?;
        let row = t.viewport_row(y);
        let cells = row.cells();
        let out_row = TermyRow {
            cells: cells.as_ptr().cast(),
            len: cells.len() as u16,
            cols: row.cols(),
            wrapped: row.wrapped(),
            line_size: match row.line_size() {
                LineSize::Single => TERMY_LINE_SINGLE,
                LineSize::DoubleWidth => TERMY_LINE_DOUBLE_WIDTH,
                LineSize::DoubleHeightTop => TERMY_LINE_DOUBLE_HEIGHT_TOP,
                LineSize::DoubleHeightBottom => TERMY_LINE_DOUBLE_HEIGHT_BOTTOM,
            },
        };
        unsafe { write(out, out_row) }
    })
}

fn color(c: Color, default: termy_engine::Rgb, palette: &Palette) -> TermyColor {
    let (tag, index, rgb) = match c {
        Color::Default => (TERMY_COLOR_DEFAULT, 0, default),
        Color::Indexed(i) => (TERMY_COLOR_INDEXED, i, palette.colors[i as usize]),
        Color::Rgb(r, g, b) => (TERMY_COLOR_RGB, 0, termy_engine::Rgb::new(r, g, b)),
    };
    TermyColor {
        tag,
        index,
        rgb: TermyRgb::from(rgb),
    }
}

fn underline(u: Underline) -> u8 {
    match u {
        Underline::None => TERMY_UNDERLINE_NONE,
        Underline::Single => TERMY_UNDERLINE_SINGLE,
        Underline::Double => TERMY_UNDERLINE_DOUBLE,
        Underline::Curly => TERMY_UNDERLINE_CURLY,
        Underline::Dotted => TERMY_UNDERLINE_DOTTED,
        Underline::Dashed => TERMY_UNDERLINE_DASHED,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_style(
    t: *const TermyTerminal,
    id: u32,
    out: *mut TermyStyle,
) -> TermyResult {
    call(|| {
        let t = unsafe { terminal(t) }?;
        let s = t.style(StyleId(id));
        let p = t.palette();
        let fg = color(s.fg, p.foreground, p);
        let style = TermyStyle {
            attrs: s.attrs.bits() & ATTR_FLAGS,
            underline: underline(s.attrs.underline()),
            fg,
            bg: color(s.bg, p.background, p),
            underline_color: color(s.underline_color, fg.rgb.into(), p),
        };
        unsafe { write(out, style) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_grapheme(
    t: *const TermyTerminal,
    cell: TermyCell,
    ptr: *mut *const c_char,
    len: *mut usize,
) -> TermyResult {
    call(|| {
        let t = unsafe { terminal(t) }?;
        let cluster = t.grapheme(&cell.to_engine()).ok_or(Error::NOT_FOUND)?;
        unsafe { write_str(Some(cluster), ptr, len) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_hyperlink(
    t: *const TermyTerminal,
    cell: TermyCell,
    uri: *mut *const c_char,
    uri_len: *mut usize,
    id: *mut *const c_char,
    id_len: *mut usize,
) -> TermyResult {
    call(|| {
        let t = unsafe { terminal(t) }?;
        let link = t.hyperlink(&cell.to_engine()).ok_or(Error::NOT_FOUND)?;
        unsafe { write_str(Some(link.uri()), uri, uri_len) }?;
        unsafe { write_str(link.id(), id, id_len) }
    })
}

/// Collects a row as style runs, writing what fits and counting what is needed.
struct Runs<'a> {
    runs: &'a mut [TermyRun],
    text: &'a mut [u8],
    n_runs: usize,
    n_text: usize,
}

impl Runs<'_> {
    fn push_text(&mut self, s: &[u8]) {
        if let Some(dst) = self.text.get_mut(self.n_text..self.n_text + s.len()) {
            dst.copy_from_slice(s);
        }
        self.n_text += s.len();
    }

    fn start(&mut self, col: u16, style: u32) {
        if let Some(run) = self.runs.get_mut(self.n_runs) {
            *run = TermyRun {
                col,
                width: 0,
                style,
                text_offset: self.n_text as u32,
                text_len: 0,
            };
        }
        self.n_runs += 1;
    }

    fn extend(&mut self, width: u16) {
        let n_text = self.n_text;
        if let Some(run) = self
            .n_runs
            .checked_sub(1)
            .and_then(|i| self.runs.get_mut(i))
        {
            run.width += width;
            run.text_len = n_text as u32 - run.text_offset;
        }
    }
}

fn row_runs(t: &Terminal, y: u16, out: &mut Runs<'_>) {
    let mut current = None;
    let mut buf = [0u8; 4];
    for (x, cell) in t.viewport_row(y).cells().iter().enumerate() {
        let flags = cell.flags();
        if flags.contains(CellFlags::WIDE_SPACER) && current.is_some() {
            out.extend(1);
            continue;
        }
        let style = cell.style().0;
        if current != Some(style) {
            out.start(x as u16, style);
            current = Some(style);
        }
        match t.grapheme(cell) {
            Some(cluster) => out.push_text(cluster.as_bytes()),
            None => {
                let c = cell.char().unwrap_or(' ');
                out.push_text(c.encode_utf8(&mut buf).as_bytes());
            }
        }
        out.extend(1);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_row_runs(
    t: *const TermyTerminal,
    y: u16,
    runs: *mut TermyRun,
    runs_cap: usize,
    runs_len: *mut usize,
    text: *mut u8,
    text_cap: usize,
    text_len: *mut usize,
) -> TermyResult {
    call(|| {
        let t = unsafe { terminal(t) }?;
        row_in_range(t, y)?;
        if runs_len.is_null() || text_len.is_null() {
            return Err(Error::NULL);
        }
        let runs = unsafe { slice_mut(runs, runs_cap) }?;
        let text = unsafe { slice_mut(text, text_cap) }?;
        let mut out = Runs {
            runs,
            text,
            n_runs: 0,
            n_text: 0,
        };
        row_runs(t, y, &mut out);
        let fits = out.n_runs <= out.runs.len() && out.n_text <= out.text.len();
        unsafe {
            write(runs_len, out.n_runs)?;
            write(text_len, out.n_text)?;
        }
        if fits { Ok(()) } else { Err(Error::TOO_SMALL) }
    })
}

unsafe fn slice_mut<'a, T>(p: *mut T, len: usize) -> Result<&'a mut [T], Error> {
    let s = unsafe { slice(p.cast_const(), len) }?;
    // SAFETY: the caller hands us `len` writable elements at `p`, borrowed for this call.
    Ok(unsafe { std::slice::from_raw_parts_mut(s.as_ptr().cast_mut(), s.len()) })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_damage_all(t: *const TermyTerminal) -> bool {
    query(false, || {
        Some(unsafe { terminal(t) }.ok()?.damage().is_all())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_row_dirty(t: *const TermyTerminal, y: u16) -> bool {
    query(false, || {
        let t = unsafe { terminal(t) }.ok()?;
        Some(y < t.rows() && t.damage().is_dirty(y))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_dirty_rows(
    t: *const TermyTerminal,
    rows: *mut u16,
    cap: usize,
) -> usize {
    query(0, || {
        let t = unsafe { terminal(t) }.ok()?;
        let out = unsafe { slice_mut(rows, cap) }.ok()?;
        let mut n = 0;
        for y in t.damage().rows() {
            if let Some(slot) = out.get_mut(n) {
                *slot = y;
            }
            n += 1;
        }
        Some(n)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_clear_damage(t: *mut TermyTerminal) -> TermyResult {
    call(|| {
        unsafe { as_mut(t) }?.get_mut()?.clear_damage();
        Ok(())
    })
}
