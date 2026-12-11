//! The tab row in the band across the top of the window: a tab per tab, titled as
//! `[tabs]` says, marked with its programs' status (OSC 7501) and a bar for their progress
//! (OSC 9;4), with a close button as `tab_close_visibility` says and sized as
//! `tab_width_mode` says, then a button for a new tab.

use rune::{El, Icon, TextStyle, Tx, col, el, icon, row, text};
use termy_engine::config::{TabCloseVisibility, TabWidthMode};
use termy_engine::{ProgressState, StatusState};

use crate::app::Term;
use crate::chrome::{self, Band};
use crate::colors::color;
use crate::tabs::{TAB_GAP, Tab};
use crate::view::{CONTROL, quiet};

/// Size of the tab row's text.
const LABEL: f32 = 12.5;
/// Widest a tab gets, and an inactive tab under `tab_width_mode = "active_grow"`.
const TAB_MAX: f32 = 220.0;
const TAB_COMPACT: f32 = 120.0;
/// Size of a tab's close button.
const CLOSE: f32 = 16.0;
/// Outline Lunicons vendored in `assets/icons`.
static CLOSE_ICON: Icon = Icon::svg("x", include_str!("../assets/icons/x.svg"));
static NEW_ICON: Icon = Icon::svg("plus", include_str!("../assets/icons/plus.svg"));

/// The band across the top: the tabs (each pressed to show it, with a close button while the
/// pointer is over it) and a button for a new one, between the window's controls; or with
/// `tab_bar = "never"`, the window's title. Its empty space moves the window, and a double
/// press there zooms it as the system's titlebar setting says.
pub fn tab_row(s: &Term, band: &Band) -> El {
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
    let mac = chrome::mac();
    let mut tabs = row()
        .key("tabs")
        .h(CONTROL)
        .gap(TAB_GAP)
        .grow(1.0)
        .min_w(0.0);
    if !band.tabs {
        let title = text(crate::title::tab(s.tab(), &s.config.tabs))
            .font(style)
            .color(quiet)
            .truncate();
        let side = band.left.max(band.right);
        return band_box(
            band,
            side,
            side,
            tabs.center().child(title.key("window-title")),
        );
    }
    tabs = tabs.role("tablist").label_static("Tabs");
    if s.speech.active {
        tabs = tabs.on_a11y_action(crate::a11y::tab_action);
    }
    for (i, tab) in s.tabs.iter().enumerate() {
        let active = i == s.active;
        let hovered = s.tab_hover == Some(i);
        let focused = tab.focused();
        let fill = if let Some(tint) = focused.tab_color {
            color(tint).alpha(if active {
                0.26
            } else if hovered {
                0.18
            } else {
                0.11
            })
        } else if active {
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
        let widest = if cfg!(windows) {
            TAB_MAX
        } else {
            f32::INFINITY
        };
        let (grow, max) = match config.tab_width_mode {
            TabWidthMode::Uniform => (1.0, widest),
            TabWidthMode::Stable => (0.0, TAB_MAX),
            TabWidthMode::ActiveGrow if !active => (0.0, TAB_COMPACT),
            TabWidthMode::ActiveGrowSticky if !active && !tab.grown => (0.0, TAB_COMPACT),
            TabWidthMode::ActiveGrow | TabWidthMode::ActiveGrowSticky => (0.0, TAB_MAX),
        };
        let mark = focused.work.indicator.or_else(|| {
            tab_status(tab)
                .filter(|&state| state != StatusState::Done || !active)
                .and_then(|state| match state {
                    StatusState::Blocked => Some(theme.palette[3]),
                    StatusState::Error => Some(theme.palette[1]),
                    StatusState::Done => Some(theme.palette[2]),
                    _ => None,
                })
                .or_else(|| tab.attention.then_some(theme.palette[4]))
        });
        let number = match i {
            _ if !s.tab_hints => None,
            0..8 => Some(i + 1),
            _ if i + 1 == s.tabs.len() => Some(9),
            _ => None,
        };
        let mut title = row().h(CONTROL).gap(6.0).center_y().min_w(0.0);
        if let Some(n) = number {
            title = title.child(
                text(n.to_string())
                    .key("hint")
                    .font(TextStyle {
                        weight: 600.0,
                        ..style
                    })
                    .color(quiet),
            );
        }
        if let Some(mark) = mark {
            title = title.child(
                el().key("mark")
                    .size(6.0, 6.0)
                    .radius(3.0)
                    .fill(color(mark)),
            );
        }
        let name = crate::title::tab(tab, &s.config.tabs);
        title = title.child(match &tab.rename {
            Some(field) => crate::rename::field(field, i, style, fg),
            None => text(name.clone())
                .font(style)
                .color(focused.work.title_color.map(color).unwrap_or(if active {
                    fg
                } else {
                    quiet
                }))
                .truncate()
                .min_w(0.0),
        });
        let mut label = row()
            .key(format!("session-{}", tab.id))
            .role("tab")
            .label(name)
            .a11y_selected(active)
            .position_in_set(i + 1, s.tabs.len())
            .h(CONTROL)
            .px(CLOSE + 8.0)
            .center()
            .grow(grow)
            .min_w(0.0)
            .max_w(max)
            .radius(6.0)
            .fill(fill)
            .on_drag(move |s: &mut Term, d: &mut rune::Drag, tx: &mut Tx| s.drag_tab(i, d, tx))
            .on_hover_change(move |s: &mut Term, inside: bool, tx: &mut Tx| {
                tx.instant();
                if inside {
                    s.tab_hover = Some(i);
                } else if s.tab_hover == Some(i) {
                    s.tab_hover = None;
                }
            })
            .child(
                title
                    .key(format!("tab-{i}"))
                    .instant_changes()
                    .transition(rune::Transition::none()),
            );
        if s.tab_drag.as_ref().is_some_and(|d| d.index == i && d.moved) {
            label = label.live_offset(&s.tab_offset).raise();
        }
        if s.config.window.progress_indicator
            && let Some(bar) = progress_bar(s, tab)
        {
            label = label.child(bar);
        }
        if close {
            let button = crate::a11y::icon_button(el().key("close"), "Close tab")
                .size(CLOSE, CLOSE)
                .radius(4.0)
                .center()
                .on_press(move |s: &mut Term, tx: &mut Tx| {
                    tx.instant();
                    s.close_tab(i, tx);
                })
                .child(icon(&CLOSE_ICON, 12.0).color(quiet));
            let top = (CONTROL - CLOSE) / 2.0;
            label = label.child(if mac {
                button.pin(Some(4.0), Some(top), None, None)
            } else {
                button.pin(None, Some(top), Some(4.0), None)
            });
        } else if s.speech.active && s.tabs.len() > 1 {
            label = label.a11y_action("close", "Close tab", move |s: &mut Term, tx| {
                tx.instant();
                s.close_tab(i, tx);
            });
        }
        tabs = tabs.child(crate::motion::tab(label));
    }
    tabs = tabs.child(
        crate::a11y::icon_button(el().key("new-tab"), "New tab")
            .size(CONTROL, CONTROL)
            .radius(6.0)
            .center()
            .on_press(|s: &mut Term, tx: &mut Tx| {
                crate::motion::reflow(tx);
                s.new_tab();
                s.update_title(tx);
            })
            .child(icon(&NEW_ICON, 14.0).color(quiet)),
    );
    band_box(band, band.left, band.right, tabs)
}

/// The band with `content` between `left` and `right`: flush on the panes below, with no
/// line between them. Its empty space moves the window.
fn band_box(band: &Band, left: f32, right: f32, content: El) -> El {
    col()
        .key("band")
        .frame_motion(rune::Anim::INSTANT)
        .w_full()
        .h(band.bottom())
        .child(el().h(band.top))
        .child(
            row()
                .key("tab-row")
                .transition(rune::Transition::none())
                .w_full()
                .h(band.height)
                .pl(left)
                .pr(right)
                .center_y()
                .window_drag()
                .child(content),
        )
}

/// The most pressing program status among a tab's panes (OSC 7501).
fn tab_status(tab: &Tab) -> Option<StatusState> {
    let rank = |s: &StatusState| match s {
        StatusState::Idle | StatusState::Working => 0,
        StatusState::Done => 1,
        StatusState::Error => 2,
        StatusState::Blocked => 3,
    };
    tab.panes
        .iter()
        .filter_map(|p| p.work.status)
        .max_by_key(rank)
}

/// A thin bar along the bottom of a tab for the progress its focused pane (else another)
/// reports (OSC 9;4): the share done, or all of it, dimmer, with no percentage.
fn progress_bar(s: &Term, tab: &Tab) -> Option<El> {
    let (progress, _) = tab
        .focused()
        .work
        .progress
        .or_else(|| tab.panes.iter().find_map(|p| p.work.progress))?;
    let palette = &s.theme().palette;
    let (ink, share) = match progress.state {
        ProgressState::None => return None,
        ProgressState::Normal => (color(palette[4]), f32::from(progress.value) / 100.0),
        ProgressState::Error => (color(palette[1]), f32::from(progress.value.max(1)) / 100.0),
        ProgressState::Paused => (color(palette[3]), f32::from(progress.value.max(1)) / 100.0),
        ProgressState::Indeterminate => (color(palette[4]).alpha(0.5), 1.0),
    };
    Some(
        el().key("progress")
            .absolute(0.0, CONTROL - 2.0)
            .w_frac(share.clamp(0.0, 1.0))
            .h(2.0)
            .radius(1.0)
            .fill(ink),
    )
}
