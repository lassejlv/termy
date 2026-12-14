//! Placements: where an image shows, anchored to an absolute line so it scrolls and reflows with
//! the text, and the cell footprint and pixel rectangles kitty derives for it.

use super::ImageId;

/// Pixel size of a cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CellSize {
    pub width: u32,
    pub height: u32,
}

/// A source rectangle in image pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

checkpoint!(Rect { x, y, w, h });

#[derive(Clone, Debug)]
pub(super) struct Placement {
    pub image: ImageId,
    /// The client's placement id (`p`); 0 when it gave none.
    pub client_id: u32,
    /// Creation order, unique: draws ties in order and names the placement for parents.
    pub serial: u64,
    /// Absolute line of the top row, and column of the left edge.
    pub line: i64,
    pub col: i32,
    /// Requested size in cells (`c`, `r`); 0 lets the image's size decide.
    pub req_cols: u32,
    pub req_rows: u32,
    /// The cells it covers, from the request and the cell size.
    pub cols: u32,
    pub rows: u32,
    pub cell_x: u32,
    pub cell_y: u32,
    pub src: Rect,
    pub z: i32,
    /// A virtual placement for Unicode placeholders: never drawn itself.
    pub is_virtual: bool,
    /// The parent placement (image, serial) and the offset from its top-left cell.
    pub parent: Option<(ImageId, u64)>,
    pub parent_offset: (i32, i32),
    /// A sixel image: text and erasures paint over it, as in xterm.
    pub sixel: bool,
    /// An exact size in pixels to draw at (iTerm2), instead of kitty's sizing from cells.
    pub size: Option<(u32, u32)>,
}

checkpoint!(Placement {
    image,
    client_id,
    serial,
    line,
    col,
    req_cols,
    req_rows,
    cols,
    rows,
    cell_x,
    cell_y,
    src,
    z,
    is_virtual,
    parent,
    parent_offset,
    sixel,
    size
});

impl Placement {
    /// Recomputes the footprint for `cell`, exactly as kitty does when it places or rescales: a
    /// missing column count comes from the image width, and a missing row count always from the
    /// aspect ratio over those columns (so a 1x5 pixel image in 5x10 cells covers 3 rows).
    pub fn fit(&mut self, cell: CellSize) {
        self.cell_x = self.cell_x.min(cell.width - 1);
        self.cell_y = self.cell_y.min(cell.height - 1);
        if let Some((w, h)) = self.size {
            self.cols = w.saturating_add(self.cell_x).div_ceil(cell.width);
            self.rows = h.saturating_add(self.cell_y).div_ceil(cell.height);
            return;
        }
        let (sw, sh) = (self.src.w as f64, self.src.h as f64);
        // An empty source makes kitty's ratio infinite or NaN, which it turns into 0 cells.
        let cells = |v: f64| if v.is_finite() { v.ceil() as u32 } else { 0 };
        let mut cols = self.req_cols;
        let mut rows = self.req_rows;
        if cols == 0 {
            cols = if rows == 0 {
                (self.src.w + self.cell_x).div_ceil(cell.width)
            } else {
                let height = cell.height as f64 * rows as f64 + self.cell_y as f64;
                cells(height * sw / sh / cell.width as f64)
            };
        }
        if rows == 0 {
            rows = if cols == 0 {
                (self.src.h + self.cell_y).div_ceil(cell.height)
            } else {
                let width = cell.width as f64 * cols as f64 + self.cell_x as f64;
                cells(width * sh / sw / cell.height as f64)
            };
        }
        self.cols = cols;
        self.rows = rows;
    }

    /// Pixel rectangle (left, top, width, height) the image is drawn into, relative to the top-
    /// left of its first cell: kitty stretches it to whole cells when `c`/`r` are given and keeps
    /// the aspect ratio when only one of them is.
    pub fn dest(&self, cell: CellSize) -> [f32; 4] {
        let (left, top) = (self.cell_x as f64, self.cell_y as f64);
        let (sw, sh) = (self.src.w as f64, self.src.h as f64);
        let (cw, ch) = (cell.width as f64, cell.height as f64);
        let (w, h) = match (self.req_cols, self.req_rows) {
            _ if let Some((w, h)) = self.size => (w as f64, h as f64),
            (0, 0) => (sw, sh),
            (c, 0) => {
                let w = c as f64 * cw - left;
                (w, w * sh / sw.max(1.0))
            }
            (0, r) => {
                let h = r as f64 * ch - top;
                (h * sw / sh.max(1.0), h)
            }
            (c, r) => (c as f64 * cw - left, r as f64 * ch - top),
        };
        [left as f32, top as f32, w as f32, h as f32]
    }

    /// Whether the placement covers screen cell (`col`, `line`).
    pub fn covers(&self, col: i32, line: i64) -> bool {
        self.covers_col(col) && self.covers_line(line)
    }

    pub fn covers_col(&self, col: i32) -> bool {
        self.col <= col && (col as i64) < self.col as i64 + self.cols as i64
    }

    pub fn covers_line(&self, line: i64) -> bool {
        self.line <= line && line < self.line + self.rows as i64
    }

    /// The last line it covers, plus one.
    pub fn end_line(&self) -> i64 {
        self.line + self.rows as i64
    }
}

/// Kitty's scroll of a region `top..=bottom` (absolute lines) by `delta` lines (negative moves
/// up): placements wholly inside move and are clipped at the region's edges; those that leave it
/// entirely go. Returns whether to keep the placement.
pub(super) fn scroll_in_region(
    p: &mut Placement,
    top: i64,
    bottom: i64,
    delta: i64,
    cell: CellSize,
) -> bool {
    if p.is_virtual || p.line < top || p.end_line() - 1 > bottom {
        return true;
    }
    p.line += delta;
    if p.end_line() <= top || p.line > bottom {
        return false;
    }
    if p.line < top {
        let clipped = (top - p.line) as u32;
        let px = clipped * cell.height;
        if p.src.h <= px {
            return false;
        }
        p.src.y += px;
        p.src.h -= px;
        p.rows -= clipped;
        p.line = top;
    } else if p.end_line() - 1 > bottom {
        let clipped = (p.end_line() - 1 - bottom) as u32;
        let px = clipped * cell.height;
        if p.src.h <= px {
            return false;
        }
        p.src.h -= px;
        p.rows -= clipped;
    }
    true
}
