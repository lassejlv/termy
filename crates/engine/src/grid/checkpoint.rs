//! Only initialized cells are persistent. Never serialize freed slots or the
//! unused tail of a recycled row. Preserve hidden halves of double-width rows.
use super::{Cell, Cold, Grid, RowMeta};
use crate::{
    SnapshotError as Error, Terminal,
    snapshot::{Reader, Wire, Writer},
};

impl Wire for Grid {
    fn write(&self, w: &mut Writer) {
        self.cols.write(w);
        self.rows.write(w);
        self.max_history.write(w);
        self.first_line.write(w);
        self.cold.len().write(w);
        self.lines.len().write(w);
        for row in &self.cold {
            row.meta.write(w);
            row.for_each_cell(|c| c.write(w));
        }
        for &slot in &self.lines {
            let meta = self.meta[slot as usize];
            meta.write(w);
            let start = slot as usize * self.cols as usize;
            Cell::write_slice(&self.cells[start..start + meta.len as usize], w);
        }
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let cols = u16::read(r)?;
        let rows = u16::read(r)?;
        let limit = usize::read(r)?;
        let first = u64::read(r)?;
        let cold = usize::read(r)?;
        let hot = usize::read(r)?;
        let total = cold.checked_add(hot).ok_or(Error::Limit)?;
        if (cols, rows) == (0, 0) && total == 0 && limit == 0 {
            return Ok(Self::unallocated());
        }
        if Terminal::bounded_size(cols, rows) != (cols, rows)
            || hot < rows as usize
            || total - rows as usize > limit
            || first.checked_add(total as u64).is_none()
        {
            return Err(Error::Invalid);
        }
        r.charge::<RowMeta>(total)?;
        r.reserve(
            hot.saturating_mul(cols as usize)
                .saturating_mul(size_of::<Cell>()),
        )?;
        let mut grid = Self::empty(cols, rows, limit);
        grid.first_line = first;
        let mut scratch = Vec::new();
        for index in 0..total {
            let meta = RowMeta::read(r)?;
            if meta.len > cols {
                return Err(Error::Invalid);
            }
            let n = meta.len as usize;
            if index < cold {
                scratch.clear();
                for _ in 0..n {
                    scratch.push(Cell::read(r)?);
                }
                grid.cold.push_back(Cold::pack(&scratch, meta));
            } else {
                let slot = grid.alloc_slot();
                grid.lines.push_back(slot);
                grid.meta[slot as usize] = meta;
                let start = slot as usize * cols as usize;
                for c in &mut grid.cells[start..start + n] {
                    *c = Cell::read(r)?;
                }
            }
        }
        Ok(grid)
    }
}
