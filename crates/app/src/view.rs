//! The window: the grid on the terminal's background, the cursor over it, and what an input
//! method is composing.

use rune::{
    Cursor, Cx, El, ImePurpose, OptionAsAlt, PointerButton, Span, TextStyle, el, grid, rich, text,
};
use termy_engine::CursorShape;
use termy_engine::config::OptionAsAlt as OptionKeys;

use crate::app::{Term, on_layout, on_paste};
use crate::colors::color;
use crate::mouse;
use crate::screen::Caret;

pub fn view(s: &Term, _: &mut Cx<Term>) -> El {
    let m = &s.metrics;
    let (cols, rows) = (s.size.0, s.screen.rows().len() as u16);
    let bg = color(s.screen.window_bg);
    let mut root = el()
        .key("terminal")
        .w_full()
        .h_full()
        .fill(bg.alpha(s.config.window.opacity.clamp(0.0, 1.0)))
        .cursor(if s.hover.is_some() {
            Cursor::Pointer
        } else {
            Cursor::Text
        })
        .on_layout_tx(on_layout)
        .pointer_buttons([PointerButton::Middle, PointerButton::Secondary])
        .on_drag(mouse::on_drag)
        .on_wheel(mouse::on_wheel)
        .on_pointer_move_local(mouse::on_move)
        .on_hover_change(mouse::on_leave)
        .on_paste(on_paste);
    let mut screen = grid(cols, m.cell_w, m.cell_h, s.screen.rows().to_vec())
        .key("grid")
        .label("Terminal")
        .absolute(m.pad[0], m.pad[1])
        .size(f32::from(cols) * m.cell_w, f32::from(rows) * m.cell_h);
    if let Some(c) = &s.screen.caret {
        screen = screen.grid_caret(c.col, c.row);
    }
    root = root.child(screen);
    if let Some(c) = &s.screen.caret {
        if s.blink_on || !s.focused {
            root = root.child(caret(s, c));
        }
        if let Some(preedit) = &s.preedit {
            root = root.child(composing(s, c, preedit));
        }
        if s.focused {
            let [x, y] = cell_origin(s, c);
            root = root.child(
                el().key("ime")
                    .absolute(x, y)
                    .size(m.cell_w, m.cell_h)
                    .ime_cursor()
                    .ime_purpose(ImePurpose::Terminal)
                    .ime_option_as_alt_mode(option_as_alt(s.config.keyboard.option_as_alt)),
            );
        }
    }
    if s.bell.is_some() {
        let tint = color(s.config.theme.foreground).alpha(0.08);
        root = root.child(
            el().key("bell")
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .fill(tint),
        );
    }
    root
}

fn option_as_alt(keys: OptionKeys) -> OptionAsAlt {
    match keys {
        OptionKeys::None => OptionAsAlt::None,
        OptionKeys::Left => OptionAsAlt::Left,
        OptionKeys::Right => OptionAsAlt::Right,
        OptionKeys::Both => OptionAsAlt::Both,
    }
}

fn cell_origin(s: &Term, c: &Caret) -> [f32; 2] {
    let m = &s.metrics;
    [
        m.pad[0] + f32::from(c.col) * m.cell_w,
        m.pad[1] + f32::from(c.row) * m.cell_h,
    ]
}

/// The cursor: a filled block with the glyph under it in the cell's background colour, a hollow
/// block while the window isn't focused, or a bar or underline.
fn caret(s: &Term, c: &Caret) -> El {
    let m = &s.metrics;
    let [x, y] = cell_origin(s, c);
    let w = m.cell_w * if c.wide { 2.0 } else { 1.0 };
    let ink = color(c.color);
    let thin = (m.cell_w / 8.0).round().max(1.0);
    let caret = el().key("caret").absolute(x, y);
    match (c.shape, s.focused) {
        (CursorShape::Block, true) => {
            let mut block = caret.size(w, m.cell_h).fill(ink);
            if let Some(g) = &c.glyph {
                let style = TextStyle {
                    weight: if g.bold { 700.0 } else { m.style.weight },
                    italic: g.italic,
                    ..m.style
                };
                block = block.child(text(g.text.as_str()).font(style).color(color(c.text_color)));
            }
            block
        }
        (CursorShape::Block, false) => caret.size(w, m.cell_h).border(thin, ink),
        (CursorShape::Bar, _) => caret.size(thin, m.cell_h).fill(ink),
        (CursorShape::Underline, _) => caret
            .absolute(x, y + m.cell_h - 2.0 * thin)
            .size(w, 2.0 * thin)
            .fill(ink),
    }
}

/// Input-method composition at the cursor, underlined, over the cells it covers.
fn composing(s: &Term, c: &Caret, preedit: &str) -> El {
    let [x, y] = cell_origin(s, c);
    let fg = color(s.config.theme.foreground);
    el().key("preedit")
        .absolute(x, y)
        .h(s.metrics.cell_h)
        .fill(color(s.screen.window_bg))
        .child(
            rich(
                preedit,
                vec![Span::new(0, preedit.len()).color(fg).underline(fg)],
            )
            .font(s.metrics.style),
        )
}
