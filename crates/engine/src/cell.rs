//! The 8-byte screen cell.

use crate::style::StyleId;

/// One grid cell: a character (or grapheme cluster id), a style id and flags,
/// packed into one `u64` so a run of cells is written with wide stores.
///
/// Bits 0-31: Unicode scalar value, 0 for empty, or a grapheme cluster id when
/// the flags have `GRAPHEME`. Bits 32-47: style id bits 0-15. Bits 48-61:
/// flags. Bits 62-63: style id bits 16-17.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Cell(u64);

checkpoint!(Cell { 0 });

const _: () = assert!(std::mem::size_of::<Cell>() == 8);

impl Cell {
    /// Empty cell with the default style.
    pub const BLANK: Cell = Cell(0);

    #[inline]
    pub(crate) const fn new(content: u32, style: StyleId, flags: CellFlags) -> Self {
        let style = style.0 as u64;
        Cell(content as u64 | (style & 0xffff) << 32 | (flags.0 as u64) << 48 | style >> 16 << 62)
    }

    /// The character in this cell; `None` for empty cells, wide spacers and grapheme clusters
    /// (read those with `Terminal::grapheme`).
    pub fn char(&self) -> Option<char> {
        if self.content() == 0 || self.flags().contains(CellFlags::GRAPHEME) {
            None
        } else {
            char::from_u32(self.content())
        }
    }

    #[inline]
    pub(crate) const fn bits(self) -> u64 {
        self.0
    }

    #[inline]
    pub(crate) const fn from_bits(bits: u64) -> Self {
        Cell(bits)
    }

    /// This cell's style and flags with `content` and `extra` flags added.
    #[inline]
    pub(crate) const fn with(self, content: u32, extra: CellFlags) -> Cell {
        Cell(self.0 | content as u64 | (extra.0 as u64) << 48)
    }

    /// Raw content: a scalar value, 0, or a grapheme id when `GRAPHEME` is set.
    #[inline]
    pub fn content(&self) -> u32 {
        self.0 as u32
    }

    #[inline]
    pub fn style(&self) -> StyleId {
        StyleId((self.0 >> 32) as u32 & 0xffff | ((self.0 >> 62) as u32) << 16)
    }

    #[inline]
    pub fn flags(&self) -> CellFlags {
        CellFlags((self.0 >> 48) as u16 & CellFlags::MASK)
    }

    /// No character and no cluster (a cluster id can be 0).
    pub fn is_empty(&self) -> bool {
        self.content() == 0 && !self.flags().contains(CellFlags::GRAPHEME)
    }

    #[inline]
    pub(crate) fn set_content(&mut self, content: u32) {
        self.0 = (self.0 & !0xffff_ffff) | content as u64;
    }

    pub(crate) fn set_style(&mut self, style: StyleId) {
        let flags = self.flags();
        *self = Cell::new(self.content(), style, flags);
    }

    #[inline]
    pub(crate) fn set_flags(&mut self, flags: CellFlags) {
        let keep = 0xffff_ffff_ffff | !((CellFlags::MASK as u64) << 48);
        self.0 = (self.0 & keep) | (flags.0 as u64) << 48;
    }
}

/// Fills `dst` with the printable ASCII bytes of `src`, with the style and flags of `pen`.
#[inline]
pub(crate) fn fill_ascii(dst: &mut [Cell], src: &[u8], pen: Cell) {
    assert_eq!(dst.len(), src.len());
    let attrs = pen.0;
    // SAFETY: SSE2 is part of the x86_64 baseline.
    #[cfg(target_arch = "x86_64")]
    let done = if src.len() >= 16 {
        unsafe { sse2::fill_ascii(dst, src, attrs) }
    } else {
        0
    };
    #[cfg(not(target_arch = "x86_64"))]
    let done = 0;
    let (mut dst, mut src) = (&mut dst[done..], &src[done..]);
    while let ([d, dr @ ..], [s, sr @ ..]) = (dst, src) {
        *d = Cell(attrs | *s as u64);
        (dst, src) = (dr, sr);
    }
}

#[cfg(target_arch = "x86_64")]
mod sse2 {
    use std::arch::x86_64::*;

    use super::Cell;

    /// Widens 16 bytes at a time into cells; returns how many were written.
    #[inline]
    #[target_feature(enable = "sse2")]
    pub(super) fn fill_ascii(dst: &mut [Cell], src: &[u8], attrs: u64) -> usize {
        let zero = _mm_setzero_si128();
        let high = _mm_set1_epi32((attrs >> 32) as i32);
        let (chunks, _) = src.as_chunks::<16>();
        for (chunk, out) in chunks.iter().zip(dst.as_chunks_mut::<16>().0) {
            let (lo, hi) = chunk.split_at(8);
            let v = _mm_set_epi64x(
                i64::from_le_bytes(hi.try_into().unwrap()),
                i64::from_le_bytes(lo.try_into().unwrap()),
            );
            let (b0, b1) = (_mm_unpacklo_epi8(v, zero), _mm_unpackhi_epi8(v, zero));
            let words = [
                _mm_unpacklo_epi16(b0, zero),
                _mm_unpackhi_epi16(b0, zero),
                _mm_unpacklo_epi16(b1, zero),
                _mm_unpackhi_epi16(b1, zero),
            ];
            let ptr = out.as_mut_ptr().cast::<__m128i>();
            for (k, w) in words.into_iter().enumerate() {
                // SAFETY: `out` holds 16 cells (8 x 16 bytes) and k < 4 addresses
                // pairs 2k and 2k+1 inside it. `Cell` is a transparent u64, so each
                // pair of cells is 16 plain bytes; the stores are unaligned.
                unsafe {
                    _mm_storeu_si128(ptr.add(2 * k), _mm_unpacklo_epi32(w, high));
                    _mm_storeu_si128(ptr.add(2 * k + 1), _mm_unpackhi_epi32(w, high));
                }
            }
        }
        chunks.len() * 16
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
    /// The flag bits; the top two of the 16 hold style id bits.
    pub(crate) const MASK: u16 = 0x3fff;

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grapheme_cell_with_cluster_id_zero_is_not_empty() {
        assert!(Cell::BLANK.is_empty());
        assert!(Cell::new(0, StyleId(3), CellFlags::WIDE_SPACER).is_empty());
        assert!(!Cell::new(0, StyleId::DEFAULT, CellFlags::GRAPHEME).is_empty());
        assert!(!Cell::new('a' as u32, StyleId::DEFAULT, CellFlags::EMPTY).is_empty());
    }

    #[test]
    fn fill_ascii_matches_cell_new() {
        let src: Vec<u8> = (0..53).map(|i| 0x20 + (i * 7 % 95) as u8).collect();
        let mut dst = vec![Cell::BLANK; src.len()];
        let flags = CellFlags::HYPERLINK.union(CellFlags::PROTECTED);
        fill_ascii(&mut dst, &src, Cell::new(0, StyleId(0x3beef), flags));
        for (cell, &b) in dst.iter().zip(&src) {
            assert_eq!(*cell, Cell::new(b as u32, StyleId(0x3beef), flags));
        }
    }

    #[test]
    fn style_ids_use_18_bits_beside_the_flags() {
        let flags = CellFlags::WIDE.union(CellFlags::PROTECTED);
        let mut cell = Cell::new(7, StyleId(0x2_abcd), flags);
        assert_eq!(
            (cell.content(), cell.style(), cell.flags()),
            (7, StyleId(0x2_abcd), flags)
        );
        cell.set_flags(CellFlags::GRAPHEME);
        assert_eq!(
            (cell.style(), cell.flags()),
            (StyleId(0x2_abcd), CellFlags::GRAPHEME)
        );
        let cell = cell.with(0, CellFlags::HYPERLINK);
        assert_eq!(cell.style(), StyleId(0x2_abcd));
    }
}
