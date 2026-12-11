//! The terminal's selection: absolute lines, modes, word separators, text and hit tests.

use std::ffi::c_char;

use termy_engine::{Point, SelectionMode};

use crate::abi::{Error, TermyResult, as_mut, call, copy_out, query, utf8, write};
use crate::terminal::{TermyTerminal, terminal};

pub type TermySelectionMode = u32;
pub const TERMY_SELECTION_NONE: TermySelectionMode = 0;
pub const TERMY_SELECTION_SIMPLE: TermySelectionMode = 1;
pub const TERMY_SELECTION_WORD: TermySelectionMode = 2;
pub const TERMY_SELECTION_LINE: TermySelectionMode = 3;
pub const TERMY_SELECTION_BLOCK: TermySelectionMode = 4;

/// `termy_point_t`: an absolute line (see `termy_terminal_viewport_line`) and a column.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TermyPoint {
    pub line: u64,
    pub col: u16,
}

impl From<Point> for TermyPoint {
    fn from(p: Point) -> Self {
        TermyPoint {
            line: p.line,
            col: p.col,
        }
    }
}

fn mode(mode: TermySelectionMode) -> Result<SelectionMode, Error> {
    Ok(match mode {
        TERMY_SELECTION_SIMPLE => SelectionMode::Simple,
        TERMY_SELECTION_WORD => SelectionMode::Word,
        TERMY_SELECTION_LINE => SelectionMode::Line,
        TERMY_SELECTION_BLOCK => SelectionMode::Block,
        _ => return Err(Error::INVALID),
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_viewport_line(t: *const TermyTerminal, y: u16) -> u64 {
    query(0, || {
        let t = unsafe { terminal(t) }.ok()?;
        (y < t.rows()).then(|| t.viewport_line(y))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_selection_start(
    t: *mut TermyTerminal,
    line: u64,
    col: u16,
    selection_mode: TermySelectionMode,
) -> TermyResult {
    call(|| {
        let mode = mode(selection_mode)?;
        unsafe { as_mut(t) }?
            .get_mut()?
            .select(Point { line, col }, mode);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_selection_update(
    t: *mut TermyTerminal,
    line: u64,
    col: u16,
) -> TermyResult {
    call(|| {
        unsafe { as_mut(t) }?
            .get_mut()?
            .select_to(Point { line, col });
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_selection_clear(t: *mut TermyTerminal) -> TermyResult {
    call(|| {
        unsafe { as_mut(t) }?.get_mut()?.clear_selection();
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_selection_mode(t: *const TermyTerminal) -> TermySelectionMode {
    query(TERMY_SELECTION_NONE, || {
        Some(match unsafe { terminal(t) }.ok()?.selection()?.mode() {
            SelectionMode::Simple => TERMY_SELECTION_SIMPLE,
            SelectionMode::Word => TERMY_SELECTION_WORD,
            SelectionMode::Line => TERMY_SELECTION_LINE,
            SelectionMode::Block => TERMY_SELECTION_BLOCK,
        })
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_selection_range(
    t: *const TermyTerminal,
    start: *mut TermyPoint,
    end: *mut TermyPoint,
) -> TermyResult {
    call(|| {
        let terminal = unsafe { terminal(t) }?;
        let (a, b) = terminal
            .selection()
            .and_then(|s| s.range())
            .ok_or(Error::NOT_FOUND)?;
        unsafe { write(start, a.into()) }?;
        unsafe { write(end, b.into()) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_selection_contains(
    t: *const TermyTerminal,
    line: u64,
    col: u16,
) -> bool {
    query(false, || {
        let selection = unsafe { terminal(t) }.ok()?.selection()?;
        Some(selection.contains(Point { line, col }))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_selection_text(
    t: *const TermyTerminal,
    buf: *mut u8,
    cap: usize,
    len: *mut usize,
) -> TermyResult {
    call(|| {
        let text = unsafe { terminal(t) }?.selection_text();
        unsafe { copy_out(text.as_bytes(), buf, cap, len) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_selection_set_word_separators(
    t: *mut TermyTerminal,
    separators: *const c_char,
    len: usize,
) -> TermyResult {
    call(|| {
        let separators = unsafe { utf8(separators, len) }?;
        unsafe { as_mut(t) }?
            .get_mut()?
            .set_word_separators(separators);
        Ok(())
    })
}
