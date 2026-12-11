use termy_engine::{Config, TerminalOptions};

use super::*;
use crate::focus::Fade;

fn scan(bytes: &str) -> Builder {
    scan_faded(bytes, None)
}

fn scan_faded(bytes: &str, fade: Option<Fade>) -> Builder {
    let mut t = Terminal::new(TerminalOptions {
        cols: 40,
        rows: 2,
        ..Default::default()
    });
    t.feed(bytes.as_bytes());
    let metrics = Metrics::measure(&Config::default(), 1.0);
    let mut b = Builder::default();
    let look = Look {
        fade,
        ..look(&metrics)
    };
    b.scan(&t, 0, &look, Rgb::default(), None, &[]);
    b
}

fn look(metrics: &Metrics) -> Look<'_> {
    Look {
        metrics,
        selection: None,
        selection_bg: Rgb::default(),
        selection_fg: None,
        hover: None,
        link: None,
        blink_off: false,
        search: None,
        cell_alpha: 1.0,
        fade: None,
    }
}

fn pins(b: &Builder) -> Vec<(u16, u16, &str)> {
    b.pins
        .iter()
        .map(|p| (p.col, p.width, &b.pin_text[p.text.clone()]))
        .collect()
}

#[test]
fn forced_widths_place_following_text_at_the_exact_cell_boundary() {
    let b = scan("\x1b]66;w=1;👨‍👩‍👧\x07A\x1b]66;w=2;x\x07B\x1b]66;w=1;🐈\x07C");
    assert_eq!(pins(&b)[..2], [(0, 1, "👨‍👩‍👧"), (2, 2, "x")]);
    assert_eq!(b.text.chars().nth(1), Some('A'));
    assert_eq!(b.text.chars().nth(4), Some('B'));
    assert_eq!(b.text.chars().nth(6), Some('C'));
    let metrics = Metrics::measure(&Config::default(), 1.0);
    for p in &b.pins {
        let text = &b.pin_text[p.text.clone()];
        let style = rune::TextStyle {
            size: p.size,
            ..metrics.style
        };
        let right = rune::text::ink(text, style).map_or_else(
            || rune::text::advance(text, style),
            |ink| ink.bounds[0] + ink.bounds[2],
        );
        assert!(
            right <= f32::from(p.width) * metrics.cell_w + 1.0,
            "{text}: {right}"
        );
    }
}

#[test]
fn selection_runs_stay_with_the_ink_even_on_a_colored_row() {
    let mut t = Terminal::new(TerminalOptions {
        cols: 8,
        rows: 1,
        ..Default::default()
    });
    t.feed(b"\x1b[48;2;200;0;0mABCDEFGH");
    let metrics = Metrics::measure(&Config::default(), 1.0);
    let mut builder = Builder::default();
    let bg = Rgb::new(0, 0, 0);
    let red = Rgb::new(200, 0, 0);
    builder.scan(&t, 0, &look(&metrics), bg, Some((2, 6)), &[]);
    assert_eq!(builder.fills, [(0, 2, red), (6, 8, red)]);
    assert_eq!(builder.highlights, [(2, 6, bg)]);
    builder.scan(&t, 0, &look(&metrics), bg, None, &[]);
    assert_eq!(builder.fills, [(0, 8, red)]);
    assert!(builder.highlights.is_empty());
}

#[test]
fn a_brahmic_word_shapes_as_one_run_over_its_cells() {
    let b = scan("हिन्दी x न्ह \x1b[1mน้ำ");
    assert_eq!(pins(&b), [(0, 5, "हिन्दी"), (8, 2, "न्ह"), (11, 2, "น้ำ")]);
}

/// Random rows of joining scripts, marks, clusters, wide and drawn characters in changing
/// styles: a row's line holds one character per column, and its pins sit inside the row,
/// in order, without overlapping. Rounds: `TERMY_FUZZ_ROUNDS` (default 200).
#[test]
fn random_rows_keep_their_columns() {
    const PIECES: &[&str] = &[
        "a",
        " ",
        "क",
        "ि",
        "्",
        "ष",
        "\u{200d}",
        "\u{301}",
        "น",
        "้",
        "ำ",
        "漢",
        "🦀",
        "👍🏽",
        "❤\u{fe0f}",
        "⏺",
        "⎿",
        "\u{f07b}",
        "─",
        "▛",
        "✻",
        "\u{e0b4}",
        "\x1b[1m",
        "\x1b[32m",
        "\x1b[0m",
        "\x1b[7m",
        "\x1b[8m",
        "\r\n",
        "\x1b[H",
        "\x1b[3G",
        "\x1b[2K",
    ];
    let rounds = std::env::var("TERMY_FUZZ_ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(200u64);
    let metrics = Metrics::measure(&Config::default(), 1.0);
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = move |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    let mut b = Builder::default();
    for _ in 0..rounds {
        let cols = 1 + next(24) as u16;
        let mut t = Terminal::new(TerminalOptions {
            cols,
            rows: 3,
            ..Default::default()
        });
        let input: String = (0..next(80)).map(|_| PIECES[next(PIECES.len())]).collect();
        t.feed(input.as_bytes());
        for y in 0..3 {
            b.scan(&t, y, &look(&metrics), Rgb::default(), None, &[]);
            assert_eq!(b.text.chars().count(), usize::from(cols), "{input:?}");
            let mut end = 0;
            for p in &b.pins {
                assert!(p.col >= end && p.width > 0, "{input:?}");
                assert!(!b.pin_text[p.text.clone()].is_empty(), "{input:?}");
                end = p.col + p.width;
            }
            assert!(end <= cols, "{input:?}");
            let _ = b.grid_row(&metrics, false, 1.0);
        }
    }
}

#[test]
fn an_icon_followed_by_a_blank_cell_draws_over_both() {
    let b = scan("\u{f07b} src \u{f00c}ok \u{f02a2}");
    assert_eq!(
        pins(&b),
        [(0, 2, "\u{f07b}"), (6, 1, "\u{f00c}"), (10, 2, "\u{f02a2}")]
    );
}

#[test]
fn braille_is_drawn_in_runs_of_three_and_a_spinner_keeps_the_font() {
    let b = scan("⠋ ok ⣀⣤ ⣀⣤⣶⣿ ╱╲╳");
    let cols: Vec<u16> = b.boxes.iter().map(|&(col, _, _)| col).collect();
    assert_eq!(cols, [8, 9, 10, 11, 13, 14, 15]);
    let font = b.text.contains('⠋') || pins(&b).iter().any(|p| p.2 == "⠋");
    assert!(font, "the spinner keeps the font's glyph");
}

#[test]
fn status_marks_are_shapes_in_the_text_colour() {
    let b = scan("\x1b[32m⏺\x1b[0m ⎿ ⏵⏵ ⧉");
    assert_eq!(pins(&b), []);
    let cols: Vec<u16> = b.boxes.iter().map(|&(col, _, _)| col).collect();
    assert_eq!(cols, [0, 2, 4, 5, 7]);
    assert_ne!(b.boxes[0].2, b.boxes[1].2);
}

#[test]
fn a_faded_row_moves_its_text_and_backgrounds_towards_the_pane_background() {
    let fade = Fade {
        text: 0.5,
        background: 0.25,
        drain: 0.0,
    };
    let bytes = "\x1b[38;2;200;100;0;48;2;0;0;200mX\x1b[0m ok";
    let (plain, faded) = (scan(bytes), scan_faded(bytes, Some(fade)));
    assert_eq!(plain.fills, [(0, 1, Rgb::new(0, 0, 200))]);
    assert_eq!(faded.fills, [(0, 1, Rgb::new(0, 0, 150))]);
    let ink = |b: &Builder| b.spans[0].color.unwrap();
    assert_eq!(ink(&plain), colors::color(Rgb::new(200, 100, 0)));
    assert_eq!(ink(&faded), colors::color(Rgb::new(100, 50, 0)));
}
