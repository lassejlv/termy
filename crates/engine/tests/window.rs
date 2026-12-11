//! Programs resizing the screen: DECCOLM, DECSCPP and XTWINOPS 8, allowed by
//! DEC private mode 40.

mod common;

use common::*;
use termy_engine::{Event, Terminal};

fn events(t: &mut Terminal) -> Vec<Event> {
    t.drain_events().collect()
}

fn size(t: &Terminal) -> (u16, u16) {
    (t.cols(), t.rows())
}

#[test]
fn deccolm_clears_and_homes_without_resizing_by_default() {
    let mut t = run(80, 5, "abc\x1b[3;4r\x1b[4;5H\x1b[?3h");
    assert_eq!(size(&t), (80, 5));
    assert_eq!(t.text(), "");
    assert_eq!(pos(&t), (0, 0));
    assert!(events(&mut t).is_empty());
    // Margins are reset: a linefeed at row 4 scrolls the whole screen.
    t.feed(b"\x1b[5;1Hx\n");
    assert_eq!(t.text(), "\n\n\nx");
    t.feed(b"\x1b[?3$p");
    assert_eq!(reply(&mut t), "\x1b[?3;2$y");
}

#[test]
fn deccolm_resizes_when_mode_40_allows() {
    let mut t = run(80, 5, "\x1b[?40$p\x1b[?40h\x1b[?40$p");
    assert_eq!(reply(&mut t), "\x1b[?40;2$y\x1b[?40;1$y");
    t.feed(b"abc\x1b[?3h\x1b[1;130Hx");
    assert_eq!(size(&t), (132, 5));
    assert_eq!(
        events(&mut t),
        [Event::ResizeRequest { cols: 132, rows: 5 }]
    );
    // The output after the request lands at the new width, on a cleared screen.
    assert_eq!(t.text(), format!("{}x", " ".repeat(129)));
    t.feed(b"\x1b[?3$p");
    assert_eq!(reply(&mut t), "\x1b[?3;1$y");
    t.feed(b"\x1b[?3l");
    assert_eq!(size(&t), (80, 5));
    assert_eq!(events(&mut t), [Event::ResizeRequest { cols: 80, rows: 5 }]);
    assert_eq!(t.text(), "");
    // Already 80 columns: cleared again, but nothing to resize.
    t.feed(b"y\x1b[?3l");
    assert!(events(&mut t).is_empty());
    assert_eq!(t.text(), "");
}

#[test]
fn decscpp_selects_80_or_132_columns() {
    let mut t = run(100, 4, "\x1b[132$|");
    assert_eq!(size(&t), (100, 4), "not without mode 40");
    t.feed(b"ab\x1b[?40h\x1b[132$|");
    assert_eq!(size(&t), (132, 4));
    assert_eq!(t.text(), "ab", "DECSCPP does not clear");
    t.feed(b"\x1b[100$|");
    assert_eq!(size(&t), (132, 4), "only 80 and 132");
    t.feed(b"\x1b[$|");
    assert_eq!(size(&t), (80, 4));
    assert_eq!(
        events(&mut t),
        [
            Event::ResizeRequest { cols: 132, rows: 4 },
            Event::ResizeRequest { cols: 80, rows: 4 }
        ]
    );
}

#[test]
fn xtwinops_8_resizes_the_text_area() {
    let mut t = run(80, 24, "\x1b[8;30;100t");
    assert_eq!(size(&t), (80, 24), "not without mode 40");
    t.feed(b"\x1b[?40h\x1b[8;30;100t");
    assert_eq!(size(&t), (100, 30));
    // Omitted or zero dimensions keep their size; huge ones are capped.
    t.feed(b"\x1b[8;;120t");
    assert_eq!(size(&t), (120, 30));
    t.feed(b"\x1b[8;0;0t\x1b[8t");
    assert_eq!(size(&t), (120, 30));
    t.feed(b"\x1b[8;65535;65535t");
    assert_eq!(size(&t), (1000, 1000));
    assert_eq!(
        events(&mut t),
        [
            Event::ResizeRequest {
                cols: 100,
                rows: 30
            },
            Event::ResizeRequest {
                cols: 120,
                rows: 30
            },
            Event::ResizeRequest {
                cols: 1000,
                rows: 1000
            }
        ]
    );
    t.feed(b"\x1b[18t");
    assert_eq!(reply(&mut t), "\x1b[8;1000;1000t");
}

#[test]
fn reset_forgets_mode_40() {
    let mut t = run(80, 4, "\x1b[?40h\x1bc\x1b[?3h");
    assert_eq!(size(&t), (80, 4));
    assert!(events(&mut t).is_empty());
}

#[test]
fn embedder_sizes_are_clamped_to_4096() {
    let mut t = Terminal::new(termy_engine::TerminalOptions {
        cols: u16::MAX,
        rows: 2,
        scrollback_lines: 0,
        ..Default::default()
    });
    assert_eq!(size(&t), (Terminal::MAX_SIZE, 2));
    t.resize(5000, 3);
    assert_eq!(size(&t), (4096, 3));
    t.resize(4, u16::MAX);
    assert_eq!(size(&t), (4, 4096));
}

#[test]
fn in_band_size_reports() {
    let mut t = common::term(80, 24);
    t.feed(b"\x1b[?2048$p");
    assert_eq!(common::reply(&mut t), "\x1b[?2048;2$y");
    t.feed(b"\x1b[?2048h");
    assert_eq!(
        common::reply(&mut t),
        "\x1b[48;24;80;0;0t",
        "a report as it is enabled"
    );
    t.set_cell_pixel_size(9, 18);
    assert_eq!(common::reply(&mut t), "\x1b[48;24;80;432;720t");
    t.set_cell_pixel_size(9, 18);
    t.resize(80, 24);
    assert_eq!(t.take_output(), None, "nothing changed");
    t.resize(100, 30);
    assert_eq!(common::reply(&mut t), "\x1b[48;30;100;540;900t");
    t.feed(b"\x1b[?2048h");
    assert_eq!(
        common::reply(&mut t),
        "\x1b[48;30;100;540;900t",
        "enabling again reports"
    );
    t.feed(b"\x1b[?2048l");
    t.resize(80, 24);
    assert_eq!(t.take_output(), None);
    t.feed(b"\x1bc\x1b[?2048h");
    assert_eq!(
        common::reply(&mut t),
        "\x1b[48;24;80;432;720t",
        "RIS keeps the cell size"
    );
}

#[test]
fn color_scheme_queries_and_updates() {
    use termy_engine::{ColorScheme, Palette, Rgb};
    let mut t = common::term(10, 3);
    t.feed(b"\x1b[?996n");
    assert_eq!(
        common::reply(&mut t),
        "\x1b[?997;1n",
        "dark from the default background"
    );
    let light = Palette {
        background: Rgb::new(0xfa, 0xf4, 0xe8),
        ..Palette::default()
    };
    t.set_palette(light.clone());
    assert_eq!(t.take_output(), None, "no updates until mode 2031");
    assert_eq!(t.color_scheme(), ColorScheme::Light);
    t.feed(b"\x1b[?2031h");
    t.set_color_scheme(ColorScheme::Dark);
    assert_eq!(common::reply(&mut t), "\x1b[?997;1n");
    t.set_color_scheme(ColorScheme::Dark);
    assert_eq!(t.take_output(), None, "no change, no report");
    t.set_palette(light);
    assert_eq!(
        common::reply(&mut t),
        "\x1b[?997;1n",
        "a palette change reports the set scheme"
    );
    t.feed(b"\x1b[?2031$p\x1bc\x1b[?996n");
    assert_eq!(
        common::reply(&mut t),
        "\x1b[?2031;1$y\x1b[?997;1n",
        "RIS keeps the scheme"
    );
    t.feed(b"\x1b[?2031$p");
    assert_eq!(common::reply(&mut t), "\x1b[?2031;2$y");
}
