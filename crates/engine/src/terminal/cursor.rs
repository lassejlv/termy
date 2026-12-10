//! Cursor position, pen and appearance.

use super::charset::Charsets;
use crate::cell::CellFlags;
use crate::style::{Style, StyleId};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorShape {
    #[default]
    Block,
    Underline,
    Bar,
}

/// Cursor as a renderer sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CursorState {
    /// Column on the screen.
    pub x: u16,
    /// Row on the screen; the viewport row is `y + display_offset`.
    pub y: u16,
    /// DECTCEM.
    pub visible: bool,
    pub shape: CursorShape,
    pub blinking: bool,
}

/// Attributes applied to printed characters.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Pen {
    pub style: Style,
    /// Hyperlink id, 0 for none.
    pub link: u32,
    /// DECSCA.
    pub protected: bool,
    /// Interned id of `style` + `link`; `None` after a change.
    pub id: Option<StyleId>,
}

impl Pen {
    #[inline]
    pub fn flags(&self) -> CellFlags {
        let mut flags = CellFlags::EMPTY;
        if self.link != 0 {
            flags = flags.union(CellFlags::HYPERLINK);
        }
        if self.protected {
            flags = flags.union(CellFlags::PROTECTED);
        }
        flags
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Cursor {
    pub x: u16,
    pub y: u16,
    /// The last column was printed; the next character wraps first (DECAWM).
    pub pending_wrap: bool,
    pub pen: Pen,
}

/// DECSC state.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct SavedCursor {
    pub x: u16,
    pub y: u16,
    pub pending_wrap: bool,
    pub pen: Pen,
    pub origin: bool,
    pub charsets: Charsets,
}

impl SavedCursor {
    pub fn clamp(&mut self, cols: u16, rows: u16) {
        self.x = self.x.min(cols - 1);
        self.y = self.y.min(rows - 1);
        self.pending_wrap = false;
    }
}
