//! The window: the band with the tab row across the top (the titlebar on macOS), the current
//! tab's panes below it (each a grid on the terminal's background with its cursor, the panes
//! without the keyboard veiled), the dividers between them, and what lies over them: the
//! search bar, a notice, a close to confirm, the bell's tint.

use rune::{
    Cursor, Cx, Drag, El, ImePurpose, OptionAsAlt, Phase, PointerButton, Span, SystemMaterial,
    TextStyle, Tx, col, el, grid, rich, row, spacer, text,
};
use termy_engine::config::{OptionAsAlt as OptionKeys, TabCloseVisibility, TabWidthMode};
use termy_engine::{CursorShape, LineSize};

use crate::app::{Term, on_area, on_paste};
use crate::backdrop::{self, Blur};
use crate::caret::Caret;
use crate::chrome::{self, Band, Frame};
use crate::colors::color;
use crate::layout::{Axis, DIVIDER, Divider, clamp_ratio};
use crate::mouse;
use crate::pane::Pane;
use crate::reload::Notice;
use crate::screen::Double;
use crate::search::{COUNT_CAP, Search};
use crate::tabs::{Closing, Confirm};

/// Height of a tab, the new-tab button and the confirm buttons, in points.
const CONTROL: f32 = 26.0;
/// Size of the tab row's text.
const LABEL: f32 = 12.5;
/// Width of a divider's grab area.
const GRAB: f32 = 7.0;
/// Widest a tab gets, and an inactive tab under `tab_width_mode = "active_grow"`.
const TAB_MAX: f32 = 220.0;
const TAB_COMPACT: f32 = 120.0;

/// The alpha of secondary text in the window's chrome; higher with `chrome_contrast`.
fn quiet(s: &Term) -> f32 {
    if s.config.window.chrome_contrast {
        0.85
    } else {
        0.62
    }
}

pub fn view(s: &Term, cx: &mut Cx<Term>) -> El {
    let band = chrome::band(s.config.window.tab_bar, s.tabs.len(), frame(cx));
    let bg = color(s.tab().focused().screen.window_bg);
    let blur = backdrop::blur(&s.config.window, cx);
    let alpha = backdrop::alpha(blur, s.config.window.opacity);
    let mut root = col()
        .key("window")
        .w_full()
        .h_full()
        .fill(bg.alpha(alpha))
        .on_paste(on_paste);
    if cfg!(target_os = "macos") && blur == Blur::Tinted {
        root = root.system_material(SystemMaterial::Popover);
    }
    root = root.child(if band.height > 0.0 {
        tab_row(s, &band)
    } else {
        el().key("band").w_full().h(band.bottom())
    });
    let mut panes = el()
        .key("panes")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .on_layout_tx(on_area);
    let tab = s.tab();
    let laid_out = s.area[2] > 0.0 && s.area[3] > 0.0;
    let many = laid_out && tab.visible().count() > 1;
    for pane in tab.visible().filter(|p| laid_out || p.id == tab.focus) {
        panes = panes.child(pane_view(s, pane, pane.id == tab.focus, many, alpha));
    }
    if !tab.zoomed() {
        for d in &tab.dividers {
            panes = panes.child(divider(s, d));
        }
    }
    root = root.child(panes);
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
    let focused = tab.focused();
    if let Some(search) = &focused.search {
        root = root.child(search_bar(s, focused, band.bottom(), search));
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
    if s.confirm.is_some() {
        root = root.child(confirm_box(s));
    }
    root
}

/// The window's frame as Rune reports it. `TERMY_CHROME=mac` lays the window out as macOS
/// would, for headless renders with `--chrome`.
fn frame(cx: &Cx<Term>) -> Frame {
    static MAC: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let mac = *MAC.get_or_init(|| {
        cfg!(target_os = "macos") || std::env::var("TERMY_CHROME").is_ok_and(|v| v == "mac")
    });
    let insets = cx.chrome_insets();
    Frame {
        own_titlebar: mac || insets.height > 0.0,
        leading: if mac {
            cx.titlebar_inset().max(insets.leading)
        } else {
            insets.leading
        },
        trailing: insets.trailing,
        top: insets.top,
        full_screen: cx.is_full_screen(),
    }
}

fn option_as_alt(keys: OptionKeys) -> OptionAsAlt {
    match keys {
        OptionKeys::None => OptionAsAlt::None,
        OptionKeys::Left => OptionAsAlt::Left,
        OptionKeys::Right => OptionAsAlt::Right,
        OptionKeys::Both => OptionAsAlt::Both,
    }
}

/// A pane at its place in the window: its grid on the terminal's background, double rows over
/// it, the cursor and what an input method composes when it has the keyboard, and a veil of
/// the background when it hasn't (with other panes on screen).
fn pane_view(s: &Term, p: &Pane, focused: bool, many: bool, alpha: f32) -> El {
    let m = &s.metrics;
    let id = p.id;
    let [x, y, w, h] = p.rect;
    let (cols, rows) = (p.size.0, p.screen.rows().len() as u16);
    let mut pane = el().key(format!("pane-{id}"));
    // Before the first layout the focused pane fills the area, so the first frame shows it.
    pane = if w > 0.0 && h > 0.0 {
        pane.absolute(x, y).size(w, h)
    } else {
        pane.absolute(0.0, 0.0).w_full().h_full()
    };
    let mut pane = pane
        .clip_rounded(0.0)
        .fill(color(p.screen.window_bg).alpha(
            if many && p.screen.window_bg != s.tab().focused().screen.window_bg {
                alpha
            } else {
                0.0
            },
        ))
        .cursor(if p.hover.is_some() {
            Cursor::Pointer
        } else {
            Cursor::Text
        })
        .pointer_buttons([
            PointerButton::Middle,
            PointerButton::Secondary,
            PointerButton::Back,
            PointerButton::Forward,
        ])
        .on_drag(move |s: &mut Term, d: &mut Drag, tx: &mut Tx| {
            s.on_pane(id, |s| mouse::on_drag(s, d, tx));
        })
        .on_wheel(move |s: &mut Term, ev, tx: &mut Tx| {
            s.on_pane(id, |s| mouse::on_wheel(s, ev, tx))
        })
        .on_pointer_move_local(move |s: &mut Term, ev, tx: &mut Tx| {
            s.on_pane(id, |s| mouse::on_move(s, ev, tx));
        })
        .on_hover_change(move |s: &mut Term, inside, tx: &mut Tx| {
            s.on_pane(id, |s| mouse::on_leave(s, inside, tx));
        });
    let mut screen = grid(cols, m.cell_w, m.cell_h, p.screen.rows().to_vec())
        .key("grid")
        .label("Terminal")
        .absolute(m.pad[0], m.pad[1])
        .size(f32::from(cols) * m.cell_w, f32::from(rows) * m.cell_h);
    if focused && let Some(c) = &p.screen.caret {
        screen = screen.grid_caret(c.col, c.row);
    }
    pane = pane.child(screen);
    for d in p.screen.doubles() {
        pane = pane.child(double_row(s, cols, d));
    }
    if let Some(c) = &p.screen.caret
        && (!focused || s.blink_on || !s.focused)
    {
        pane = pane.child(caret(s, c, focused && s.focused));
    }
    if focused {
        let [cx, cy] = match &p.screen.caret {
            Some(c) => cell_origin(s, c),
            None => {
                let (col, row) = p.screen.input;
                [
                    m.pad[0] + f32::from(col) * m.cell_w,
                    m.pad[1] + f32::from(row) * m.cell_h,
                ]
            }
        };
        if let Some(preedit) = &s.preedit {
            pane = pane.child(composing(s, p, [cx, cy], preedit));
        }
        if s.focused {
            pane = pane.child(
                el().key("ime")
                    .absolute(cx, cy)
                    .size(m.cell_w, m.cell_h)
                    .ime_cursor()
                    .ime_purpose(ImePurpose::Terminal)
                    .ime_option_as_alt_mode(option_as_alt(s.config.keyboard.option_as_alt)),
            );
        }
    }
    let dim = s.config.window.inactive_pane_dim.clamp(0.0, 1.0);
    if many && !focused && dim > 0.0 {
        pane = pane.child(
            el().key("veil")
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .fill(color(p.screen.window_bg).alpha(dim)),
        );
    }
    pane
}

/// A divider between two panes: a hairline in the theme's text colour, and a wider band
/// around it that moves it when dragged.
fn divider(s: &Term, d: &Divider) -> El {
    let line = color(s.theme().foreground).alpha(0.14);
    let [x, y, w, h] = d.rect;
    let (split, axis, span) = (d.split, d.axis, d.span);
    let (gx, gy, gw, gh, cursor) = match axis {
        Axis::Row => (x - (GRAB - DIVIDER) / 2.0, y, GRAB, h, Cursor::ResizeColumn),
        Axis::Column => (x, y - (GRAB - DIVIDER) / 2.0, w, GRAB, Cursor::ResizeRow),
    };
    el().key(format!("divider-{split}"))
        .absolute(gx, gy)
        .size(gw, gh)
        .cursor(cursor)
        .on_drag(move |s: &mut Term, drag: &mut Drag, tx: &mut Tx| {
            tx.instant();
            let travel = match axis {
                Axis::Row => drag.dx,
                Axis::Column => drag.dy,
            };
            match drag.phase {
                Phase::Down => {
                    drag.data = s.tab_mut().root.ratio_mut(split).map_or(0.5, |r| *r);
                }
                Phase::Move | Phase::Up => {
                    let ratio = drag.data + travel / (span.1 - DIVIDER).max(1.0);
                    s.set_ratio(split, clamp_ratio(ratio, span.1));
                }
            }
        })
        .child(el().absolute(x - gx, y - gy).size(w, h).fill(line))
}

/// The band across the top: the tabs (each pressed to show it, with a close button while the
/// pointer is over it) and a button for a new one, between the window's controls; or with
/// `tab_bar = "never"`, the window's title. Its empty space moves the window, and a double
/// press there zooms it as the system's titlebar setting says.
fn tab_row(s: &Term, band: &Band) -> El {
    let theme = s.theme();
    let fg = color(theme.foreground);
    let style = TextStyle {
        size: LABEL,
        line_height: CONTROL,
        ..s.metrics.ui
    };
    let config = &s.config.tabs;
    let contrast = if s.config.window.chrome_contrast {
        1.6
    } else {
        1.0
    };
    let quiet = fg.alpha(quiet(s));
    let mut tabs = row().key("tabs").h(CONTROL).gap(4.0).grow(1.0).min_w(0.0);
    if band.tabs {
        for (i, tab) in s.tabs.iter().enumerate() {
            let active = i == s.active;
            let hovered = s.tab_hover == Some(i);
            let fill = if active {
                fg.alpha(0.10 * contrast)
            } else if hovered {
                fg.alpha(0.05 * contrast)
            } else {
                fg.alpha(0.0)
            };
            let close = s.tabs.len() > 1
                && match config.tab_close_visibility {
                    TabCloseVisibility::Hover => hovered,
                    TabCloseVisibility::ActiveHover => hovered || active,
                    TabCloseVisibility::Always => true,
                };
            let (grow, max) = match config.tab_width_mode {
                TabWidthMode::Uniform => (1.0, TAB_MAX),
                TabWidthMode::Stable => (0.0, TAB_MAX),
                TabWidthMode::ActiveGrow if !active => (0.0, TAB_COMPACT),
                TabWidthMode::ActiveGrowSticky if !active && !tab.grown => (0.0, TAB_COMPACT),
                TabWidthMode::ActiveGrow | TabWidthMode::ActiveGrowSticky => (0.0, TAB_MAX),
            };
            let mut label = row()
                .key(format!("tab-{i}"))
                .h(CONTROL)
                .px(10.0)
                .gap(6.0)
                .center_y()
                .grow(grow)
                .min_w(0.0)
                .max_w(max)
                .radius(6.0)
                .fill(fill)
                .on_press(move |s: &mut Term, tx: &mut Tx| {
                    tx.instant();
                    s.select_tab(i);
                    s.update_title(tx);
                })
                .on_hover_change(move |s: &mut Term, inside: bool, tx: &mut Tx| {
                    tx.instant();
                    if inside {
                        s.tab_hover = Some(i);
                    } else if s.tab_hover == Some(i) {
                        s.tab_hover = None;
                    }
                })
                .child(
                    text(crate::title::label(tab.focused(), &s.config.tabs))
                        .font(style)
                        .color(if active { fg } else { quiet })
                        .truncate()
                        .grow(grow)
                        .min_w(0.0),
                );
            if close {
                label = label.child(
                    el().key("close")
                        .size(16.0, 16.0)
                        .radius(4.0)
                        .center()
                        .on_press(move |s: &mut Term, tx: &mut Tx| {
                            tx.instant();
                            s.close_tab(i, tx);
                        })
                        .child(text("×").font(style).color(quiet)),
                );
            }
            tabs = tabs.child(label);
        }
        tabs = tabs.child(
            el().key("new-tab")
                .size(CONTROL, CONTROL)
                .radius(6.0)
                .center()
                .on_press(|s: &mut Term, tx: &mut Tx| {
                    tx.instant();
                    s.new_tab();
                    s.update_title(tx);
                })
                .child(text("+").font(style).color(quiet)),
        );
    } else {
        tabs = tabs.center().child(
            text(crate::title::label(s.tab().focused(), &s.config.tabs))
                .font(style)
                .color(quiet)
                .truncate(),
        );
    }
    col()
        .key("band")
        .w_full()
        .h(band.bottom())
        .child(el().h(band.top))
        .child(
            row()
                .key("tab-row")
                .w_full()
                .h(band.height)
                .pl(band.left)
                .pr(band.right)
                .center_y()
                .window_drag()
                .child(tabs),
        )
        .child(
            el().absolute(0.0, band.bottom() - 1.0)
                .w_full()
                .h(1.0)
                .fill(fg.alpha(0.08)),
        )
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
/// block where the keyboard isn't, or a bar or underline.
fn caret(s: &Term, c: &Caret, keyboard: bool) -> El {
    let m = &s.metrics;
    let [x, y] = cell_origin(s, c);
    let w = m.cell_w * if c.wide { 2.0 } else { 1.0 } * if c.double { 2.0 } else { 1.0 };
    let ink = color(c.color);
    let thin = (m.cell_w / 8.0).round().max(1.0);
    let caret = el().key("caret").absolute(x, y);
    match (c.shape, keyboard) {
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
fn composing(s: &Term, p: &Pane, [x, y]: [f32; 2], preedit: &str) -> El {
    let fg = color(s.theme().foreground);
    el().key("preedit")
        .absolute(x, y)
        .h(s.metrics.cell_h)
        .fill(color(p.screen.window_bg))
        .child(
            rich(
                preedit,
                vec![Span::new(0, preedit.len()).color(fg).underline(fg)],
            )
            .font(s.metrics.style),
        )
}

/// A notice along the bottom of the window over the panes: one line in the theme's colors
/// with a red edge for a config problem (blue for a notification), cut to the window's width.
/// It takes no input.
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
                        .font(TextStyle {
                            size: m.style.size,
                            line_height: m.style.line_height,
                            ..m.ui
                        })
                        .color(color(theme.foreground))
                        .truncate(),
                ),
        )
}

/// The search bar, in the top right corner of the focused pane: the text being searched for
/// with a caret, and which match is current out of how many.
fn search_bar(s: &Term, p: &Pane, top: f32, search: &Search) -> El {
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
    let [x, y, w, _] = p.rect;
    row()
        .key("search-layer")
        .absolute(x, top + y)
        .w(w)
        .px(m.pad[0])
        .pt(m.pad[1])
        .child(spacer())
        .child(
            row()
                .key("search")
                .w((m.cell_w * 36.0).min(w - 2.0 * m.pad[0]).max(0.0))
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

/// A close waiting for the user: what closes and what still runs there, Cancel and a red
/// Close. Enter closes and Escape cancels.
fn confirm_box(s: &Term) -> El {
    let Some(confirm) = &s.confirm else {
        return el();
    };
    let theme = s.theme();
    let fg = color(theme.foreground);
    let style = TextStyle {
        size: 13.0,
        line_height: 18.0,
        ..s.metrics.ui
    };
    let (what, why, no, yes, accent) = match confirm {
        Confirm::Close(closing, program) => (
            match closing {
                Closing::Pane(_) => "Close this pane?",
                Closing::Tab(_) => "Close this tab?",
                Closing::Window => "Close this window?",
            },
            match program {
                Some(program) => format!("{program} is still running."),
                None if s.tabs.len() > 1 => format!("Its {} tabs close with it.", s.tabs.len()),
                None => "Its shell closes with it.".to_owned(),
            },
            "Cancel",
            "Close",
            theme.palette[1],
        ),
        Confirm::ClipboardRead(id, _) => (
            "Allow reading the clipboard?",
            format!(
                "A program in {} wants to read what you copied.",
                s.where_pane(*id)
            ),
            "Deny",
            "Allow",
            theme.palette[4],
        ),
    };
    let accent = color(accent);
    let button =
        |key: &'static str, label: &'static str, fill: rune::Color, ink: rune::Color, yes: bool| {
            el().key(key)
                .h(CONTROL)
                .px(14.0)
                .radius(6.0)
                .center()
                .fill(fill)
                .on_press(move |s: &mut Term, tx: &mut Tx| {
                    tx.instant();
                    s.answer(yes, tx);
                })
                .child(text(label).font(style).color(ink))
        };
    let bg = color(theme.background);
    el().key("confirm-layer")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(bg.alpha(0.4))
        .center()
        .child(
            col()
                .key("confirm")
                .w(320.0)
                .padding(16.0)
                .gap(12.0)
                .radius(10.0)
                .fill(bg)
                .border(1.0, fg.alpha(0.10))
                .child(
                    text(what)
                        .font(TextStyle {
                            weight: 500.0,
                            ..style
                        })
                        .color(fg),
                )
                .child(
                    text(why)
                        .font(style)
                        .color(fg.alpha(quiet(s)))
                        .w_full()
                        .wrap(),
                )
                .child(
                    row()
                        .gap(8.0)
                        .child(spacer())
                        .child(button("cancel", no, fg.alpha(0.08), fg, false))
                        .child(button("yes", yes, accent, bg, true)),
                ),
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
