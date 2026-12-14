//! Cursor position, pen and appearance.

use super::charset::Charsets;
use crate::cell::{Cell, CellFlags};
use crate::style::{Style, StyleId};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorShape {
    #[default]
    Block,
    Underline,
    Bar,
}

checkpoint_enum!(CursorShape { 0 => Block, 1 => Underline, 2 => Bar });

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

/// A pen's interned style id and cell flags as a blank cell to write characters
/// into, or none after a change. One word, so storing it and loading it back
/// right after (every SGR does) forwards in a single step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PenCell(u64);

checkpoint!(PenCell { 0 });

impl PenCell {
    pub const NONE: PenCell = PenCell(u64::MAX);

    #[inline]
    pub fn new(id: StyleId, flags: CellFlags) -> Self {
        PenCell(Cell::new(0, id, flags).bits())
    }

    #[inline]
    pub fn get(self) -> Option<Cell> {
        (self != Self::NONE).then_some(Cell::from_bits(self.0))
    }
}

impl Default for PenCell {
    fn default() -> Self {
        Self::NONE
    }
}

/// Attributes applied to printed characters.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Pen {
    pub style: Style,
    /// Hyperlink id, 0 for none.
    pub link: u32,
    /// DECSCA.
    pub protected: bool,
    /// Interned `style` + `link` and the flags as a cell; none after a change.
    pub id: PenCell,
}

checkpoint!(Pen {
    style,
    link,
    protected,
    id
});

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

checkpoint!(Cursor {
    x,
    y,
    pending_wrap,
    pen
});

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

checkpoint!(SavedCursor {
    x,
    y,
    pending_wrap,
    pen,
    origin,
    charsets
});

impl SavedCursor {
    pub fn clamp(&mut self, cols: u16, rows: u16) {
        (self.x, self.pending_wrap) = resume_wrap(self.x.min(cols - 1), self.pending_wrap, cols);
        self.y = self.y.min(rows - 1);
    }
}

/// Where a cursor waiting to wrap lands after a resize: still waiting on the last column, or on the
/// next cell once the resize moved it off the last column, where its next character would have gone
/// (kitty, ghostty, alacritty, libvterm).
pub(super) fn resume_wrap(x: u16, pending_wrap: bool, cols: u16) -> (u16, bool) {
    if pending_wrap && x + 1 < cols {
        (x + 1, false)
    } else {
        (x, pending_wrap)
    }
}
