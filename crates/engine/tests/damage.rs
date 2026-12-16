//! Renderers that redraw only from damage stay identical to the screen.

mod common;

use common::*;
use termy_engine::{Cell, Terminal};

fn row(t: &Terminal, y: u16) -> Vec<Cell> {
    let row = t.viewport_row(y);
    (0..t.cols()).map(|x| row.cell(x)).collect()
}

/// What a renderer drew, per viewport row, updated only through damage.
struct Frame {
    rows: Vec<Vec<Cell>>,
    /// Move rows by the scroll hint and draw `redraw_rows`, or draw `rows`.
    hint: bool,
}

impl Frame {
    fn new(t: &Terminal, hint: bool) -> Self {
        Frame {
            rows: (0..t.rows()).map(|y| row(t, y)).collect(),
            hint,
        }
    }

    fn update(&mut self, t: &Terminal) {
        let d = t.damage();
        if d.is_all() {
            self.rows = (0..t.rows()).map(|y| row(t, y)).collect();
            return;
        }
        if !self.hint {
            for y in d.rows() {
                self.rows[y as usize] = row(t, y);
            }
            return;
        }
        if let Some(s) = d.scroll() {
            let (top, bottom) = (s.top as usize, s.bottom as usize);
            let old = self.rows.clone();
            for (y, row) in self.rows.iter_mut().enumerate().take(bottom + 1).skip(top) {
                let from = y as i64 + s.delta as i64;
                // Rows the move exposes hold nothing until drawn.
                *row = if (top as i64..=bottom as i64).contains(&from) {
                    old[from as usize].clone()
                } else {
                    Vec::new()
                };
            }
        }
        for y in d.redraw_rows() {
            self.rows[y as usize] = row(t, y);
        }
    }
}

#[test]
fn frames_drawn_from_damage_match_the_screen() {
    const PIECES: &[&str] = &[
        "abc",
        "界",
        "❤️",
        "\x1b[2P",
        "x",
        "\r\n",
        "\n\n\n",
        "\x1bM",
        "\x1b[2;5r",
        "\x1b[3;7r",
        "\x1b[r",
        "\x1b[3L",
        "\x1b[M",
        "\x1b[2S",
        "\x1b[T",
        "\x1b[6;1H",
        "\x1b[H",
        "\x1b[1;31mred\x1b[m",
        "\x1b[K",
        "\x1b[J",
        "\x1b[?1049h",
        "\x1b[?1049l",
        "\x1b[?69h\x1b[2;6s",
        "\x1b[?69l",
    ];
    let mut seed = 0x6c8e_9cf5_7093_2bd1u64;
    let mut below = move |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    for _ in 0..200 {
        let mut t = term(8, 8);
        t.clear_damage();
        let mut frames = [Frame::new(&t, true), Frame::new(&t, false)];
        let mut detailed = frames[0].rows.clone();
        for _ in 0..40 {
            for _ in 0..1 + below(6) {
                t.feed(PIECES[below(PIECES.len() as u64) as usize].as_bytes());
                if below(8) == 0 {
                    t.scroll_display(below(7) as isize - 3);
                }
            }
            let screen: Vec<Vec<Cell>> = (0..t.rows()).map(|y| row(&t, y)).collect();
            let previous = detailed.clone();
            for scroll in t.damage().scrolls() {
                let rows = &mut detailed[scroll.top as usize..=scroll.bottom as usize];
                let n = scroll.delta.unsigned_abs() as usize % rows.len();
                if scroll.delta > 0 {
                    rows.rotate_left(n);
                } else {
                    rows.rotate_right(n);
                }
            }
            for y in 0..t.rows() {
                if let Some(range) = t.damage().changed_columns(y) {
                    for x in range {
                        detailed[y as usize][x as usize] = t.viewport_row(y).cell(x);
                    }
                } else {
                    let source = t.damage().source_row(y).unwrap();
                    assert_eq!(previous[source as usize], screen[y as usize]);
                }
            }
            assert_eq!(detailed, screen);
            for frame in &mut frames {
                frame.update(&t);
                assert_eq!(frame.rows, screen, "hint: {}", frame.hint);
            }
            t.clear_damage();
        }
    }
}

#[test]
fn partial_redraw_and_independent_rotations() {
    let mut t = term(80, 10);
    t.clear_damage();
    t.feed(b"\x1b[4;16Ha\x1b[4;18Hb");
    let span = t.damage().changed_columns(3).unwrap();
    assert!(span.contains(&15) && span.contains(&17) && span.len() <= 5);
    t.clear_damage();
    t.feed(b"\x1b[1;4r\x1b[S\x1b[6;10r\x1b[T");
    assert_eq!(t.damage().scrolls().len(), 2);
    assert_eq!(t.damage().source_row(0), Some(1));
    assert_eq!(t.damage().source_row(9), Some(8));
    assert_eq!(t.damage().changed_columns(3), Some(0..80));
    assert_eq!(t.damage().changed_columns(5), Some(0..80));
}

#[test]
fn scroll_history_overflow_invalidates_reuse_for_one_frame() {
    let mut t = term(8, 6);
    t.clear_damage();
    // Disjoint regions keep adjacent moves from coalescing.
    for _ in 0..16 {
        t.feed(b"\x1b[1;3r\x1b[S\x1b[4;6r\x1b[T");
    }
    assert_eq!(t.damage().scrolls().len(), 32);
    t.feed(b"\x1b[1;3r\x1b[S");
    let damage = t.damage();
    assert!(damage.is_all());
    assert!(damage.scrolls().is_empty());
    assert!(damage.scroll().is_none());
    for y in 0..t.rows() {
        assert_eq!(damage.source_row(y), None);
        assert_eq!(damage.changed_columns(y), Some(0..t.cols()));
    }

    t.clear_damage();
    t.feed(b"\x1b[S");
    assert_eq!(t.damage().source_row(0), Some(1));
    assert_eq!(t.damage().changed_columns(2), Some(0..8));
    assert_eq!(t.damage().changed_columns(3), None);
}

#[test]
fn a_wide_character_wrapping_inside_side_margins_redraws_its_spacer() {
    let mut t = term(10, 3);
    t.feed(b"\x1b[1;10Hx\x1b[?69h\x1b[3;10s\x1b[1;10H");
    let mut frame = Frame::new(&t, false);
    t.clear_damage();
    t.feed("中".as_bytes());
    frame.update(&t);
    let screen: Vec<_> = (0..t.rows()).map(|y| row(&t, y)).collect();
    assert_eq!(frame.rows, screen);
}
