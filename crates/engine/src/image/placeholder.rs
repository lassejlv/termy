//! Unicode placeholders: U+10EEEE cells whose foreground color holds an image id, underline color
//! a placement id, and up to three diacritics the row, column and the id's high byte. Runs of
//! such cells show slices of the image fitted into its virtual placement's box, exactly as
//! kitty's renderer computes them.

/// The placeholder character.
pub const PLACEHOLDER: char = '\u{10EEEE}';

/// The diacritics that encode 0, 1, 2, ... (kitty's rowcolumn-diacritics.txt, Unicode 6.0 combining
/// marks of class 230), sorted.
const DIACRITICS: [u32; 297] = [
    0x0305, 0x030D, 0x030E, 0x0310, 0x0312, 0x033D, 0x033E, 0x033F, 0x0346, 0x034A, 0x034B, 0x034C,
    0x0350, 0x0351, 0x0352, 0x0357, 0x035B, 0x0363, 0x0364, 0x0365, 0x0366, 0x0367, 0x0368, 0x0369,
    0x036A, 0x036B, 0x036C, 0x036D, 0x036E, 0x036F, 0x0483, 0x0484, 0x0485, 0x0486, 0x0487, 0x0592,
    0x0593, 0x0594, 0x0595, 0x0597, 0x0598, 0x0599, 0x059C, 0x059D, 0x059E, 0x059F, 0x05A0, 0x05A1,
    0x05A8, 0x05A9, 0x05AB, 0x05AC, 0x05AF, 0x05C4, 0x0610, 0x0611, 0x0612, 0x0613, 0x0614, 0x0615,
    0x0616, 0x0617, 0x0657, 0x0658, 0x0659, 0x065A, 0x065B, 0x065D, 0x065E, 0x06D6, 0x06D7, 0x06D8,
    0x06D9, 0x06DA, 0x06DB, 0x06DC, 0x06DF, 0x06E0, 0x06E1, 0x06E2, 0x06E4, 0x06E7, 0x06E8, 0x06EB,
    0x06EC, 0x0730, 0x0732, 0x0733, 0x0735, 0x0736, 0x073A, 0x073D, 0x073F, 0x0740, 0x0741, 0x0743,
    0x0745, 0x0747, 0x0749, 0x074A, 0x07EB, 0x07EC, 0x07ED, 0x07EE, 0x07EF, 0x07F0, 0x07F1, 0x07F3,
    0x0816, 0x0817, 0x0818, 0x0819, 0x081B, 0x081C, 0x081D, 0x081E, 0x081F, 0x0820, 0x0821, 0x0822,
    0x0823, 0x0825, 0x0826, 0x0827, 0x0829, 0x082A, 0x082B, 0x082C, 0x082D, 0x0951, 0x0953, 0x0954,
    0x0F82, 0x0F83, 0x0F86, 0x0F87, 0x135D, 0x135E, 0x135F, 0x17DD, 0x193A, 0x1A17, 0x1A75, 0x1A76,
    0x1A77, 0x1A78, 0x1A79, 0x1A7A, 0x1A7B, 0x1A7C, 0x1B6B, 0x1B6D, 0x1B6E, 0x1B6F, 0x1B70, 0x1B71,
    0x1B72, 0x1B73, 0x1CD0, 0x1CD1, 0x1CD2, 0x1CDA, 0x1CDB, 0x1CE0, 0x1DC0, 0x1DC1, 0x1DC3, 0x1DC4,
    0x1DC5, 0x1DC6, 0x1DC7, 0x1DC8, 0x1DC9, 0x1DCB, 0x1DCC, 0x1DD1, 0x1DD2, 0x1DD3, 0x1DD4, 0x1DD5,
    0x1DD6, 0x1DD7, 0x1DD8, 0x1DD9, 0x1DDA, 0x1DDB, 0x1DDC, 0x1DDD, 0x1DDE, 0x1DDF, 0x1DE0, 0x1DE1,
    0x1DE2, 0x1DE3, 0x1DE4, 0x1DE5, 0x1DE6, 0x1DFE, 0x20D0, 0x20D1, 0x20D4, 0x20D5, 0x20D6, 0x20D7,
    0x20DB, 0x20DC, 0x20E1, 0x20E7, 0x20E9, 0x20F0, 0x2CEF, 0x2CF0, 0x2CF1, 0x2DE0, 0x2DE1, 0x2DE2,
    0x2DE3, 0x2DE4, 0x2DE5, 0x2DE6, 0x2DE7, 0x2DE8, 0x2DE9, 0x2DEA, 0x2DEB, 0x2DEC, 0x2DED, 0x2DEE,
    0x2DEF, 0x2DF0, 0x2DF1, 0x2DF2, 0x2DF3, 0x2DF4, 0x2DF5, 0x2DF6, 0x2DF7, 0x2DF8, 0x2DF9, 0x2DFA,
    0x2DFB, 0x2DFC, 0x2DFD, 0x2DFE, 0x2DFF, 0xA66F, 0xA67C, 0xA67D, 0xA6F0, 0xA6F1, 0xA8E0, 0xA8E1,
    0xA8E2, 0xA8E3, 0xA8E4, 0xA8E5, 0xA8E6, 0xA8E7, 0xA8E8, 0xA8E9, 0xA8EA, 0xA8EB, 0xA8EC, 0xA8ED,
    0xA8EE, 0xA8EF, 0xA8F0, 0xA8F1, 0xAAB0, 0xAAB2, 0xAAB3, 0xAAB7, 0xAAB8, 0xAABE, 0xAABF, 0xAAC1,
    0xFE20, 0xFE21, 0xFE22, 0xFE23, 0xFE24, 0xFE25, 0xFE26, 0x10A0F, 0x10A38, 0x1D185, 0x1D186,
    0x1D187, 0x1D188, 0x1D189, 0x1D1AA, 0x1D1AB, 0x1D1AC, 0x1D1AD, 0x1D242, 0x1D243, 0x1D244,
];

/// 1-based value of a row/column diacritic, 0 for any other character.
pub fn rowcolumn(c: char) -> u32 {
    DIACRITICS
        .binary_search(&(c as u32))
        .map_or(0, |i| i as u32 + 1)
}

/// What one cell says, as kitty reads it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Cell {
    pub placeholder: bool,
    /// Low 24 bits of the image id (foreground color) and the placement id (underline color).
    pub id_low: u32,
    pub placement: u32,
    /// 1-based row, column and high id byte from the diacritics; 0 when absent.
    pub row: u32,
    pub col: u32,
    pub high: u32,
}

/// A run of placeholder cells on one row showing one slice of an image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    /// Screen column of the run's first cell.
    pub x: u32,
    pub len: u32,
    pub image_id: u32,
    pub placement: u32,
    /// 0-based column and row of the image box the run starts at.
    pub img_col: u32,
    pub img_row: u32,
}

/// Groups a row's cells into runs, inferring omitted diacritics from the cell to the left.
pub fn runs(cells: impl Iterator<Item = Cell>, out: &mut Vec<Run>) {
    let (mut len, mut prev) = (0u32, Cell::default());
    let mut x = 0u32;
    let flush = |len: u32, end: u32, prev: &Cell, out: &mut Vec<Run>| {
        if len > 0 {
            out.push(Run {
                x: end - len,
                len,
                image_id: prev.id_low | (prev.high.saturating_sub(1)) << 24,
                placement: prev.placement,
                img_col: prev.col.saturating_sub(len),
                img_row: prev.row.saturating_sub(1),
            });
        }
    };
    for mut cur in cells {
        let continues = len > 0
            && cur.placeholder
            && cur.id_low == prev.id_low
            && cur.placement == prev.placement
            && (cur.row == 0 || cur.row == prev.row)
            && (cur.col == 0 || cur.col == prev.col + 1)
            && (cur.high == 0 || cur.high == prev.high);
        if continues {
            len += 1;
            cur.row = prev.row.max(1);
            cur.col = prev.col + 1;
            cur.high = prev.high.max(1);
        } else {
            flush(len, x, &prev, out);
            len = 0;
            if cur.placeholder {
                len = 1;
                cur.col = cur.col.max(1);
                cur.row = cur.row.max(1);
                cur.high = cur.high.max(1);
            }
        }
        prev = cur;
        x += 1;
    }
    flush(len, x, &prev, out);
}

/// Where a run's slice lands: offsets from the run's first cell and the source rectangle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slice {
    pub col_offset: u32,
    pub row_offset: u32,
    pub cols: u32,
    pub rows: u32,
    pub cell_x: u32,
    pub cell_y: u32,
    pub src: [f32; 4],
}

/// Kitty's `grman_put_cell_image` geometry: the image fitted (aspect kept, centered) into a box of
/// `box_cols` x `box_rows` cells (0: the image's natural size), and the part of it under the
/// `columns` x `rows` cells starting at box cell (`img_col`, `img_row`). `None` when that part is
/// all outside the image.
#[allow(clippy::too_many_arguments)]
pub fn slice(
    (width, height): (u32, u32),
    (box_cols, box_rows): (u32, u32),
    (cw, ch): (u32, u32),
    (img_col, img_row): (u32, u32),
    (columns, rows): (u32, u32),
) -> Option<Slice> {
    let box_cols = if box_cols == 0 {
        width.div_ceil(cw)
    } else {
        box_cols
    };
    let box_rows = if box_rows == 0 {
        height.div_ceil(ch)
    } else {
        box_rows
    };
    let (w, h) = (width.max(1) as f32, height.max(1) as f32);
    let (x_offset, y_offset, x_scale, y_scale);
    if width as u64 * box_rows as u64 * ch as u64 > height as u64 * box_cols as u64 * cw as u64 {
        x_scale = (box_cols * cw) as f32 / w;
        y_scale = x_scale;
        x_offset = 0.0;
        y_offset = ((box_rows * ch) as f32 - height as f32 * y_scale) / 2.0;
    } else {
        y_scale = (box_rows * ch) as f32 / h;
        x_scale = y_scale;
        y_offset = 0.0;
        x_offset = ((box_cols * cw) as f32 - width as f32 * x_scale) / 2.0;
    }
    let mut s = Slice {
        col_offset: 0,
        row_offset: 0,
        cols: columns,
        rows,
        cell_x: 0,
        cell_y: 0,
        src: [0.0; 4],
    };
    let mut src_x = ((img_col * cw) as f32 - x_offset) / x_scale;
    let mut src_y = ((img_row * ch) as f32 - y_offset) / y_scale;
    let mut src_w = (columns * cw) as f32 / x_scale;
    let mut src_h = (rows * ch) as f32 / y_scale;
    if src_x < 0.0 {
        src_w += src_x;
        let offset = (-src_x * x_scale) as u32;
        src_x = 0.0;
        s.col_offset = offset / cw;
        s.cell_x = offset % cw;
        if s.cols <= s.col_offset {
            return None;
        }
        s.cols -= s.col_offset;
    }
    if src_y < 0.0 {
        src_h += src_y;
        let offset = (-src_y * y_scale) as u32;
        src_y = 0.0;
        s.row_offset = offset / ch;
        s.cell_y = offset % ch;
        if s.rows <= s.row_offset {
            return None;
        }
        s.rows -= s.row_offset;
    }
    if src_x + src_w > width as f32 {
        let redundant = ((src_x + src_w - width as f32) * x_scale) as u32 / cw;
        if s.cols <= redundant {
            return None;
        }
        src_w -= (redundant * cw) as f32 / x_scale;
        s.cols -= redundant;
    }
    if src_y + src_h > height as f32 {
        let redundant = ((src_y + src_h - height as f32) * y_scale) as u32 / ch;
        if s.rows <= redundant {
            return None;
        }
        src_h -= (redundant * ch) as f32 / y_scale;
        s.rows -= redundant;
    }
    s.src = [src_x, src_y, src_w, src_h];
    Some(s)
}
