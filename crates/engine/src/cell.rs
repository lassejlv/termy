//! The 8-byte screen cell.

use crate::style::StyleId;

/// One grid cell: a character (or grapheme cluster id), a style id and flags.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Cell {
    /// Unicode scalar value, 0 for empty, or a grapheme cluster id when `flags` has `GRAPHEME`.
    pub(crate) content: u32,
    pub(crate) style: StyleId,
    pub(crate) flags: CellFlags,
}

const _: () = assert!(std::mem::size_of::<Cell>() == 8);

impl Cell {
    /// Empty cell with the default style.
    pub const BLANK: Cell = Cell {
        content: 0,
        style: StyleId::DEFAULT,
        flags: CellFlags::EMPTY,
    };

    pub(crate) const fn new(content: u32, style: StyleId, flags: CellFlags) -> Self {
        Cell {
            content,
            style,
            flags,
        }
    }

    /// The character in this cell; `None` for empty cells, wide spacers and grapheme clusters
    /// (read those with `Terminal::grapheme`).
    pub fn char(&self) -> Option<char> {
        if self.content == 0 || self.flags.contains(CellFlags::GRAPHEME) {
            None
        } else {
            char::from_u32(self.content)
        }
    }

    /// Raw content: a scalar value, 0, or a grapheme id when `GRAPHEME` is set.
    pub fn content(&self) -> u32 {
        self.content
    }

    pub fn style(&self) -> StyleId {
        self.style
    }

    pub fn flags(&self) -> CellFlags {
        self.flags
    }

    pub fn is_empty(&self) -> bool {
        self.content == 0
    }
}

/// Per-cell flags.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CellFlags(pub u16);

impl CellFlags {
    pub const EMPTY: Self = Self(0);
    /// First half of a two-column character.
    pub const WIDE: Self = Self(1);
    /// Second half of a two-column character; holds no content.
    pub const WIDE_SPACER: Self = Self(1 << 1);
    /// Last column left empty because a wide character wrapped to the next row.
    pub const WRAP_SPACER: Self = Self(1 << 2);
    /// `content` is a grapheme cluster id.
    pub const GRAPHEME: Self = Self(1 << 3);
    /// The style carries an OSC 8 hyperlink (`Terminal::hyperlink`).
    pub const HYPERLINK: Self = Self(1 << 4);
    /// Protected by DECSCA from selective erase.
    pub const PROTECTED: Self = Self(1 << 5);

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn intersects(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }
}
