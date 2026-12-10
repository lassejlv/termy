#![allow(dead_code)]

use termy_engine::{Cell, Style, Terminal, TerminalOptions};

pub fn term(cols: u16, rows: u16) -> Terminal {
    Terminal::new(TerminalOptions {
        cols,
        rows,
        scrollback_lines: 100,
        ..Default::default()
    })
}

/// Terminal after feeding `input`.
pub fn run(cols: u16, rows: u16, input: &str) -> Terminal {
    let mut t = term(cols, rows);
    t.feed(input.as_bytes());
    t
}

pub fn cell(t: &Terminal, x: u16, y: u16) -> Cell {
    t.viewport_row(y).cell(x)
}

pub fn style(t: &Terminal, x: u16, y: u16) -> Style {
    *t.style(cell(t, x, y).style())
}

pub fn pos(t: &Terminal) -> (u16, u16) {
    let c = t.cursor();
    (c.x, c.y)
}

pub fn reply(t: &mut Terminal) -> String {
    String::from_utf8(t.take_output().unwrap_or_default()).unwrap()
}

/// Screen text with every row padded to the full width, so positions are visible.
pub fn grid(t: &Terminal) -> Vec<String> {
    (0..t.rows())
        .map(|y| {
            let row = t.viewport_row(y);
            (0..t.cols())
                .map(|x| {
                    let c = row.cell(x);
                    t.grapheme(&c)
                        .map(str::to_owned)
                        .unwrap_or_else(|| c.char().unwrap_or('.').to_string())
                })
                .collect()
        })
        .collect()
}
