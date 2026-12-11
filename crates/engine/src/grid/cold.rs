//! Cold scrollback: history rows packed into one small allocation each. A row keeps its
//! styles as runs and every cell's character and flags as a code of one, two or four bytes:
//! a byte a character for ASCII and Latin-1 text, two for the rest of the BMP, four for wide
//! characters, emoji, clusters and links. A row whose cells don't fit a code keeps its raw
//! cells. A packed row decodes on first read into a cache that the next compaction drops.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::RowMeta;
use crate::cell::{Cell, CellFlags};
use crate::style::StyleId;

/// The kind of a row that keeps raw cells; other rows' kind is the bytes of a code.
const CELLS: u8 = 8;
/// Code bits that hold the content; the flags sit above them.
const CONTENT_BITS: u32 = 21;

#[derive(Debug)]
pub(super) struct Cold {
    pub meta: RowMeta,
    /// Nothing for a row with no written cells. Otherwise the kind, then the run count (u16),
    /// runs of (end column u16, style id u32) and the codes; or the raw cells.
    data: Box<[u8]>,
    decoded: OnceLock<Box<[Cell]>>,
}

/// A cell without its style: content (a scalar value, or a cluster id below 2^21) and the
/// flags above it, or `None` when it doesn't fit 32 bits.
fn code(cell: Cell) -> Option<u32> {
    let (content, flags) = (cell.content(), u32::from(cell.flags().0));
    (content >> CONTENT_BITS == 0 && flags >> (32 - CONTENT_BITS) == 0)
        .then_some(content | flags << CONTENT_BITS)
}

fn cell(code: u32, style: StyleId) -> Cell {
    let flags = CellFlags((code >> CONTENT_BITS) as u16);
    Cell::new(code & ((1 << CONTENT_BITS) - 1), style, flags)
}

impl Cold {
    /// Packs the written `cells` of a row.
    pub fn pack(cells: &[Cell], meta: RowMeta) -> Cold {
        let max = cells.iter().try_fold(0, |max, &c| Some(code(c)?.max(max)));
        let kind = match max {
            _ if cells.is_empty() => 0,
            Some(0..=0xff) => 1,
            Some(0x100..=0xffff) => 2,
            Some(_) => 4,
            None => CELLS,
        };
        let mut data = Vec::new();
        if kind == CELLS {
            data.reserve_exact(1 + cells.len() * 8);
            data.push(kind);
            for c in cells {
                data.extend_from_slice(&c.bits().to_le_bytes());
            }
        } else if kind != 0 {
            let mut runs: Vec<(u16, u32)> = Vec::new();
            for (x, c) in cells.iter().enumerate() {
                match runs.last_mut() {
                    Some((end, style)) if *style == c.style().0 => *end = x as u16 + 1,
                    _ => runs.push((x as u16 + 1, c.style().0)),
                }
            }
            data.reserve_exact(3 + runs.len() * 6 + cells.len() * kind as usize);
            data.push(kind);
            data.extend_from_slice(&(runs.len() as u16).to_le_bytes());
            for (end, style) in runs {
                data.extend_from_slice(&end.to_le_bytes());
                data.extend_from_slice(&style.to_le_bytes());
            }
            for &c in cells {
                let code = code(c).expect("every cell has a code").to_le_bytes();
                data.extend_from_slice(&code[..kind as usize]);
            }
        }
        Cold {
            meta,
            data: data.into_boxed_slice(),
            decoded: OnceLock::new(),
        }
    }

    /// Calls `f` with every written cell, without decoding the row.
    pub fn for_each_cell(&self, mut f: impl FnMut(Cell)) {
        let Some(&kind) = self.data.first() else {
            return;
        };
        if kind == CELLS {
            for b in self.data[1..].as_chunks::<8>().0 {
                f(Cell::from_bits(u64::from_le_bytes(*b)));
            }
            return;
        }
        let n = u16::from_le_bytes([self.data[1], self.data[2]]) as usize;
        let (runs, codes) = self.data[3..].split_at(n * 6);
        let width = kind as usize;
        let mut x = 0;
        for run in runs.as_chunks::<6>().0 {
            let end = u16::from_le_bytes([run[0], run[1]]) as usize;
            let style = StyleId(u32::from_le_bytes([run[2], run[3], run[4], run[5]]));
            let codes = &codes[x * width..end * width];
            match kind {
                1 => codes.iter().for_each(|&b| f(cell(b.into(), style))),
                2 => codes.as_chunks::<2>().0.iter().for_each(|b| {
                    f(cell(u16::from_le_bytes(*b).into(), style));
                }),
                _ => codes.as_chunks::<4>().0.iter().for_each(|b| {
                    f(cell(u32::from_le_bytes(*b), style));
                }),
            }
            x = end;
        }
    }

    /// The row's written cells, decoded once; `decoded` counts first decodes.
    pub fn cells(&self, decoded: &AtomicUsize) -> &[Cell] {
        self.decoded.get_or_init(|| {
            decoded.fetch_add(1, Ordering::Relaxed);
            let mut cells = Vec::with_capacity(self.meta.len as usize);
            self.for_each_cell(|c| cells.push(c));
            cells.into_boxed_slice()
        })
    }

    /// Drops the decoded cells.
    pub fn forget(&mut self) {
        self.decoded.take();
    }

    /// Rewrites every cell with `f`, repacking the row if any changed.
    pub fn map(&mut self, mut f: impl FnMut(&mut Cell)) {
        let mut cells = Vec::new();
        let mut changed = false;
        self.for_each_cell(|c| {
            let mut new = c;
            f(&mut new);
            changed |= new != c;
            cells.push(new);
        });
        if changed {
            *self = Cold::pack(&cells, self.meta);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(cells: &[Cell]) -> Vec<Cell> {
        let meta = RowMeta {
            len: cells.len() as u16,
            ..Default::default()
        };
        let cold = Cold::pack(cells, meta);
        let mut out = Vec::new();
        cold.for_each_cell(|c| out.push(c));
        assert_eq!(cold.cells(&Default::default()), cells);
        out
    }

    #[test]
    fn every_kind_round_trips() {
        let s = |n| StyleId(n);
        let plain: Vec<Cell> = "héllo wörld"
            .chars()
            .enumerate()
            .map(|(i, c)| Cell::new(c as u32, s(i as u32 / 4), CellFlags::EMPTY))
            .collect();
        assert_eq!(row(&plain), plain);
        assert_eq!(Cold::pack(&plain, RowMeta::default()).data[0], 1);
        let wide: Vec<Cell> = "─┼ж"
            .chars()
            .map(|c| Cell::new(c as u32, s(1 << 17), CellFlags::EMPTY))
            .collect();
        assert_eq!(row(&wide), wide);
        assert_eq!(Cold::pack(&wide, RowMeta::default()).data[0], 2);
        let mut mixed = plain;
        mixed.push(Cell::new(0x4e2d, s(3), CellFlags::WIDE));
        mixed.push(Cell::new(0, s(3), CellFlags::WIDE_SPACER));
        mixed.push(Cell::new('😀' as u32, s(0), CellFlags::EMPTY));
        let linked = CellFlags::HYPERLINK.union(CellFlags::PROTECTED);
        mixed.push(Cell::new('x' as u32, s(9), linked));
        mixed.push(Cell::new(7, s(9), CellFlags::GRAPHEME));
        assert_eq!(row(&mixed), mixed);
        assert_eq!(Cold::pack(&mixed, RowMeta::default()).data[0], 4);
        let mut raw = mixed.clone();
        raw.push(Cell::new(1 << 21, s(2), CellFlags::GRAPHEME));
        assert_eq!(row(&raw), raw);
        assert_eq!(Cold::pack(&raw, RowMeta::default()).data[0], CELLS);
        assert_eq!(row(&[]), []);
        assert_eq!(row(&[Cell::BLANK, Cell::BLANK]), [Cell::BLANK, Cell::BLANK]);
    }

    #[test]
    fn plain_text_packs_to_a_byte_a_character() {
        let cells: Vec<Cell> = (0..80)
            .map(|i| Cell::new(b'a' as u32 + i % 26, StyleId(0), CellFlags::EMPTY))
            .collect();
        assert_eq!(
            Cold::pack(&cells, RowMeta::default()).data.len(),
            1 + 2 + 6 + 80
        );
        assert!(Cold::pack(&[], RowMeta::default()).data.is_empty());
    }
}
