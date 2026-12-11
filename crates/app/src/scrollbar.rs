//! The scrollbar (`[window] scrollbar_visibility`, `scrollbar_style`): a thumb along a pane's
//! right edge for where the view is in its history, shown while the view is scrolled back
//! (`on_scroll`, the default) or whenever there is history (`always`); never over a full-screen
//! program. Pressing or dragging along it scrolls there.

use rune::{Cursor, Drag, El, Tx, el};
use termy_engine::config::{ScrollbarStyle, ScrollbarVisibility};

use crate::app::{Term, View};
use crate::colors::color;
use crate::pane::Pane;

/// Width of the strip that takes the pointer, and of the thumb, in points.
const STRIP: f32 = 12.0;
const THUMB: f32 = 6.0;
/// Space around the thumb, and its least length.
const INSET: f32 = 3.0;
const MIN_THUMB: f32 = 24.0;

/// Pane `p`'s scrollbar, in its own coordinates, when it shows.
pub fn scrollbar(s: &Term, p: &Pane) -> Option<El> {
    let (history, offset) = p.scroll;
    let shown = match s.config.window.scrollbar_visibility {
        ScrollbarVisibility::Off => false,
        ScrollbarVisibility::Always => history > 0,
        ScrollbarVisibility::OnScroll => offset > 0,
    };
    let [_, _, w, h] = p.rect;
    if !shown || p.modes.alt_screen || w <= STRIP || h <= 2.0 * INSET + MIN_THUMB {
        return None;
    }
    let (track, top, length) = thumb(history, offset, p.size.1, h);
    let theme = s.theme();
    let ink = match s.config.window.scrollbar_style {
        ScrollbarStyle::Neutral => color(theme.foreground).alpha(0.30),
        ScrollbarStyle::MutedTheme => color(theme.palette[8]).alpha(0.70),
        ScrollbarStyle::Theme => color(theme.palette[4]).alpha(0.80),
    };
    let id = p.id;
    let rows = p.size.1;
    Some(
        el().key("scrollbar")
            .absolute(w - STRIP, 0.0)
            .size(STRIP, h)
            .cursor(Cursor::Default)
            .on_drag(move |s: &mut Term, d: &mut Drag, tx: &mut Tx| {
                tx.instant();
                s.on_pane(id, |s| {
                    let (history, offset) = s.pane().scroll;
                    let want = offset_at(d.y - INSET, track, history, rows);
                    s.refresh(View::By(want as isize - offset as isize), false);
                });
            })
            .child(
                el().absolute((STRIP - THUMB) / 2.0, INSET + top)
                    .size(THUMB, length)
                    .radius(THUMB / 2.0)
                    .fill(ink),
            ),
    )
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

/// How far back the view goes for the pointer `y` points down the track: the thumb's middle
/// follows the pointer.
fn offset_at(y: f32, track: f32, history: usize, rows: u16) -> usize {
    let total = (history + usize::from(rows)) as f32;
    let first = (y / track.max(1.0) * total - f32::from(rows) / 2.0).clamp(0.0, history as f32);
    history - first.round() as usize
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
    fn dragging_follows_the_thumb_middle() {
        assert_eq!(offset_at(0.0, 400.0, 76, 24), 76);
        assert_eq!(offset_at(400.0, 400.0, 76, 24), 0);
        assert_eq!(offset_at(200.0, 400.0, 76, 24), 38);
    }
}
