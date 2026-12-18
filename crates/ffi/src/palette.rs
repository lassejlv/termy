//! Colors: the terminal palette, read and replaced as one struct.

use termy_engine::{Palette, Rgb};

use crate::abi::{Error, TermyResult, as_mut, as_ref, call, write};
use crate::terminal::{TermyTerminal, terminal};

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TermyRgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl From<Rgb> for TermyRgb {
    fn from(c: Rgb) -> Self {
        TermyRgb {
            r: c.r,
            g: c.g,
            b: c.b,
        }
    }
}

impl From<TermyRgb> for Rgb {
    fn from(c: TermyRgb) -> Self {
        Rgb::new(c.r, c.g, c.b)
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TermyPalette {
    pub colors: [TermyRgb; 256],
    pub foreground: TermyRgb,
    pub background: TermyRgb,
    /// Meaningful when `has_cursor`; otherwise the cursor takes the cell's foreground.
    pub cursor: TermyRgb,
    pub has_cursor: bool,
}

impl From<&Palette> for TermyPalette {
    fn from(p: &Palette) -> Self {
        TermyPalette {
            colors: p.colors.map(TermyRgb::from),
            foreground: p.foreground.into(),
            background: p.background.into(),
            cursor: p.cursor.unwrap_or_default().into(),
            has_cursor: p.cursor.is_some(),
        }
    }
}

impl From<&TermyPalette> for Palette {
    fn from(p: &TermyPalette) -> Self {
        Palette {
            colors: p.colors.map(Rgb::from),
            foreground: p.foreground.into(),
            background: p.background.into(),
            cursor: p.has_cursor.then(|| p.cursor.into()),
            ..Palette::default()
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_palette(
    t: *const TermyTerminal,
    out: *mut TermyPalette,
) -> TermyResult {
    call(|| {
        let palette = TermyPalette::from(unsafe { terminal(t) }?.palette());
        unsafe { write(out, palette) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_set_palette(
    t: *mut TermyTerminal,
    palette: *const TermyPalette,
) -> TermyResult {
    call(|| {
        let t = unsafe { as_mut(t) }?;
        let palette = Palette::from(unsafe { as_ref(palette) }?);
        t.get_mut()?.set_palette(palette);
        Ok(())
    })
}

pub type TermyColorKey = u32;
pub const TERMY_COLOR_CURSOR_TEXT: TermyColorKey = 1;
pub const TERMY_COLOR_SELECTION_BACKGROUND: TermyColorKey = 2;
pub const TERMY_COLOR_SELECTION_FOREGROUND: TermyColorKey = 3;
pub const TERMY_COLOR_VISUAL_BELL: TermyColorKey = 4;
pub const TERMY_COLOR_SPECIAL_BOLD: TermyColorKey = 5;
pub const TERMY_COLOR_SPECIAL_UNDERLINE: TermyColorKey = 6;
pub const TERMY_COLOR_SPECIAL_BLINK: TermyColorKey = 7;
pub const TERMY_COLOR_SPECIAL_REVERSE: TermyColorKey = 8;
pub const TERMY_COLOR_SPECIAL_ITALIC: TermyColorKey = 9;

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_color(
    t: *const TermyTerminal,
    key: TermyColorKey,
    out: *mut TermyRgb,
) -> TermyResult {
    call(|| {
        let p = unsafe { terminal(t) }?.palette();
        let color = match key {
            TERMY_COLOR_CURSOR_TEXT => p.cursor_text,
            TERMY_COLOR_SELECTION_BACKGROUND => p.selection_background,
            TERMY_COLOR_SELECTION_FOREGROUND => p.selection_foreground,
            TERMY_COLOR_VISUAL_BELL => p.visual_bell,
            TERMY_COLOR_SPECIAL_BOLD..=TERMY_COLOR_SPECIAL_ITALIC => {
                p.special[(key - TERMY_COLOR_SPECIAL_BOLD) as usize]
            }
            _ => return Err(Error::INVALID),
        };
        unsafe { write(out, color.ok_or(Error::NOT_FOUND)?.into()) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_special_color_modes(t: *const TermyTerminal) -> u8 {
    crate::abi::query(0x1f, || {
        Some(unsafe { terminal(t) }.ok()?.palette().special_modes)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_tab_color(
    t: *const TermyTerminal,
    out: *mut TermyRgb,
) -> TermyResult {
    call(|| {
        let color = unsafe { terminal(t) }?.tab_color();
        unsafe { write(out, color.ok_or(Error::NOT_FOUND)?.into()) }
    })
}
