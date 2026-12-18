//! XTWINOPS: window operations as events, reports from the embedder's window state, the
//! title stack with icon labels, and title reports under the security policy.

mod common;

use common::*;
use termy_engine::{
    Event, FullScreen, Maximize, SecurityPolicy, Terminal, TerminalOptions, WindowOp, WindowState,
};

fn ops(t: &mut Terminal) -> Vec<WindowOp> {
    t.drain_events()
        .filter_map(|e| match e {
            Event::WindowOp(op) => Some(op),
            _ => None,
        })
        .collect()
}

#[test]
fn window_operations_are_events() {
    let mut t = term(20, 5);
    t.feed(
        b"\x1b[1t\x1b[2t\x1b[3;10;0t\x1b[5t\x1b[6t\x1b[9;1t\x1b[9;0t\x1b[9;2t\x1b[9;3t\x1b[9;7t",
    );
    t.feed(b"\x1b[10;1t\x1b[10;0t\x1b[10;2t\x1b[10;3t");
    assert_eq!(
        ops(&mut t),
        [
            WindowOp::Deiconify,
            WindowOp::Iconify,
            WindowOp::Move { x: 10, y: 0 },
            WindowOp::Raise,
            WindowOp::Lower,
            WindowOp::Maximize(Maximize::Both),
            WindowOp::Maximize(Maximize::Restore),
            WindowOp::Maximize(Maximize::Vertically),
            WindowOp::Maximize(Maximize::Horizontally),
            WindowOp::FullScreen(FullScreen::Enter),
            WindowOp::FullScreen(FullScreen::Exit),
            WindowOp::FullScreen(FullScreen::Toggle),
        ]
    );
    assert_eq!(reply(&mut t), "", "nothing is answered");
}

#[test]
fn reports_come_from_the_window_state() {
    let mut t = term(20, 5);
    t.feed(b"\x1b[11t\x1b[13t\x1b[15t\x1b[19t");
    assert_eq!(
        reply(&mut t),
        "\x1b[1t\x1b[9;5;20t",
        "position and screen unknown"
    );
    t.set_cell_pixel_size(10, 20);
    t.set_window_state(WindowState {
        iconified: true,
        position: Some((-5, 30)),
        screen: Some((1920, 1080)),
    });
    t.feed(b"\x1b[11t\x1b[13t\x1b[13;2t\x1b[15t\x1b[19t");
    assert_eq!(
        reply(&mut t),
        "\x1b[2t\x1b[3;-5;30t\x1b[3;-5;30t\x1b[5;1080;1920t\x1b[9;54;192t"
    );
}

#[test]
fn resizes_follow_mode_40() {
    let mut t = term(20, 5);
    t.set_cell_pixel_size(10, 20);
    t.feed(b"\x1b[4;200;300t\x1b[30t");
    assert_eq!((t.cols(), t.rows()), (20, 5), "not without mode 40");
    t.feed(b"\x1b[?40h\x1b[4;200;300t");
    assert_eq!((t.cols(), t.rows()), (30, 10));
    t.feed(b"\x1b[4;100t");
    assert_eq!((t.cols(), t.rows()), (30, 5), "an omitted width stays");
    t.feed(b"\x1b[4;0t");
    assert_eq!((t.cols(), t.rows()), (30, 5), "0 needs the screen's size");
    t.set_window_state(WindowState {
        screen: Some((400, 300)),
        ..Default::default()
    });
    t.feed(b"\x1b[4;0;0t");
    assert_eq!((t.cols(), t.rows()), (40, 15));
    t.feed(b"\x1b[24t");
    assert_eq!((t.cols(), t.rows()), (40, 24), "DECSLPP");
    let resizes = t
        .drain_events()
        .filter(|e| matches!(e, Event::ResizeRequest { .. }))
        .count();
    assert_eq!(resizes, 4);
}

#[test]
fn title_reports_need_the_policy() {
    let mut t = term(20, 5);
    t.feed(b"\x1b]0;both\x07\x1b]1;icon\x07\x1b]2;title\x07");
    assert_eq!((t.icon_name(), t.title()), ("icon", "title"));
    t.feed(b"\x1b[20t\x1b[21t");
    assert_eq!(
        reply(&mut t),
        "\x1b]L\x1b\\\x1b]l\x1b\\",
        "empty by default"
    );

    let mut t = Terminal::new(TerminalOptions {
        cols: 20,
        rows: 5,
        security: SecurityPolicy {
            allow_title_report: true,
            ..Default::default()
        },
        ..Default::default()
    });
    t.feed("\x1b]1;my icon\x07\x1b]2;rm -rf ~\u{85}\r\x07\x1b[20t\x1b[21t".as_bytes());
    assert_eq!(
        reply(&mut t),
        "\x1b]Lmy icon\x1b\\\x1b]lrm -rf ~\x1b\\",
        "never control characters"
    );
    t.set_security_policy(SecurityPolicy::default());
    t.feed(b"\x1b[21t");
    assert_eq!(reply(&mut t), "\x1b]l\x1b\\");
}

#[test]
fn the_title_stack_keeps_icon_labels() {
    let mut t = term(20, 5);
    t.feed(b"\x1b]1;i1\x07\x1b]2;t1\x07\x1b[22t\x1b]1;i2\x07\x1b]2;t2\x07");
    t.feed(b"\x1b[22;1t\x1b]1;i3\x07\x1b[23;0t");
    assert_eq!(
        (t.icon_name(), t.title()),
        ("i2", "t2"),
        "22;1 pushed only the icon"
    );
    t.feed(b"\x1b[23;2t");
    assert_eq!(
        (t.icon_name(), t.title()),
        ("i2", "t1"),
        "23;2 restores only the title"
    );
    t.feed(b"\x1b[22;2t\x1b]2;t4\x07\x1b[23;1t");
    assert_eq!(
        (t.icon_name(), t.title()),
        ("i2", "t4"),
        "an entry without an icon"
    );
    t.feed(b"\x1bc");
    assert_eq!(t.icon_name(), "i2", "RIS keeps the labels, as the title");
}
