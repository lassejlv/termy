//! DECRQPSR / DECRSPS presentation state, DECST8C, XTSAVE / XTRESTORE and the SGR stack.

mod common;

use common::*;
use termy_engine::{Attrs, Color};

#[test]
fn cursor_information_round_trips() {
    let mut t = term(20, 5);
    t.feed(b"\x1b[3;7H\x1b[1;4;7m\x1b[1\"q\x1b)0\x1b*0\x1bN\x1b[1$w");
    let report = reply(&mut t);
    // Row 3, column 7, page 1; bold + underline + inverse (0x4b 'K'); protected ('A');
    // SS2 pending ('B'); GL 0, GR 2; no 96-character sets ('@'); G0-G3 = B 0 0 B.
    assert_eq!(report, "\x1bP1$u3;7;1;K;A;B;0;2;@;B00B\x1b\\");
    let body = &report[5..report.len() - 2];
    let mut u = term(20, 5);
    u.feed(format!("\x1bP1$t{body}\x1b\\").as_bytes());
    u.feed(b"\x1b[1$w");
    assert_eq!(reply(&mut u), report, "restored");
    assert_eq!(pos(&u), (6, 2));
    u.feed(b"q");
    assert_eq!(
        cell(&u, 6, 2).char(),
        Some('─'),
        "the single shift to G2 (DEC special)"
    );
}

#[test]
fn tab_stops_round_trip() {
    let mut t = term(20, 2);
    t.feed(b"\x1b[2$w");
    assert_eq!(reply(&mut t), "\x1bP2$u9/17\x1b\\");
    t.feed(b"\x1b[3g\x1b[1;4H\x1bH\x1b[1;12H\x1bH\x1b[2$w");
    assert_eq!(reply(&mut t), "\x1bP2$u4/12\x1b\\");
    t.feed(b"\x1bP2$t3/5/19\x1b\\\x1b[2$w");
    assert_eq!(reply(&mut t), "\x1bP2$u3/5/19\x1b\\");
    t.feed(b"\x1b[?5W\x1b[2$w");
    assert_eq!(reply(&mut t), "\x1bP2$u9/17\x1b\\", "DECST8C");
}

#[test]
fn xtsave_and_xtrestore() {
    let mut t = term(10, 2);
    t.feed(b"\x1b[?1h\x1b[?2004h\x1b[?1;2004;7s\x1b[?1l\x1b[?2004l\x1b[?7l");
    assert!(!t.input_modes().app_cursor && !t.input_modes().bracketed_paste);
    t.feed(b"\x1b[?1;2004r");
    assert!(t.input_modes().app_cursor && t.input_modes().bracketed_paste);
    t.feed(b"\x1b[?7$p");
    assert_eq!(
        reply(&mut t),
        "\x1b[?7;2$y",
        "only the listed modes come back"
    );
    t.feed(b"\x1b[?7r\x1b[?7$p");
    assert_eq!(reply(&mut t), "\x1b[?7;1$y");
    t.feed(b"\x1b[?9999s\x1b[?9999r");
}

#[test]
fn the_sgr_stack() {
    let mut t = term(10, 2);
    let pen = |t: &mut Terminal| {
        t.feed(b"x");
        *t.style(cell(t, t.cursor().x - 1, t.cursor().y).style())
    };
    t.feed(b"\x1b[1;31m\x1b[#{\x1b[0;3;32m\x1b[#}");
    let s = pen(&mut t);
    assert!(s.attrs.contains(Attrs::BOLD) && !s.attrs.contains(Attrs::ITALIC));
    assert_eq!(s.fg, Color::Indexed(1));
    // Only bold and the foreground: italic stays as it is now.
    t.feed(b"\x1b[1;30#{\x1b[22;3;34m\x1b[#q");
    let s = pen(&mut t);
    assert!(s.attrs.contains(Attrs::BOLD) && s.attrs.contains(Attrs::ITALIC));
    assert_eq!(s.fg, Color::Indexed(1));
    t.feed(b"\x1b[#}\x1b[#}");
    for _ in 0..12 {
        t.feed(b"\x1b[#p");
    }
    // Common attributes of a rectangle.
    let mut t = term(10, 2);
    t.feed(b"\x1b[1;4;32mab\x1b[0;1;33mc\x1b[1;1;1;2#|");
    assert_eq!(reply(&mut t), "\x1b[0;1;4;32m");
    t.feed(b"\x1b[1;1;1;3#|");
    assert_eq!(reply(&mut t), "\x1b[0;1m");
}

use termy_engine::Terminal;
