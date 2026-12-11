//! The DEC locator: DECELR, DECSLE, DECEFR, DECRQLP and their DECLRP reports.

mod common;

use common::*;
use termy_engine::{Mods, MouseAction, MouseButton, MouseEvent, Terminal};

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

fn motion(t: &mut Terminal, col: u16, row: u16) -> bool {
    t.locator_event(&ev(MouseAction::Motion, None, col, row))
}

#[test]
fn off_until_enabled() {
    let mut t = term(20, 5);
    assert!(!motion(&mut t, 1, 1));
    t.feed(b"\x1b['|\x1b[?55n\x1b[?56n");
    assert_eq!(reply(&mut t), "\x1b[0&w\x1b[?50n\x1b[?57;1n");
}

#[test]
fn requests_and_button_transitions() {
    let mut t = term(20, 5);
    t.feed(b"\x1b[?1000h\x1b[1'z");
    assert_eq!(
        t.input_modes().mouse,
        termy_engine::MouseMode::None,
        "replaces tracking"
    );
    t.feed(b"\x1b['|");
    assert_eq!(reply(&mut t), "\x1b[0&w", "no position yet");
    assert!(motion(&mut t, 4, 2));
    t.feed(b"\x1b['|");
    assert_eq!(reply(&mut t), "\x1b[1;0;3;5;1&w");
    t.locator_event(&ev(MouseAction::Press, Some(MouseButton::Left), 4, 2));
    assert_eq!(reply(&mut t), "", "transitions are off by default");
    t.feed(b"\x1b[1;3'{");
    t.locator_event(&ev(MouseAction::Press, Some(MouseButton::Right), 6, 2));
    t.locator_event(&ev(MouseAction::Release, Some(MouseButton::Right), 6, 2));
    assert_eq!(
        reply(&mut t),
        "\x1b[6;5;3;7;1&w\x1b[7;4;3;7;1&w",
        "left still held"
    );
    t.locator_event(&ev(MouseAction::Release, Some(MouseButton::Left), 6, 2));
    t.feed(b"\x1b[4'{");
    t.locator_event(&ev(MouseAction::Press, Some(MouseButton::Middle), 6, 2));
    t.locator_event(&ev(MouseAction::Release, Some(MouseButton::Middle), 6, 2));
    assert_eq!(reply(&mut t), "\x1b[3;0;3;7;1&w\x1b[4;2;3;7;1&w");
    t.feed(b"\x1b[0'z");
    assert!(!motion(&mut t, 1, 1));
}

#[test]
fn one_shot_and_pixels() {
    let mut t = term(20, 5);
    t.set_cell_pixel_size(10, 20);
    t.feed(b"\x1b[2;1'z\x1b[1'{");
    t.locator_event(&MouseEvent {
        pixel: Some((45, 50)),
        ..ev(MouseAction::Press, Some(MouseButton::Left), 4, 2)
    });
    assert_eq!(reply(&mut t), "\x1b[2;4;51;46;1&w");
    assert!(!motion(&mut t, 4, 2), "one report, then off");
}

#[test]
fn one_shot_does_not_latch_a_button_after_the_locator_turns_off() {
    let mut t = term(20, 5);
    t.feed(b"\x1b[2'z\x1b[1'{");
    t.locator_event(&ev(MouseAction::Press, Some(MouseButton::Left), 1, 1));
    assert_eq!(reply(&mut t), "\x1b[2;4;2;2;1&w");
    t.locator_event(&ev(MouseAction::Release, Some(MouseButton::Left), 1, 1));
    t.feed(b"\x1b[1'z");
    motion(&mut t, 2, 2);
    t.feed(b"\x1b['|");
    assert_eq!(reply(&mut t), "\x1b[1;0;3;3;1&w");
    t.set_cell_pixel_size(u16::MAX, u16::MAX);
    motion(&mut t, u16::MAX, u16::MAX);
    t.feed(b"\x1b['|");
    assert_eq!(reply(&mut t), "\x1b[0&w");
}

#[test]
fn filter_rectangle() {
    let mut t = term(20, 5);
    t.feed(b"\x1b[1'z");
    motion(&mut t, 4, 2);
    t.feed(b"\x1b[2;4;4;8'w");
    motion(&mut t, 7, 3);
    assert_eq!(reply(&mut t), "", "inside");
    motion(&mut t, 8, 3);
    assert_eq!(reply(&mut t), "\x1b[10;0;4;9;1&w");
    motion(&mut t, 15, 4);
    assert_eq!(reply(&mut t), "", "one-shot");
    t.feed(b"\x1b['w");
    motion(&mut t, 15, 4);
    assert_eq!(reply(&mut t), "", "the position itself is inside");
    motion(&mut t, 16, 4);
    assert_eq!(
        reply(&mut t),
        "\x1b[10;0;5;17;1&w",
        "omitted edges: any motion"
    );
    t.feed(b"\x1b[1;1;2;2'w");
    assert_eq!(reply(&mut t), "\x1b[10;0;5;17;1&w", "already outside");
    t.feed(b"\x1b['w\x1b[0'{");
    motion(&mut t, 0, 0);
    assert_eq!(reply(&mut t), "", "DECSLE 0 drops the rectangle");
}
