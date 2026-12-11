//! Mouse reporting end to end: the modes a program sets, then the bytes its events encode
//! to, checked against xterm's ctlseqs ("Mouse Tracking") and Ghostty's encoder.

mod common;

use MouseAction::*;
use MouseButton::*;
use common::*;
use termy_engine::{
    Mods, MouseAction, MouseButton, MouseEncoding, MouseEvent, MouseMode, MouseTracker, Terminal,
    encode_mouse, encode_scroll,
};

fn ev(action: MouseAction, button: Option<MouseButton>, col: u16, row: u16) -> MouseEvent {
    MouseEvent {
        action,
        button,
        col,
        row,
        mods: Mods::NONE,
        pixel: None,
    }
}

fn encode(t: &Terminal, e: MouseEvent) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    encode_mouse(&e, &t.input_modes(), &mut out).then_some(out)
}

#[test]
fn modes_select_tracking_and_encoding() {
    let mut t = term(80, 24);
    assert_eq!(t.input_modes().mouse, MouseMode::None);
    for (set, mode) in [
        ("9", MouseMode::X10),
        ("1000", MouseMode::Normal),
        ("1002", MouseMode::ButtonEvent),
        ("1003", MouseMode::AnyEvent),
    ] {
        t.feed(format!("\x1b[?{set}h").as_bytes());
        assert_eq!(t.input_modes().mouse, mode);
        assert_eq!(ask_mode(&mut t, set), 1);
    }
    t.feed(b"\x1b[?1003l");
    assert_eq!(t.input_modes().mouse, MouseMode::None);
    for (set, encoding) in [
        ("1005", MouseEncoding::Utf8),
        ("1006", MouseEncoding::Sgr),
        ("1015", MouseEncoding::Urxvt),
        ("1016", MouseEncoding::SgrPixels),
    ] {
        t.feed(format!("\x1b[?{set}h").as_bytes());
        assert_eq!(t.input_modes().mouse_encoding, encoding);
        assert_eq!(ask_mode(&mut t, set), 1);
    }
    t.feed(b"\x1b[?1016l");
    assert_eq!(t.input_modes().mouse_encoding, MouseEncoding::X10);
    assert_eq!(ask_mode(&mut t, "1005"), 2);
    // Highlight tracking (tests/highlight.rs) is a tracking mode like the others.
    assert_eq!(ask_mode(&mut t, "1001"), 2);

    // Alternate scroll is on until a program turns it off.
    assert!(t.input_modes().alternate_scroll);
    assert_eq!(ask_mode(&mut t, "1007"), 1);
    t.feed(b"\x1b[?1007l");
    assert!(!t.input_modes().alternate_scroll);
    t.feed(b"\x1bc");
    assert!(t.input_modes().alternate_scroll);

    // XTSHIFTESCAPE.
    t.feed(b"\x1b[>1s");
    assert!(t.input_modes().mouse_shift);
    t.feed(b"\x1b[>0s");
    assert!(!t.input_modes().mouse_shift);

    t.set_cell_pixel_size(9, 18);
    assert_eq!(t.input_modes().cell_size, (9, 18));
}

fn ask_mode(t: &mut Terminal, mode: &str) -> u8 {
    t.feed(format!("\x1b[?{mode}$p").as_bytes());
    let r = reply(t);
    let value = r
        .strip_prefix(&format!("\x1b[?{mode};"))
        .and_then(|r| r.strip_suffix("$y"))
        .unwrap_or_else(|| panic!("{r:?}"));
    value.parse().unwrap()
}

#[test]
fn every_encoding_follows_xterm() {
    let mut t = term(300, 300);
    t.feed(b"\x1b[?1002h");
    let s = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    // (encoding mode, event, expected)
    let cases: &[(&str, MouseEvent, Option<&str>)] = &[
        // X10 encoding: CSI M Cb Cx Cy, 32 added to each, release is button 3.
        ("", ev(Press, Some(Left), 0, 0), Some("\x1b[M !!")),
        ("", ev(Press, Some(Right), 9, 4), Some("\x1b[M\"*%")),
        ("", ev(Release, Some(Right), 9, 4), Some("\x1b[M#*%")),
        ("", ev(Motion, Some(Left), 1, 1), Some("\x1b[M@\"\"")),
        ("", ev(Press, Some(Left), 223, 0), None),
        // UTF-8 (1005): values past 95 become two-byte characters.
        ("1005", ev(Press, Some(Left), 0, 0), Some("\x1b[M !!")),
        (
            "1005",
            ev(Press, Some(Left), 200, 99),
            Some("\x1b[M \u{e9}\u{84}"),
        ),
        (
            "1005",
            ev(Press, Some(Back), 2014, 0),
            Some("\x1b[M\u{a0}\u{7ff}!"),
        ),
        ("1005", ev(Press, Some(Left), 2015, 0), None),
        // SGR (1006): the released button is named, M/m finals.
        (
            "1006",
            ev(Press, Some(Middle), 299, 0),
            Some("\x1b[<1;300;1M"),
        ),
        (
            "1006",
            ev(Release, Some(Middle), 299, 0),
            Some("\x1b[<1;300;1m"),
        ),
        (
            "1006",
            ev(Motion, Some(Right), 0, 299),
            Some("\x1b[<34;1;300M"),
        ),
        (
            "1006",
            ev(Press, Some(WheelUp), 0, 0),
            Some("\x1b[<64;1;1M"),
        ),
        (
            "1006",
            ev(Press, Some(WheelDown), 0, 0),
            Some("\x1b[<65;1;1M"),
        ),
        (
            "1006",
            ev(Press, Some(WheelLeft), 0, 0),
            Some("\x1b[<66;1;1M"),
        ),
        (
            "1006",
            ev(Press, Some(WheelRight), 0, 0),
            Some("\x1b[<67;1;1M"),
        ),
        ("1006", ev(Release, Some(WheelUp), 0, 0), None),
        ("1006", ev(Press, Some(Back), 0, 0), Some("\x1b[<128;1;1M")),
        (
            "1006",
            ev(Press, Some(Forward), 0, 0),
            Some("\x1b[<129;1;1M"),
        ),
        (
            "1006",
            ev(Press, Some(Button10), 0, 0),
            Some("\x1b[<130;1;1M"),
        ),
        (
            "1006",
            ev(Release, Some(Button11), 0, 0),
            Some("\x1b[<131;1;1m"),
        ),
        // URXVT (1015): decimal X10 codes, release is button 3.
        ("1015", ev(Press, Some(Left), 4, 2), Some("\x1b[32;5;3M")),
        ("1015", ev(Release, Some(Left), 4, 2), Some("\x1b[35;5;3M")),
        (
            "1015",
            ev(Press, Some(WheelRight), 4, 2),
            Some("\x1b[99;5;3M"),
        ),
    ];
    for (mode, e, want) in cases {
        t.feed(b"\x1b[?1016l");
        if !mode.is_empty() {
            t.feed(format!("\x1b[?{mode}h").as_bytes());
        }
        assert_eq!(
            encode(&t, *e).map(|b| s(&b)),
            want.map(str::to_owned),
            "{mode} {e:?}"
        );
    }
}

#[test]
fn modifiers_in_every_encoding_but_x10_mode() {
    let mut t = term(80, 24);
    let mods = Mods::SHIFT | Mods::ALT | Mods::CTRL;
    let e = MouseEvent {
        mods,
        ..ev(Press, Some(Left), 0, 0)
    };
    t.feed(b"\x1b[?1000h");
    assert_eq!(encode(&t, e).unwrap(), b"\x1b[M<!!");
    for (mode, want) in [
        ("1005", &b"\x1b[M<!!"[..]),
        ("1006", b"\x1b[<28;1;1M"),
        ("1015", b"\x1b[60;1;1M"),
        ("1016", b"\x1b[<28;0;0M"),
    ] {
        t.feed(format!("\x1b[?{mode}h").as_bytes());
        assert_eq!(encode(&t, e).unwrap(), want, "{mode}");
    }
    let super_only = MouseEvent {
        mods: Mods::SUPER,
        ..e
    };
    assert_eq!(encode(&t, super_only).unwrap(), b"\x1b[<0;0;0M");
    // X10 mode (9) reports presses of buttons 1-3 only, without modifiers.
    t.feed(b"\x1b[?1016l\x1b[?9h");
    assert_eq!(encode(&t, e).unwrap(), b"\x1b[M !!");
    for other in [WheelUp, Back, Button10] {
        assert_eq!(encode(&t, ev(Press, Some(other), 0, 0)), None);
    }
    assert_eq!(encode(&t, ev(Release, Some(Left), 0, 0)), None);
}

#[test]
fn sgr_pixels_report_positions_in_the_text_area() {
    let mut t = term(80, 24);
    t.feed(b"\x1b[?1003h\x1b[?1016h");
    let at = |action, button, pixel| MouseEvent {
        pixel: Some(pixel),
        ..ev(action, button, 3, 2)
    };
    assert_eq!(
        encode(&t, at(Press, Some(Left), (31, 40))).unwrap(),
        b"\x1b[<0;31;40M"
    );
    assert_eq!(
        encode(&t, at(Release, Some(Left), (31, 40))).unwrap(),
        b"\x1b[<0;31;40m"
    );
    assert_eq!(
        encode(&t, at(Motion, None, (-4, 7))).unwrap(),
        b"\x1b[<35;-4;7M"
    );
    // Without a pixel position, the cell's corner from the cell size.
    assert_eq!(
        encode(&t, ev(Press, Some(Left), 3, 2)).unwrap(),
        b"\x1b[<0;0;0M"
    );
    t.set_cell_pixel_size(10, 20);
    assert_eq!(
        encode(&t, ev(Press, Some(Left), 3, 2)).unwrap(),
        b"\x1b[<0;30;40M"
    );
}

#[test]
fn out_of_range_cells_do_not_wrap_the_pixel_fallback() {
    let mut t = term(80, 24);
    t.set_cell_pixel_size(u16::MAX, u16::MAX);
    t.feed(b"\x1b[?1003h\x1b[?1016h");
    assert_eq!(
        encode(&t, ev(Motion, None, u16::MAX, u16::MAX)).unwrap(),
        b"\x1b[<35;2147483647;2147483647M"
    );
}

#[test]
fn tracker_dedupes_motion_by_cell_or_pixel() {
    let mut t = term(80, 24);
    t.feed(b"\x1b[?1003h\x1b[?1006h");
    let mut tracker = MouseTracker::default();
    let mut out = Vec::new();
    let modes = t.input_modes();
    let motion = |col, pixel| MouseEvent {
        pixel: Some(pixel),
        ..ev(Motion, None, col, 0)
    };
    assert!(tracker.encode(&motion(1, (10, 5)), &modes, &mut out));
    assert!(
        !tracker.encode(&motion(1, (12, 5)), &modes, &mut out),
        "same cell"
    );
    assert!(tracker.encode(&motion(2, (20, 5)), &modes, &mut out));
    assert!(
        tracker.encode(&ev(Press, Some(Left), 2, 0), &modes, &mut out),
        "presses always report"
    );
    t.feed(b"\x1b[?1016h");
    let modes = t.input_modes();
    assert!(
        tracker.encode(&motion(2, (21, 5)), &modes, &mut out),
        "another pixel"
    );
    assert!(!tracker.encode(&motion(2, (21, 5)), &modes, &mut out));
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "\x1b[<35;2;1M\x1b[<35;3;1M\x1b[<0;3;1M\x1b[<35;21;5M"
    );
}

#[test]
fn the_wheel_scrolls_with_cursor_keys_on_the_alternate_screen() {
    let mut t = term(80, 24);
    let scroll = |t: &Terminal, lines| {
        let mut out = Vec::new();
        encode_scroll(lines, &t.input_modes(), &mut out).then(|| String::from_utf8(out).unwrap())
    };
    assert_eq!(scroll(&t, 3), None, "the primary screen scrolls history");
    t.feed(b"\x1b[?1049h");
    assert_eq!(scroll(&t, 3).as_deref(), Some("\x1b[A\x1b[A\x1b[A"));
    assert_eq!(scroll(&t, -2).as_deref(), Some("\x1b[B\x1b[B"));
    t.feed(b"\x1b[?1h");
    assert_eq!(scroll(&t, 1).as_deref(), Some("\x1bOA"));
    t.feed(b"\x1b[?1000h");
    assert_eq!(
        scroll(&t, 1),
        None,
        "the application reads the wheel itself"
    );
    t.feed(b"\x1b[?1000l\x1b[?1007l");
    assert_eq!(scroll(&t, 1), None, "alternate scroll is off");
}
