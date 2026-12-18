//! What floats over the panes for the platform features: the link preview by the pointer, the
//! update notice in the bottom right corner, the debug overlay, the theme picker, a pop-up menu
//! drawn in the window (`menus`) and the drop target. Each is a raised surface in the theme's colours with a soft shadow and no border.

use rune::{El, Icon, SystemMaterial, TextStyle, Tx, col, el, row, spacer, text};

use crate::app::Term;
use crate::backdrop::{self, Blur};
use crate::colors::{color, mix};
use crate::links::Target;
use crate::pane::Pane;
use crate::platform::VERSION;
use crate::updates::{Found, Notice};

static CLOSE: Icon = Icon::svg("x", include_str!("../assets/icons/x.svg"));

/// Everything this module draws, last over the window.
pub fn view(s: &Term, top: f32, blur: Blur) -> Vec<El> {
    let mut layers = vec![crate::drop::target()];
    for p in s.tab().visible() {
        if let Some(tip) = link_preview(s, p, top, blur) {
            layers.push(tip);
        }
    }
    if let Some(meter) = &s.extras.meter {
        layers.push(crate::debug::view(s, meter, top));
    }
    if let Some(notice) = &s.extras.update {
        layers.push(update_notice(s, notice, blur));
    }
    if let Some(picker) = &s.extras.picker {
        layers.push(crate::themes::view(s, picker, top, blur));
    }
    if let Some(menu) = s.open_menu() {
        layers.push(crate::menus::fallback_view(s, menu, blur));
    }
    layers
}

/// A raised surface's fill: the platform's popover material over a frost of the background on
/// macOS when the window is translucent, else the background lifted towards the text.
pub fn raised(s: &Term, panel: El, blur: Blur) -> El {
    let theme = s.theme();
    let panel = panel.shadow(6.0, 20.0, rune::Color::BLACK.alpha(0.28));
    if cfg!(target_os = "macos") && blur == Blur::Tinted {
        panel
            .fill(color(theme.background).alpha(backdrop::alpha(blur, s.config.window.opacity)))
            .system_material(SystemMaterial::Popover)
    } else {
        panel.fill(color(mix(theme.background, theme.foreground, 0.07)))
    }
}

impl Pane {
    /// What the link preview shows while the open modifier is held over a link: the OSC 8
    /// link's target, else the detected URL or the path found on disk (with its line and
    /// column); and the hovered cell.
    pub fn link_preview(&self) -> Option<(String, (u16, u16))> {
        let cell = self.pointer.hovered.filter(|_| self.links.held)?;
        let text = match (&self.hover, &self.links.link) {
            (Some(osc8), _) => osc8.uri().to_owned(),
            (None, Some(link)) => match &link.target {
                Target::Url(url) => url.clone(),
                Target::Path {
                    path, line, column, ..
                } => match (line, column) {
                    (Some(l), Some(c)) => format!("{path}:{l}:{c}"),
                    (Some(l), None) => format!("{path}:{l}"),
                    _ => path.clone(),
                },
            },
            (None, None) => return None,
        };
        Some((text, cell))
    }
}

/// Height of the link preview, in points.
const TIP: f32 = 22.0;

/// The link preview: a small tooltip under the hovered cell (over it on the bottom rows),
/// kept inside the pane, the text cut at the pane's edge.
fn link_preview(s: &Term, p: &Pane, top: f32, blur: Blur) -> Option<El> {
    let (target, (cell_col, cell_row)) = p.link_preview()?;
    let m = &s.metrics;
    let [px, py, w, h] = p.rect;
    let style = TextStyle {
        size: 12.0,
        line_height: TIP,
        ..m.ui
    };
    let cell_x = m.pad[0] + f32::from(cell_col) * m.cell_w;
    let cell_y = m.pad[1] + f32::from(cell_row) * m.cell_h;
    let below = cell_y + m.cell_h + 4.0;
    let y = if below + TIP <= h {
        below
    } else {
        (cell_y - 4.0 - TIP).max(0.0)
    };
    if w <= 16.0 || h <= TIP {
        return None;
    }
    let width = (rune::text::advance(&target, style) + 17.0).min(w - 16.0);
    let x = cell_x.min(w - 8.0 - width).max(8.0);
    let tip = el()
        .key("link-preview")
        .size(width, TIP)
        .px(8.0)
        .radius(6.0)
        .label("Link")
        .child(
            text(target)
                .font(style)
                .color(color(s.theme().foreground))
                .truncate(),
        );
    Some(
        row()
            .key(format!("link-preview-{}", p.id))
            .absolute(px + x, top + py + y)
            .child(raised(s, tip, blur)),
    )
}

/// Width of the update notice, in points.
const NOTICE_W: f32 = 300.0;

/// The update notice in the bottom right corner: a newer release with its release notes and
/// download, or the answer to `check_for_updates`.
fn update_notice(s: &Term, notice: &Notice, blur: Blur) -> El {
    let theme = s.theme();
    let fg = color(theme.foreground);
    let muted = fg.alpha(crate::view::quiet(s));
    let title_style = TextStyle {
        size: 13.0,
        line_height: 18.0,
        weight: 500.0,
        ..s.metrics.ui
    };
    let meta = TextStyle {
        size: 12.0,
        line_height: 16.0,
        ..s.metrics.ui
    };
    let (title, detail) = match &notice.found {
        Found::Newer(r) => (
            format!("Termy {} is available", r.version),
            format!("You have {VERSION}."),
        ),
        Found::Downloading(r) => (
            format!("Downloading Termy {}…", r.version),
            format!("You have {VERSION}."),
        ),
        Found::Ready(r) => (
            format!("Termy {} is ready", r.version),
            "Restart to update. Your sessions keep running.".to_owned(),
        ),
        Found::Latest => (format!("Termy {VERSION} is up to date"), String::new()),
        Found::Failed(err) => ("Couldn't check for updates".to_owned(), err.clone()),
    };
    let close = el()
        .key("update-close")
        .size(22.0, 22.0)
        .radius(7.0)
        .center()
        .hover_fill(fg.alpha(0.06))
        .label("Close")
        .child(rune::icon(&CLOSE, 13.0).color(muted))
        .on_press(|s: &mut Term, tx: &mut Tx| {
            tx.instant();
            s.dismiss_update();
        });
    let mut words = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(text(title).font(title_style).color(fg));
    if !detail.is_empty() {
        words = words.child(text(detail).font(meta).color(muted).max_lines(3));
    }
    let mut card = col()
        .key("update")
        .w(NOTICE_W)
        .padding(12.0)
        .gap(10.0)
        .radius(14.0)
        .label("Update")
        .child(row().gap(8.0).child(words).child(close));
    if let Found::Newer(release) | Found::Ready(release) = &notice.found {
        let page = release.page.clone();
        let notes = button("update-notes", "Release notes", s, false).on_press(
            move |_: &mut Term, tx: &mut Tx| {
                let _ = tx.open_url(&page);
            },
        );
        let act = if let Found::Newer(release) = &notice.found {
            let download = release
                .download
                .clone()
                .unwrap_or_else(|| release.page.clone());
            button("update-download", "Download", s, true).on_press(
                move |_: &mut Term, tx: &mut Tx| {
                    let _ = tx.open_url(&download);
                },
            )
        } else {
            button("update-restart", "Restart", s, true)
                .on_press(|s: &mut Term, tx: &mut Tx| s.restart_to_update(tx))
        };
        card = card.child(row().gap(8.0).child(spacer()).child(notes).child(act));
    }
    let m = &s.metrics;
    col()
        .key("update-layer")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .px(m.pad[0].max(12.0))
        .pb(m.pad[1].max(12.0))
        .child(spacer())
        .child(row().child(spacer()).child(raised(s, card, blur)))
}

/// A text button one control high: the primary action in the text colour, or a quiet one.
pub fn button(key: &'static str, label: &'static str, s: &Term, primary: bool) -> El {
    let theme = s.theme();
    let fg = color(theme.foreground);
    let (fill, hover, ink) = if primary {
        (fg, fg.alpha(0.88), color(theme.background))
    } else {
        (fg.alpha(0.08), fg.alpha(0.13), fg)
    };
    el().key(key)
        .h(crate::view::CONTROL)
        .px(12.0)
        .radius(8.0)
        .center()
        .fill(fill)
        .hover_fill(hover)
        .label(label)
        .child(
            text(label)
                .font(TextStyle {
                    size: 12.0,
                    line_height: crate::view::CONTROL,
                    weight: 500.0,
                    ..s.metrics.ui
                })
                .color(ink),
        )
}
