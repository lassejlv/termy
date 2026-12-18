//! Right-to-left display order (`termy_terminal_visual_row`) and mirrored glyphs.

use termy_engine::bidi::mirror;

use crate::abi::{Error, TermyResult, as_mut, call, slice_mut, write};
use crate::terminal::TermyTerminal;

pub const TERMY_VISUAL_RTL: u8 = 0x01;
pub const TERMY_VISUAL_MIRRORED: u8 = 0x02;

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_visual_row(
    t: *mut TermyTerminal,
    y: u16,
    logical: *mut u16,
    flags: *mut u8,
    cap: usize,
    rtl_paragraph: *mut bool,
) -> TermyResult {
    call(|| {
        let terminal = unsafe { as_mut(t) }?.get_mut()?;
        let cols = terminal.cols();
        if cap < usize::from(cols) {
            return Err(Error::TOO_SMALL);
        }
        let row = terminal.visual_row(y).ok_or(Error::NOT_FOUND)?;
        let logical = unsafe { slice_mut(logical, usize::from(cols)) }?;
        let flags = unsafe { slice_mut(flags, usize::from(cols)) }?;
        for x in 0..cols {
            logical[usize::from(x)] = row.logical(x);
            let rtl = if row.is_rtl(x) { TERMY_VISUAL_RTL } else { 0 };
            let mirrored = if row.is_mirrored(x) {
                TERMY_VISUAL_MIRRORED
            } else {
                0
            };
            flags[usize::from(x)] = rtl | mirrored;
        }
        unsafe { write(rtl_paragraph, row.is_rtl_paragraph()) }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn termy_bidi_mirror(cp: u32) -> u32 {
    char::from_u32(cp).and_then(mirror).map_or(0, u32::from)
}
