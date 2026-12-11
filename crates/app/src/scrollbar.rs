//! The scrollbar (`[window] scrollbar_visibility`, `scrollbar_style`): an overlay thumb along a
//! pane's right edge for where the view is in its history, drawn over the cells as macOS's
//! overlay scrollers are. `on_scroll` (the default) shows it while the view scrolls and for a
//! moment after, and while the pointer is over the pane's right edge, then fades it out;
//! `always` shows it whenever there is history; never over a full-screen program. The thumb
//! widens under the pointer. Dragging it scrolls the view with it; pressing the track beside it
//! jumps there and drags on from the pointer.

use rune::{Cursor, Drag, El, Phase, Transition, Tx, el};
use termy_engine::config::{ScrollbarStyle, ScrollbarVisibility};

use crate::app::{Term, View};
use crate::colors::color;
use crate::layout::PaneId;
use crate::pane::Pane;

/// Width of the strip that takes the pointer, and of the thumb at rest and under the pointer,
/// in points.
const STRIP: f32 = 14.0;
const THUMB: f32 = 6.0;
const THUMB_WIDE: f32 = 9.0;
/// Space around the thumb, and its least length.
const INSET: f32 = 3.0;
const MIN_THUMB: f32 = 24.0;
/// How long the thumb stays after the view last moved, in seconds.
const LINGER: f64 = 1.2;

/// Which panes' thumbs show, under `on_scroll`.
#[derive(Default)]
pub struct Showing(Vec<Seen>);

struct Seen {
    pane: PaneId,
    /// The pane's view (history length, lines back) when last looked at.
    offset: usize,
    /// When the view last moved.
    moved: f64,
    /// The pointer is over the strip, or drags the thumb.
    held: bool,
    shown: bool,
}

impl Showing {
    fn get(&self, pane: PaneId) -> Option<&Seen> {
        self.0.iter().find(|s| s.pane == pane)
    }

    fn seen(&mut self, pane: PaneId, offset: usize) -> &mut Seen {
        let at = match self.0.iter().position(|s| s.pane == pane) {
            Some(at) => at,
            None => {
                self.0.push(Seen {
                    pane,
                    offset,
                    moved: f64::NEG_INFINITY,
                    held: false,
                    shown: false,
                });
                self.0.len() - 1
            }
        };
        &mut self.0[at]
    }
}

impl Term {
    /// Notes which panes on screen scrolled, and shows or hides their thumbs, asking for a
    /// wake when one should go. Returns whether any showed or went.
    pub fn track_scrollbars(&mut self, now: f64, tx: &mut Tx) -> bool {
        if self.config.window.scrollbar_visibility != ScrollbarVisibility::OnScroll {
            return false;
        }
        let tab = &self.tabs[self.active];
        let showing = &mut self.extras.scrollbars;
        showing
            .0
            .retain(|s| tab.panes.iter().any(|p| p.id == s.pane));
        let mut changed = false;
        let mut next: Option<f64> = None;
        for p in tab.visible() {
            let seen = showing.seen(p.id, p.scroll.1);
            if seen.offset != p.scroll.1 {
                seen.offset = p.scroll.1;
                seen.moved = now;
            }
            let left = LINGER - (now - seen.moved);
            let shown = seen.held || left > 0.0;
            if left > 0.0 && !seen.held {
                next = Some(next.map_or(left, |n| n.min(left)));
            }
            changed |= shown != seen.shown;
            seen.shown = shown;
        }
        if let Some(left) = next {
            tx.wake_after(std::time::Duration::from_secs_f64(left));
        }
        changed
    }

    fn hold_scrollbar(&mut self, pane: PaneId, held: bool) {
        let offset = self.any_pane(pane).map_or(0, |p| p.scroll.1);
        let seen = self.extras.scrollbars.seen(pane, offset);
        seen.held = held;
        if held {
            seen.shown = true;
        }
    }
}

/// Pane `p`'s scrollbar, in its own coordinates: the strip along its right edge, and the thumb
/// in it when it shows.
pub fn scrollbar(s: &Term, p: &Pane) -> Option<El> {
    let (history, offset) = p.scroll;
    let visibility = s.config.window.scrollbar_visibility;
    let [_, _, w, h] = p.rect;
    if visibility == ScrollbarVisibility::Off
        || history == 0
        || p.modes.alt_screen
        || w <= STRIP
        || h <= 2.0 * INSET + MIN_THUMB
    {
        return None;
    }
    let seen = s.extras.scrollbars.get(p.id);
    let held = seen.is_some_and(|s| s.held);
    let shown = visibility == ScrollbarVisibility::Always || seen.is_some_and(|s| s.shown);
    let (_, top, length) = thumb(history, offset, p.size.1, h);
    let theme = s.theme();
    let ink = match s.config.window.scrollbar_style {
        ScrollbarStyle::Neutral => color(theme.foreground).alpha(if held { 0.45 } else { 0.32 }),
        ScrollbarStyle::MutedTheme => color(theme.palette[8]).alpha(if held { 0.9 } else { 0.7 }),
        ScrollbarStyle::Theme => color(theme.palette[4]).alpha(if held { 0.95 } else { 0.8 }),
    };
    let id = p.id;
    let rows = p.size.1;
    let mut strip = el()
        .key("scrollbar-strip")
        .absolute(w - STRIP, 0.0)
        .size(STRIP, h)
        .cursor(Cursor::Default)
        .on_hover_change(move |s: &mut Term, inside, _: &mut Tx| {
            s.hold_scrollbar(id, inside);
        })
        .on_drag(move |s: &mut Term, d: &mut Drag, tx: &mut Tx| {
            tx.instant();
            s.on_pane(id, |s| {
                let (history, offset) = s.pane().scroll;
                let h = s.pane().rect[3];
                let (track, top, length) = thumb(history, offset, rows, h);
                let y = d.y - INSET;
                if d.phase == Phase::Down {
                    let on_thumb = (top..=top + length).contains(&y);
                    d.data = if on_thumb { y - top } else { length / 2.0 };
                }
                let want = offset_for_top(y - d.data, track, length, history);
                s.refresh(View::By(want as isize - offset as isize), false);
            });
            s.hold_scrollbar(id, d.phase != Phase::Up);
        });
    if shown {
        let width = if held { THUMB_WIDE } else { THUMB };
        strip = strip.child(
            el().key("scrollbar")
                .absolute(STRIP - INSET - width, INSET + top)
                .size(width, length)
                .radius(width / 2.0)
                .fill(ink)
                .transition(Transition::opacity()),
        );
    }
    Some(strip)
}

/// The track's length, then the thumb's top and length along it, for `history` lines of
/// history scrolled back `offset` over `rows` rows, in a pane `h` points tall.
fn thumb(history: usize, offset: usize, rows: u16, h: f32) -> (f32, f32, f32) {
    let track = h - 2.0 * INSET;
    let total = (history + usize::from(rows)).max(1) as f32;
    let length = (f32::from(rows) / total * track).clamp(MIN_THUMB, track);
    let first = history.saturating_sub(offset) as f32;
    let top = (first / (total - f32::from(rows)).max(1.0)) * (track - length);
    (track, top.clamp(0.0, track - length), length)
}

/// How far back the view goes with the thumb's top `top` points down a `track` long track.
fn offset_for_top(top: f32, track: f32, length: f32, history: usize) -> usize {
    let room = (track - length).max(1.0);
    let first = (top / room).clamp(0.0, 1.0) * history as f32;
    history - (first.round() as usize).min(history)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_thumb_shows_the_view_in_the_history() {
        let (track, top, length) = thumb(76, 0, 24, 406.0);
        assert_eq!(track, 400.0);
        assert_eq!(length, 96.0);
        assert_eq!(top, track - length, "at the bottom");
        let (_, top, _) = thumb(76, 76, 24, 406.0);
        assert_eq!(top, 0.0, "at the top");
        let (_, _, length) = thumb(100_000, 0, 24, 406.0);
        assert_eq!(length, MIN_THUMB);
    }

    #[test]
    fn the_thumb_top_maps_back_to_the_view() {
        assert_eq!(offset_for_top(0.0, 400.0, 96.0, 76), 76);
        assert_eq!(offset_for_top(-30.0, 400.0, 96.0, 76), 76, "past the top");
        assert_eq!(offset_for_top(304.0, 400.0, 96.0, 76), 0);
        assert_eq!(offset_for_top(152.0, 400.0, 96.0, 76), 38);
        for offset in [0, 1, 37, 75, 76] {
            let (track, top, length) = thumb(76, offset, 24, 406.0);
            assert_eq!(offset_for_top(top, track, length, 76), offset, "round trip");
        }
    }
}
