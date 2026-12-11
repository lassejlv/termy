//! The find panel: a compact floating row in the top right corner of the focused pane, inset
//! from its edges. A search icon, the query (placeholder "Find"), how many matches there are,
//! a case toggle, previous and next, and close, every control one height. On macOS it is the
//! window's material under a light frost of the theme's background; elsewhere the solid
//! surface, raised by a soft shadow, never a border.

use rune::{El, Icon, SystemMaterial, TextStyle, Tx, el, icon, row, text, text_input};
use termy_engine::Direction;

use crate::app::Term;
use crate::backdrop::{self, Blur};
use crate::colors::{color, mix};
use crate::pane::Pane;
use crate::search::{COUNT_CAP, Search};
use crate::view::quiet;

/// Height of the panel's controls, the padding around them, and the panel's width.
const CONTROL: f32 = 28.0;
const PAD: f32 = 4.0;
const WIDTH: f32 = 340.0;
/// Space between the panel and the pane's edges.
const INSET: f32 = 8.0;
/// Size of the query and count text.
const TEXT: f32 = 13.0;
/// The query field's key: while it has the keyboard, keys it edits with stay with it.
pub const FIELD: &str = "find-query";

/// Outline Lunicons vendored in `assets/icons`.
static FIND: Icon = Icon::svg("search", include_str!("../assets/icons/search.svg"));
static CASE: Icon = Icon::svg(
    "case-sensitive",
    include_str!("../assets/icons/case-sensitive.svg"),
);
static REGEX: Icon = Icon::svg("regex", include_str!("../assets/icons/regex.svg"));
static UP: Icon = Icon::svg("chevron-up", include_str!("../assets/icons/chevron-up.svg"));
static DOWN: Icon = Icon::svg(
    "chevron-down",
    include_str!("../assets/icons/chevron-down.svg"),
);
static CLOSE: Icon = Icon::svg("x", include_str!("../assets/icons/x.svg"));

/// The panel over pane `p`, whose top is `top` points down the window.
pub fn find_panel(s: &Term, p: &Pane, top: f32, search: &Search, blur: Blur) -> El {
    let theme = s.theme();
    let fg = color(theme.foreground);
    let muted = fg.alpha(quiet(s));
    let style = TextStyle {
        size: TEXT,
        line_height: CONTROL,
        ..s.metrics.ui
    };
    let count = match search.count {
        _ if search.text.is_empty() => None,
        _ if search.error.is_some() => Some((
            "Not a pattern".to_owned(),
            color(theme.palette[1]).alpha(0.85),
        )),
        (_, 0) => Some(("No matches".to_owned(), color(theme.palette[1]).alpha(0.85))),
        (at, total) => {
            let more = if total >= COUNT_CAP { "+" } else { "" };
            Some((format!("{at} of {total}{more}"), muted))
        }
    };
    let field = text_input(&search.field, style)
        .key(FIELD)
        .label_static("Find")
        .single_line()
        .placeholder("Find", muted)
        .caret(fg, fg.alpha(0.25))
        .on_edit_opt(|s: &mut Term| s.pane_mut().search.as_mut().map(|s| &mut s.field))
        .on_submit(|s: &mut Term, tx: &mut Tx| {
            tx.instant();
            s.search_step(Direction::Backward);
        })
        .grow(1.0)
        .min_w(0.0);
    // The field and the count in a row of their own: the count coming and going between the
    // field and the buttons made screen readers lose the button after it.
    let mut query = row()
        .key("find-field")
        .gap(2.0)
        .center_y()
        .grow(1.0)
        .min_w(0.0)
        .child(field);
    if let Some((count, ink)) = count {
        query = query.child(
            text(count)
                .font(style)
                .color(ink)
                .px(4.0)
                .live_region(rune::LiveRegion::Polite),
        );
    }
    let mut panel = row()
        .key("search")
        .role("search")
        .label_static("Find")
        .w(WIDTH.min(p.rect[2] - 2.0 * INSET).max(0.0))
        .h(CONTROL + 2.0 * PAD)
        .padding(PAD)
        .gap(2.0)
        .center_y()
        .radius(14.0)
        .shadow(6.0, 20.0, rune::Color::BLACK.alpha(0.28))
        .child(
            el().size(CONTROL - 4.0, CONTROL)
                .a11y_hidden()
                .center()
                .child(icon(&FIND, 14.0).color(muted)),
        )
        .child(query);
    let on = search.case_sensitive;
    let regex = search.regex;
    panel = panel
        .child(
            button(
                "find-regex",
                "Regular expression",
                &REGEX,
                if regex { fg } else { muted },
                regex,
                fg,
            )
            .checked(regex)
            .on_press(|s: &mut Term, tx: &mut Tx| {
                tx.instant();
                s.toggle_search_regex();
            }),
        )
        .child(
            button(
                "find-case",
                "Match case",
                &CASE,
                if on { fg } else { muted },
                on,
                fg,
            )
            .checked(on)
            .on_press(|s: &mut Term, tx: &mut Tx| {
                tx.instant();
                s.toggle_search_case();
            }),
        )
        .child(
            button("find-prev", "Previous match", &UP, muted, false, fg).on_press(
                |s: &mut Term, tx: &mut Tx| {
                    tx.instant();
                    s.search_step(Direction::Backward);
                },
            ),
        )
        .child(
            button("find-next", "Next match", &DOWN, muted, false, fg).on_press(
                |s: &mut Term, tx: &mut Tx| {
                    tx.instant();
                    s.search_step(Direction::Forward);
                },
            ),
        )
        .child(
            button("find-close", "Close", &CLOSE, muted, false, fg).on_press(
                |s: &mut Term, tx: &mut Tx| {
                    crate::motion::reflow(tx);
                    s.toggle_search();
                },
            ),
        );
    let bg = color(theme.background);
    panel = if cfg!(target_os = "macos") && blur == Blur::Tinted {
        panel
            .fill(bg.alpha(backdrop::alpha(blur, s.config.window.opacity)))
            .system_material(SystemMaterial::Popover)
    } else {
        panel.fill(color(mix(theme.background, theme.foreground, 0.06)))
    };
    let [x, y, w, _] = p.rect;
    crate::motion::overlay(row().key("search-layer"), -5.0)
        .absolute(x, top + y)
        .w(w)
        .px(INSET)
        .pt(INSET)
        .child(rune::spacer())
        .child(panel)
}

/// A square icon button one control high, `name` to a screen reader: `ink` for its icon, a
/// quiet fill while `on`.
fn button(
    key: &'static str,
    name: &'static str,
    glyph: &'static Icon,
    ink: rune::Color,
    on: bool,
    fg: rune::Color,
) -> El {
    el().key(key)
        .label_static(name)
        .size(CONTROL, CONTROL)
        .radius(10.0)
        .center()
        .fill(fg.alpha(if on { 0.12 } else { 0.0 }))
        .hover_fill(fg.alpha(if on { 0.16 } else { 0.06 }))
        .child(icon(glyph, 16.0).color(ink))
}
