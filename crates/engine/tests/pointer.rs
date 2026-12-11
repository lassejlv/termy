//! OSC 22 pointer shapes.

mod common;

use common::*;
use termy_engine::{Event, PointerShape, Terminal};

fn osc22(t: &mut Terminal, body: &str) {
    t.feed(format!("\x1b]22;{body}\x1b\\").as_bytes());
}

#[test]
fn set_push_pop_and_reset() {
    let mut t = term(20, 3);
    assert_eq!(t.pointer_shape(), None);
    osc22(&mut t, "pointer");
    assert_eq!(t.pointer_shape(), Some(PointerShape::Pointer));
    osc22(&mut t, "=text");
    assert_eq!(
        t.pointer_shape(),
        Some(PointerShape::Text),
        "a set replaces the top"
    );
    osc22(&mut t, ">wait,crosshair,no-such-shape");
    assert_eq!(t.pointer_shape(), Some(PointerShape::Crosshair));
    osc22(&mut t, "<");
    assert_eq!(t.pointer_shape(), Some(PointerShape::Wait));
    osc22(&mut t, "<ignored,names");
    osc22(&mut t, "<");
    osc22(&mut t, "<");
    assert_eq!(t.pointer_shape(), None, "pops past the bottom do nothing");
    osc22(&mut t, "bogus");
    assert_eq!(t.pointer_shape(), None, "unknown names are ignored");
    osc22(&mut t, "hand2");
    assert_eq!(
        t.pointer_shape(),
        Some(PointerShape::Pointer),
        "X11 names are aliases"
    );
    osc22(&mut t, "");
    assert_eq!(t.pointer_shape(), None, "an empty set resets");
    let events: Vec<_> = t.drain_events().collect();
    assert_eq!(
        events,
        [
            Event::PointerShape(Some(PointerShape::Pointer)),
            Event::PointerShape(Some(PointerShape::Text)),
            Event::PointerShape(Some(PointerShape::Crosshair)),
            Event::PointerShape(Some(PointerShape::Wait)),
            Event::PointerShape(Some(PointerShape::Text)),
            Event::PointerShape(None),
            Event::PointerShape(Some(PointerShape::Pointer)),
            Event::PointerShape(None),
        ]
    );
}

#[test]
fn the_stack_is_bounded_and_per_screen() {
    let mut t = term(20, 3);
    for _ in 0..40 {
        osc22(&mut t, ">wait,help");
    }
    for _ in 0..15 {
        osc22(&mut t, "<");
    }
    assert_eq!(t.pointer_shape(), Some(PointerShape::Wait));
    osc22(&mut t, "<");
    assert_eq!(
        t.pointer_shape(),
        None,
        "16 deep: older entries were evicted"
    );

    osc22(&mut t, "move");
    t.drain_events().count();
    t.feed(b"\x1b[?1049h");
    assert_eq!(t.pointer_shape(), None);
    osc22(&mut t, "grab");
    t.feed(b"\x1b[?1049l");
    assert_eq!(t.pointer_shape(), Some(PointerShape::Move));
    t.feed(b"\x1b[?1049h");
    assert_eq!(t.pointer_shape(), Some(PointerShape::Grab));
    t.feed(b"\x1bc");
    assert_eq!(t.pointer_shape(), None);
    t.feed(b"\x1b[?1049h");
    assert_eq!(t.pointer_shape(), None, "RIS empties both stacks");
    assert_eq!(
        t.drain_events().collect::<Vec<_>>(),
        [
            Event::PointerShape(None),
            Event::PointerShape(Some(PointerShape::Grab)),
            Event::PointerShape(Some(PointerShape::Move)),
            Event::PointerShape(Some(PointerShape::Grab)),
            Event::PointerShape(None),
        ]
    );
}

#[test]
fn queries() {
    let mut t = term(20, 3);
    t.feed(b"\x1b]22;?__current__\x07");
    assert_eq!(reply(&mut t), "\x1b]22;0\x07");
    osc22(&mut t, "zoom-in");
    osc22(
        &mut t,
        "?__current__,pointer,crosshair,no-such-name,wait,__default__,__grabbed__",
    );
    assert_eq!(
        reply(&mut t),
        "\x1b]22;zoom-in,1,1,0,1,default,default\x1b\\"
    );
    for shape in [
        "alias",
        "vertical-text",
        "nwse-resize",
        "zoom-out",
        "not-allowed",
    ] {
        assert_eq!(
            PointerShape::from_name(shape).map(PointerShape::name),
            Some(shape)
        );
    }
}
