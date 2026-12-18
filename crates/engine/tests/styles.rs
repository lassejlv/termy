//! Style ids: 18 bits per cell, reclaimed by mark and sweep, with the oldest
//! scrollback compacted to palette colors when most ids are live.

mod common;

use termy_engine::{Color, Terminal, TerminalOptions};

const COLS: u16 = 200;
const ROWS: u16 = 50;

fn term() -> Terminal {
    Terminal::new(TerminalOptions {
        cols: COLS,
        rows: ROWS,
        scrollback_lines: 10_000,
        ..Default::default()
    })
}

fn rgb(n: u32) -> Color {
    Color::Rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)
}

/// Feeds `lines` full lines whose every cell has a foreground never used before.
fn truecolor_lines(t: &mut Terminal, lines: u32) {
    for line in 0..lines {
        let mut s = String::new();
        for x in 0..COLS as u32 {
            let n = line * COLS as u32 + x;
            s.push_str(&format!(
                "\x1b[38;2;{};{};{}mx",
                n >> 16,
                (n >> 8) & 0xff,
                n & 0xff
            ));
        }
        s.push_str("\x1b[m\r\n");
        t.feed(s.as_bytes());
    }
}

/// The foreground of every cell of every line, oldest line first.
fn foregrounds(t: &mut Terminal) -> Vec<Vec<Color>> {
    let mut lines = Vec::new();
    t.scroll_display(t.history_len() as isize);
    loop {
        let offset = t.display_offset();
        let take = if offset == 0 {
            ROWS
        } else {
            (offset as u16).min(ROWS)
        };
        for y in 0..take {
            let row = t.viewport_row(y);
            lines.push(row.cells().iter().map(|c| t.style(c.style()).fg).collect());
        }
        if offset == 0 {
            return lines;
        }
        t.scroll_display(-(take as isize));
    }
}

#[test]
fn two_hundred_thousand_truecolor_styles_stay_exact() {
    let mut t = term();
    truecolor_lines(&mut t, 1000);
    let lines = foregrounds(&mut t);
    for (line, fgs) in lines.iter().take(1000).enumerate() {
        let expected: Vec<Color> = (0..COLS as u32)
            .map(|x| rgb(line as u32 * COLS as u32 + x))
            .collect();
        assert_eq!(fgs, &expected, "line {line}");
    }
}

#[test]
fn pressure_compacts_the_oldest_scrollback_and_keeps_the_screen_exact() {
    let mut t = term();
    let fed = 1600;
    truecolor_lines(&mut t, fed);
    let lines = foregrounds(&mut t);
    let mut reduced = 0;
    for (line, fgs) in lines.iter().take(fed as usize).enumerate() {
        for (x, fg) in fgs.iter().enumerate() {
            let exact = rgb(line as u32 * COLS as u32 + x as u32);
            match fg {
                Color::Indexed(_) => reduced += 1,
                fg => assert_eq!(*fg, exact, "line {line} col {x}"),
            }
            if line + 300 >= fed as usize {
                assert_eq!(*fg, exact, "recent line {line} col {x}");
            }
        }
    }
    assert!(reduced > 0, "nothing was compacted");
    assert!(
        matches!(lines[0][0], Color::Indexed(_)),
        "the oldest line is compacted"
    );
    // New output still gets exact colors.
    t.feed(b"\x1b[38;2;1;2;3mnew");
    let row = t.viewport_row(t.cursor().y);
    assert_eq!(t.style(row.cell(0).style()).fg, Color::Rgb(1, 2, 3));
}

#[test]
fn a_full_table_without_scrollback_falls_back_to_palette_colors() {
    let mut t = Terminal::new(TerminalOptions {
        cols: 600,
        rows: 500,
        scrollback_lines: 0,
        ..Default::default()
    });
    // 300 000 cells, each with a new color: more than there are style ids.
    let mut s = String::new();
    for n in 0..300_000u32 {
        s.push_str(&format!(
            "\x1b[38;2;{};{};{}mx",
            n >> 16,
            (n >> 8) & 0xff,
            n & 0xff
        ));
    }
    t.feed(s.as_bytes());
    let fg = |t: &Terminal, x: u16, y: u16| t.style(t.viewport_row(y).cell(x).style()).fg;
    assert_eq!(fg(&t, 0, 0), rgb(0));
    assert_eq!(fg(&t, 1, 1), rgb(601));
    assert!(matches!(fg(&t, 599, 499), Color::Indexed(_)));
}
