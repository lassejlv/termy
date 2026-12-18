//! Where Rune has no native pop-up menus (Linux), it hands each one to the window
//! (`App::on_popup_menu`): this draws it as a raised panel at the click, with its items and
//! their chords, picked by a click or the keyboard (↑ ↓ ↩, Escape or a click elsewhere closes
//! it). macOS and Windows open their native menus and never get here.

use rune::{
    Color, El, Key, KeyEvent, PopupEntry, PopupItem, PopupMenuRequest, TextStyle, Tx, el, row,
    spacer, text,
};

use crate::app::Term;
use crate::backdrop::Blur;
use crate::colors::color;

/// Height of an item, a separator, the panel's padding and its least width, in points.
const ROW: f32 = 26.0;
const SEPARATOR: f32 = 9.0;
const PAD: f32 = 5.0;
const MIN_WIDTH: f32 = 200.0;
/// Room between a title and its chord, and a row's side padding.
const GAP: f32 = 28.0;
const INSET: f32 = 10.0;

/// The menu showing, and the item the keyboard is on.
pub struct Fallback {
    request: PopupMenuRequest,
    at: Option<usize>,
}

/// Rune asks the window to show a menu.
pub fn on_popup_menu(s: &mut Term, request: PopupMenuRequest, tx: &mut Tx) {
    tx.instant();
    s.extras.menu = Some(Fallback { request, at: None });
}

/// The menu's items, in order, with the separators.
fn entries(menu: &Fallback) -> impl Iterator<Item = Option<&PopupItem>> {
    menu.request
        .menu()
        .entries()
        .iter()
        .filter_map(|e| match e {
            PopupEntry::Item(item) => Some(Some(item)),
            PopupEntry::Separator => Some(None),
            _ => None,
        })
}

fn resolve(s: &mut Term, picked: Option<&str>, tx: &mut Tx) {
    tx.instant();
    s.extras.menu = None;
    tx.resolve_popup_menu(picked);
}

impl Term {
    /// The menu waiting for an answer, if one is.
    pub fn open_menu(&self) -> Option<&Fallback> {
        self.extras.menu.as_ref().filter(|m| m.request.is_open())
    }
}

/// A key while the menu shows: arrows move through the enabled items, Enter picks, Escape
/// closes it; nothing reaches the terminal meanwhile.
pub fn on_key(s: &mut Term, ev: &KeyEvent, tx: &mut Tx) {
    let Some(menu) = s.extras.menu.as_mut() else {
        return;
    };
    let enabled: Vec<usize> = entries(menu)
        .enumerate()
        .filter(|(_, e)| e.is_some_and(PopupItem::is_enabled))
        .map(|(i, _)| i)
        .collect();
    let at = menu.at;
    let step = |forward: bool| {
        let next = match (at, forward) {
            (None, true) => enabled.first(),
            (None, false) => enabled.last(),
            (Some(at), true) => enabled.iter().find(|&&i| i > at).or(enabled.first()),
            (Some(at), false) => enabled.iter().rev().find(|&&i| i < at).or(enabled.last()),
        };
        next.copied()
    };
    let picked = match ev.key {
        Key::Down => {
            menu.at = step(true);
            None
        }
        Key::Up => {
            menu.at = step(false);
            None
        }
        Key::Escape => Some(None),
        Key::Enter => at
            .and_then(|at| entries(menu).nth(at).flatten())
            .map(|item| Some(item.id().to_owned())),
        _ => return,
    };
    if let Some(picked) = picked {
        resolve(s, picked.as_deref(), tx);
    }
    tx.instant();
}

/// The menu at the click, kept inside the window, over a layer that closes it on a click
/// outside.
pub fn view(s: &Term, menu: &Fallback, blur: Blur) -> El {
    let fg = color(s.theme().foreground);
    let muted = fg.alpha(crate::view::quiet(s));
    let style = TextStyle {
        size: 13.0,
        line_height: ROW,
        ..s.metrics.ui
    };
    let hint_style = TextStyle {
        size: 12.0,
        ..style
    };
    let hint = |item: &PopupItem| {
        item.key_equivalent_shortcut()
            .map(|k| k.menu_keycaps().join("+"))
    };
    let mut width = MIN_WIDTH;
    let mut height = 2.0 * PAD;
    for entry in entries(menu) {
        match entry {
            Some(item) => {
                let keys = hint(item).map_or(0.0, |k| GAP + rune::text::advance(&k, hint_style));
                width = width
                    .max(rune::text::advance(item.title(), style) + keys + 2.0 * (INSET + PAD));
                height += ROW;
            }
            None => height += SEPARATOR,
        }
    }
    let mut panel = rune::col()
        .key("menu")
        .size(width, height)
        .padding(PAD)
        .radius(8.0)
        .label("Menu");
    for (i, entry) in entries(menu).enumerate() {
        let Some(item) = entry else {
            panel = panel.child(
                el().h(SEPARATOR)
                    .w_full()
                    .center_y()
                    .child(el().h(1.0).w_full().fill(fg.alpha(0.08))),
            );
            continue;
        };
        let enabled = item.is_enabled();
        let ink = if enabled { fg } else { muted.alpha(0.5) };
        let mut line = row()
            .key(format!("menu-{}", item.id()))
            .h(ROW)
            .px(INSET)
            .radius(5.0)
            .center_y()
            .label(item.title())
            .child(text(item.title()).font(style).color(ink))
            .child(spacer());
        if let Some(keys) = hint(item) {
            line = line.child(
                text(keys)
                    .font(hint_style)
                    .color(if enabled { muted } else { ink }),
            );
        }
        if enabled {
            let id = item.id().to_owned();
            line = line
                .fill(fg.alpha(if menu.at == Some(i) { 0.06 } else { 0.0 }))
                .hover_fill(fg.alpha(0.06))
                .on_press(move |s: &mut Term, tx: &mut Tx| resolve(s, Some(&id), tx));
        }
        panel = panel.child(line);
    }
    let point = menu.request.point();
    let window = [s.area[0] + s.area[2], s.area_top + s.area[3]];
    let x = point.x.min(window[0] - width - 4.0).max(4.0);
    let y = if point.y + height + 4.0 > window[1] {
        (point.y - height).max(4.0)
    } else {
        point.y
    };
    el().key("menu-layer")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(Color::TRANSPARENT)
        .on_press(|s: &mut Term, tx: &mut Tx| resolve(s, None, tx))
        .on_secondary_press(|s: &mut Term, _, tx: &mut Tx| resolve(s, None, tx))
        .child(
            el().absolute(x, y)
                .child(crate::overlay::raised(s, panel, blur)),
        )
}
