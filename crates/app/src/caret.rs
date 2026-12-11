//! The cursor as the view draws it: its cell, shape and colors, and the glyph under a block.

use termy_engine::{Attrs, CellFlags, CursorShape, LineSize, Rgb, Terminal};

use crate::colors;

/// The cursor as drawn: its cell, shape and colours, and the glyph under it.
#[derive(Clone, Debug, PartialEq)]
pub struct Caret {
    pub col: u16,
    pub row: u16,
    pub wide: bool,
    /// On a double-width or double-height row: drawn twice as wide, at twice the column.
    pub double: bool,
    pub shape: CursorShape,
    pub blinking: bool,
    pub color: Rgb,
    /// The glyph's colour on a filled block: the cell's background.
    pub text_color: Rgb,
    pub glyph: Option<Glyph>,
    /// The cell reads right to left: an I-beam goes on its right side.
    pub rtl: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Glyph {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
}

/// Where an input method composes: the cursor's viewport cell, also while the cursor is hidden,
/// and the bottom row while the view is scrolled back past it.
pub fn input_cell(t: &Terminal) -> (u16, u16) {
    let c = t.cursor();
    let row = usize::from(c.y)
        .saturating_add(t.display_offset())
        .min(usize::from(t.rows()) - 1);
    (c.x.min(t.cols() - 1), row as u16)
}

/// The cursor as the renderer draws it; `None` while hidden or scrolled out of view.
pub fn caret(t: &Terminal) -> Option<Caret> {
    let c = t.cursor();
    let row = c.y.checked_add(u16::try_from(t.display_offset()).ok()?)?;
    if !c.visible || row >= t.rows() {
        return None;
    }
    let view = t.viewport_row(row);
    let mut col = c.x.min(t.cols() - 1);
    let mut cell = view.cell(col);
    if cell.flags().contains(CellFlags::WIDE_SPACER) && col > 0 {
        col -= 1;
        cell = view.cell(col);
    }
    let pal = t.palette();
    let style = t.style(cell.style());
    let (fg, bg) = colors::resolve(style, pal, t.reverse_video());
    let attrs = style.attrs;
    let text = match t.grapheme(&cell) {
        Some(cluster) => Some(cluster.to_owned()),
        None => cell.char().filter(|c| !c.is_whitespace()).map(String::from),
    };
    Some(Caret {
        col,
        row,
        wide: cell.flags().contains(CellFlags::WIDE),
        double: view.line_size() != LineSize::Single,
        shape: c.shape,
        blinking: c.blinking,
        color: pal.cursor.unwrap_or(fg),
        text_color: pal.cursor_text.unwrap_or(bg),
        rtl: false,
        glyph: text
            .filter(|_| !attrs.contains(Attrs::INVISIBLE))
            .map(|text| Glyph {
                text,
                bold: attrs.contains(Attrs::BOLD),
                italic: attrs.contains(Attrs::ITALIC),
            }),
    })
}
