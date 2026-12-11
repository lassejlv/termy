//! Mouse highlight tracking, DEC mode 1001.

mod common;

use common::*;
use termy_engine::{
    Mods, MouseAction, MouseButton, MouseEvent, MouseTracker, Terminal, encode_mouse,
};

fn ev(action: MouseAction, col: u16, row: u16) -> MouseEvent {
    MouseEvent {
        action,
        button: (action != MouseAction::Motion).then_some(MouseButton::Left),
        col,
        row,
        mods: Mods::NONE,
        pixel: None,
    }
}

fn press(t: &Terminal, col: u16, row: u16) -> Vec<u8> {
    let mut out = Vec::new();
    assert!(encode_mouse(
        &ev(MouseAction::Press, col, row),
        &t.input_modes(),
        &mut out
    ));
    out
}

#[test]
fn changing_tracking_mode_ends_the_highlight() {
    let mut t = term(40, 10);
    t.feed(b"\x1b[?1001h\x1b[1;5;3;2;6T");
    assert!(t.mouse_highlight_range().is_some());
    t.feed(b"\x1b[?1003h");
    assert!(t.mouse_highlight_range().is_none());
    assert!(!t.mouse_highlight(&ev(MouseAction::Release, 5, 3)));
}

#[test]
fn a_highlight_from_the_programs_start_to_the_release() {
    let mut t = term(40, 10);
    t.feed(b"\x1b[?1001h\x1b[?1001$p");
    assert_eq!(reply(&mut t), "\x1b[?1001;1$y");
    assert_eq!(
        press(&t, 4, 2),
        b"\x1b[M %#",
        "presses are reported as in 1000"
    );
    // The program starts the highlight at (5, 3) and allows rows 2 to 5.
    t.feed(b"\x1b[1;5;3;2;6T");
    assert_eq!(t.mouse_highlight_range(), Some(((4, 2), (4, 2))));
    assert!(t.mouse_highlight(&ev(MouseAction::Motion, 10, 8)));
    assert_eq!(
        t.mouse_highlight_range(),
        Some(((4, 2), (10, 4))),
        "the end stays above lastrow"
    );
    assert!(t.mouse_highlight(&ev(MouseAction::Motion, 1, 0)));
    assert_eq!(
        t.mouse_highlight_range(),
        Some(((1, 1), (4, 2))),
        "and on or below firstrow"
    );
    assert!(t.mouse_highlight(&ev(MouseAction::Release, 12, 9)));
    assert_eq!(reply(&mut t), "\x1b[T%#-%-*", "start, end, mouse");
    assert_eq!(t.mouse_highlight_range(), None);
    assert!(!t.mouse_highlight(&ev(MouseAction::Release, 1, 1)), "over");
}

#[test]
fn a_release_where_it_started_and_aborts() {
    let mut t = term(40, 10);
    t.feed(b"\x1b[?1001h\x1b[1;5;3;1;11T");
    assert!(t.mouse_highlight(&ev(MouseAction::Release, 4, 2)));
    assert_eq!(reply(&mut t), "\x1b[t%#");

    t.feed(b"\x1b[0;5;3;1;11T");
    assert!(
        !t.mouse_highlight(&ev(MouseAction::Release, 4, 2)),
        "func 0: reported as in 1000"
    );
    let mut tracker = MouseTracker::default();
    let mut out = Vec::new();
    assert!(tracker.encode(&ev(MouseAction::Release, 4, 2), &t.input_modes(), &mut out));
    assert_eq!(out, b"\x1b[M#%#");

    t.feed(b"\x1b[1;5;3;1;11T\x1b[?1001l");
    assert_eq!(t.mouse_highlight_range(), None, "leaving the mode ends it");
    t.feed(b"\x1b[1;5;3;1;11T");
    assert_eq!(t.mouse_highlight_range(), None, "XTHIMOUSE needs the mode");
    t.feed(b"\x1b[?1000h\x1b[1;5;3;1;11T");
    assert_eq!(t.mouse_highlight_range(), None);
    t.feed(b"x\x1b[2T");
    assert_eq!(
        grid(&t)[2].trim_end_matches('.'),
        "x",
        "CSI T with one parameter still scrolls"
    );
}

#[test]
fn utf8_coordinates() {
    let mut t = term(300, 10);
    t.feed(b"\x1b[?1001h\x1b[?1005h\x1b[1;250;1;1;11T");
    assert!(t.mouse_highlight(&ev(MouseAction::Release, 249, 0)));
    assert_eq!(reply(&mut t), "\x1b[t\u{11a}!");
}
