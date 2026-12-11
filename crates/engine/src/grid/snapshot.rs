use super::*;
use crate::snapshot::{Reader, Result, Wire, Writer, check, limit};
use crate::{CellFlags, Terminal};

crate::snapshot::tags!(LineSize {
    Single,
    DoubleWidth,
    DoubleHeightTop,
    DoubleHeightBottom
});

const MAX_CELLS: usize = 64 << 20;
const MAX_LINES: usize = 1 << 20;

impl Wire for Grid {
    fn encode(&self, w: &mut Writer) {
        w.charge(
            self.total_lines(),
            96 + self.cols as usize * size_of::<Cell>(),
        );
        w.charge(self.cold.len(), 2 * self.cols as usize);
        w.put(&self.cols);
        w.put(&self.rows);
        w.put(&self.max_history);
        w.put(&self.first_line);
        w.put(&self.history_len());
        w.put(&self.cold.len());
        let mut scratch = Vec::new();
        for i in 0..self.total_lines() {
            let meta = self.meta(i);
            w.put(&meta);
            let cells = if let Some(line) = self.cold.get(i) {
                scratch.clear();
                line.for_each_cell(|c| scratch.push(c));
                scratch.as_slice()
            } else {
                let slot = self.lines[i - self.cold.len()] as usize;
                let start = slot * self.cols as usize;
                &self.cells[start..start + meta.len as usize]
            };
            let ascii = cells.iter().all(|c| c.bits() < 128);
            w.put(&ascii);
            for cell in cells {
                if ascii {
                    w.put(&(cell.content() as u8));
                } else {
                    w.put(&cell.bits());
                }
            }
        }
    }

    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let cols = r.get::<u16>()?;
        let rows = r.get::<u16>()?;
        let max_history = r.get::<usize>()?;
        let first_line = r.get::<u64>()?;
        let history = r.get::<usize>()?;
        let cold = r.get::<usize>()?;
        limit(
            (1..=Terminal::MAX_SIZE).contains(&cols) && (1..=Terminal::MAX_SIZE).contains(&rows),
        )?;
        limit(max_history <= MAX_LINES)?;
        check(history <= max_history && cold <= history && first_line < 1 << 62)?;
        let total = history + rows as usize;
        limit(total <= MAX_CELLS / cols as usize)?;
        r.require(total * 7)?;
        r.charge(total, 96 + cols as usize * size_of::<Cell>())?;
        r.charge(cold, 2 * cols as usize)?;
        let mut grid = Self::empty(cols, rows, max_history);
        grid.first_line = first_line;
        grid.cells.reserve_exact((total - cold) * cols as usize);
        let mut cells = Vec::with_capacity(cols as usize);
        for i in 0..total {
            let meta = r.get::<RowMeta>()?;
            check(meta.len <= cols)?;
            let ascii = r.get::<bool>()?;
            cells.clear();
            let mut wide = false;
            for _ in 0..meta.len {
                let cell = if ascii {
                    let c = r.get::<u8>()?;
                    check(c < 128)?;
                    Cell::from_bits(c as u64)
                } else {
                    Cell::from_bits(r.get()?)
                };
                let flags = cell.flags();
                check(flags.0 < 64 && flags.contains(CellFlags::WIDE_SPACER) == wide)?;
                check(!wide || (cell.is_empty() && !flags.contains(CellFlags::WIDE)))?;
                check(
                    cell.is_empty() || flags.contains(CellFlags::GRAPHEME) || cell.char().is_some(),
                )?;
                wide = flags.contains(CellFlags::WIDE);
                cells.push(cell);
            }
            check(!wide)?;
            if i < cold {
                grid.cold.push_back(Cold::pack(&cells, meta));
            } else {
                let slot = grid.alloc_slot();
                let start = slot as usize * cols as usize;
                grid.meta[slot as usize] = meta;
                grid.cells[start..start + cells.len()].copy_from_slice(&cells);
                grid.lines.push_back(slot);
            }
        }
        Ok(grid)
    }
}

impl Grid {
    pub(crate) fn snapshot_fits(&self) -> bool {
        self.max_history <= MAX_LINES && self.total_lines() <= MAX_CELLS / self.cols as usize
    }
}
