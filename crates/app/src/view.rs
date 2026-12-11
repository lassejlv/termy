//! The window: the grid on the terminal's background, the cursor over it, and what an input
//! method is composing.

use rune::{
    Cursor, Cx, El, ImePurpose, OptionAsAlt, PointerButton, Span, TextStyle, Tx, col, el, grid,
    rich, row, spacer, text,
};
use termy_engine::config::OptionAsAlt as OptionKeys;
use termy_engine::{CursorShape, LineSize};

use crate::app::{Term, on_layout, on_paste};
use crate::caret::Caret;
use crate::colors::color;
use crate::mouse;
use crate::reload::Notice;
use crate::screen::Double;
use crate::search::{COUNT_CAP, Search};

pub fn view(s: &Term, cx: &mut Cx<Term>) -> El {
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
    for d in s.screen.doubles() {
        root = root.child(double_row(s, cols, d));
    }
    if let Some(c) = &s.screen.caret
        && (s.blink_on || !s.focused)
    {
        root = root.child(caret(s, c));
    }
    let [x, y] = match &s.screen.caret {
        Some(c) => cell_origin(s, c),
        None => {
            let (col, row) = s.screen.input;
            [
                m.pad[0] + f32::from(col) * m.cell_w,
                m.pad[1] + f32::from(row) * m.cell_h,
            ]
        }
    };
    if let Some(preedit) = &s.preedit {
        root = root.child(composing(s, [x, y], preedit));
    }
    if s.focused {
        root = root.child(
            el().key("ime")
                .absolute(x, y)
                .size(m.cell_w, m.cell_h)
                .ime_cursor()
                .ime_purpose(ImePurpose::Terminal)
                .ime_option_as_alt_mode(option_as_alt(s.config.keyboard.option_as_alt)),
        );
    }
    if s.config.light_theme.is_some() {
        // Remounted when the system appearance changes, so the theme follows it.
        let dark = cx.system_dark();
        root = root.child(
            el().key(if dark {
                "appearance-dark"
            } else {
                "appearance-light"
            })
            .on_mount(move |s: &mut Term, tx: &mut Tx| {
                tx.instant();
                s.set_dark(dark);
            }),
        );
    }
    if let Some(search) = &s.search {
        root = root.child(search_bar(s, search));
    }
    if let Some(notice) = &s.notice {
        root = root.child(notice_box(s, notice));
    }
    if s.bell.is_some() {
        let tint = color(s.theme().foreground).alpha(0.08);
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
    let k = if c.double { 2.0 } else { 1.0 };
    [
        m.pad[0] + f32::from(c.col) * m.cell_w * k,
        m.pad[1] + f32::from(c.row) * m.cell_h,
    ]
}

/// The cursor: a filled block with the glyph under it in the cell's background colour, a hollow
/// block while the window isn't focused, or a bar or underline.
fn caret(s: &Term, c: &Caret) -> El {
    let m = &s.metrics;
    let [x, y] = cell_origin(s, c);
    let w = m.cell_w * if c.wide { 2.0 } else { 1.0 } * if c.double { 2.0 } else { 1.0 };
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
fn composing(s: &Term, [x, y]: [f32; 2], preedit: &str) -> El {
    let fg = color(s.theme().foreground);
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

/// A notice along the bottom of the window over the grid: one line in the theme's colors with
/// a red edge for a config problem (blue for a notification), cut to the window's width. It
/// takes no input.
fn notice_box(s: &Term, notice: &Notice) -> El {
    let m = &s.metrics;
    let theme = s.theme();
    col()
        .key("notice-layer")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .px(m.pad[0])
        .pb(m.pad[1])
        .child(spacer())
        .child(
            el().key("notice")
                .w_full()
                .fill(color(theme.selection))
                .border(1.0, color(theme.palette[if notice.alert { 1 } else { 4 }]))
                .radius(4.0)
                .padding(6.0)
                .child(
                    text(notice.text.as_str())
                        .font(m.style)
                        .color(color(theme.foreground))
                        .truncate(),
                ),
        )
}

/// The search bar, in the top right corner over the grid: the text being searched for with a
/// caret, and which match is current out of how many.
fn search_bar(s: &Term, search: &Search) -> El {
    let m = &s.metrics;
    let theme = s.theme();
    let fg = color(theme.foreground);
    let count = match search.count {
        _ if search.text.is_empty() => String::new(),
        (_, 0) => "no matches".to_owned(),
        (at, total) => {
            let more = if total >= COUNT_CAP { "+" } else { "" };
            format!("{at}/{total}{more}")
        }
    };
    let field = row()
        .center_y()
        .child(
            text(search.text.as_str())
                .font(m.style)
                .color(fg)
                .truncate(),
        )
        .child(el().key("search-caret").size(2.0, m.cell_h).fill(fg));
    row()
        .key("search-layer")
        .absolute(0.0, 0.0)
        .w_full()
        .px(m.pad[0])
        .pt(m.pad[1])
        .child(spacer())
        .child(
            row()
                .key("search")
                .w(m.cell_w * 36.0)
                .center_y()
                .gap(m.cell_w)
                .fill(color(theme.selection))
                .border(1.0, color(theme.palette[4]))
                .radius(4.0)
                .padding(6.0)
                .child(text("Find").font(m.style).color(fg.alpha(0.6)))
                .child(field.grow(1.0).min_w(0.0))
                .child(text(count).font(m.style).color(fg.alpha(0.8))),
        )
}

/// A double-width or double-height row over the blank row the grid leaves for it: the row's
/// grid scaled 2x across (and for DECDHL 2x down, showing its top or bottom half), clipped to
/// the row.
fn double_row(s: &Term, cols: u16, d: &Double) -> El {
    let m = &s.metrics;
    let w = f32::from(cols) * m.cell_w;
    let (sy, dy) = match d.size {
        LineSize::DoubleHeightTop => (2.0, 0.0),
        LineSize::DoubleHeightBottom => (2.0, -m.cell_h),
        _ => (1.0, 0.0),
    };
    let row = grid(cols, m.cell_w, m.cell_h, vec![d.grid.clone()])
        .absolute(0.0, dy)
        .size(w, m.cell_h)
        .origin(0.0, 0.0)
        .scale_xy(2.0, sy);
    el().key(format!("double-{}", d.row))
        .absolute(m.pad[0], m.pad[1] + f32::from(d.row) * m.cell_h)
        .size(w, m.cell_h)
        .clip_rounded(0.0)
        .child(row)
}
