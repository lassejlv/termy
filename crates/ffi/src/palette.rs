//! Colors: the terminal palette, read and replaced as one struct.

use termy_engine::{Palette, Rgb};

use crate::abi::{TermyResult, as_mut, as_ref, call, write};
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
