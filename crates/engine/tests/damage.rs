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
        for _ in 0..40 {
            for _ in 0..1 + below(6) {
                t.feed(PIECES[below(PIECES.len() as u64) as usize].as_bytes());
                if below(8) == 0 {
                    t.scroll_display(below(7) as isize - 3);
                }
            }
            let screen: Vec<Vec<Cell>> = (0..t.rows()).map(|y| row(&t, y)).collect();
            for frame in &mut frames {
                frame.update(&t);
                assert_eq!(frame.rows, screen, "hint: {}", frame.hint);
            }
            t.clear_damage();
        }
    }
}
