//! Programs setting, querying and resetting colors: xterm's OSC 4/5/10-19/104/105/110-119,
//! kitty's OSC 21, and the color stack.

mod common;

use common::*;
use termy_engine::{Palette, Rgb, Terminal};

fn ask(t: &mut Terminal, s: &str) -> String {
    t.feed(s.as_bytes());
    reply(t)
}

const RED: Rgb = Rgb::new(255, 0, 0);
const GREEN: Rgb = Rgb::new(0, 255, 0);

#[test]
fn special_and_dynamic_colors() {
    let mut t = term(10, 3);
    t.feed(b"\x1b]4;258;#ff0000\x07\x1b]5;3;#00ff00\x07");
    assert_eq!(
        t.palette().special[2],
        Some(RED),
        "OSC 4 256-260 are the special colors"
    );
    assert_eq!(t.palette().special[3], Some(GREEN));
    assert_eq!(
        ask(&mut t, "\x1b]5;2;?\x07"),
        "\x1b]5;2;rgb:ffff/0000/0000\x07"
    );
    assert_eq!(
        ask(&mut t, "\x1b]4;259;?\x07"),
        "\x1b]4;259;rgb:0000/ffff/0000\x07"
    );
    t.feed(b"\x1b]105;2\x07");
    assert_eq!(t.palette().special, [None, None, None, Some(GREEN), None]);
    t.feed(b"\x1b]104;259\x07");
    assert_eq!(t.palette().special, [None; 5]);

    // OSC 13-19: each further spec is the next color.
    t.feed(b"\x1b]17;#ff0000;rgb:00/ff/00;#0000ff\x1b\\");
    let p = t.palette();
    assert_eq!(p.selection_background, Some(RED));
    assert_eq!(p.tek_cursor, Some(GREEN));
    assert_eq!(p.selection_foreground, Some(Rgb::new(0, 0, 255)));
    assert_eq!(
        ask(&mut t, "\x1b]10;?;?;?;?\x1b\\"),
        concat!(
            "\x1b]10;rgb:e5e5/e5e5/e5e5\x1b\\",
            "\x1b]11;rgb:0000/0000/0000\x1b\\",
            "\x1b]12;rgb:e5e5/e5e5/e5e5\x1b\\",
            "\x1b]13;rgb:e5e5/e5e5/e5e5\x1b\\"
        ),
        "dynamic colors answer what they look like"
    );
    t.feed(b"\x1b]14;#ff0000\x07\x1b]15;#ff0000\x07\x1b]16;#ff0000\x07");
    assert_eq!(
        ask(&mut t, "\x1b]14;?\x07"),
        "\x1b]14;rgb:ffff/0000/0000\x07"
    );
    for reset in 110..=119 {
        t.feed(format!("\x1b]{reset}\x07").as_bytes());
    }
    assert_eq!(*t.palette(), Palette::default());
}

#[test]
fn kitty_color_protocol() {
    let mut t = term(10, 3);
    assert_eq!(
        ask(&mut t, "\x1b]21;foreground=?;cursor=?;nonsense=?;7=?\x1b\\"),
        "\x1b]21;foreground=rgb:e5/e5/e5;cursor=;unknown=bm9uc2Vuc2U;7=rgb:e5/e5/e5\x1b\\"
    );
    t.feed(b"\x1b]21;foreground=#ff0000;cursor=rgb:0/f/0;selection_background=rgbi:0/0/1;255=#00ff00\x07");
    let p = t.palette().clone();
    assert_eq!((p.foreground, p.cursor), (RED, Some(GREEN)));
    assert_eq!(p.selection_background, Some(Rgb::new(0, 0, 255)));
    assert_eq!(p.colors[255], GREEN);
    // Empty values are dynamic, bare keys reset, both combine with a query.
    assert_eq!(
        ask(
            &mut t,
            "\x1b]21;cursor=;foreground;255;selection_background;cursor=?;foreground=?\x07"
        ),
        "\x1b]21;cursor=;foreground=rgb:e5/e5/e5\x07"
    );
    assert_eq!(t.palette().colors[255], Palette::default().colors[255]);
    // The ANSI colors and foreground/background can't be dynamic.
    t.feed(b"\x1b]21;3=;background=\x07");
    assert_eq!(*t.palette(), Palette::default());
    assert_eq!(
        ask(
            &mut t,
            "\x1b]21;transparent_background_color3=?;cursor_text=?;visual_bell=#ff0000\x07"
        ),
        "\x1b]21;transparent_background_color3=;cursor_text=\x07"
    );
    assert_eq!(t.palette().visual_bell, Some(RED));
    assert_eq!(
        ask(&mut t, "\x1b]21;background=#123456\x07"),
        "",
        "sets alone get no reply"
    );
}

#[test]
fn the_color_stack() {
    let mut t = term(10, 3);
    t.feed(b"\x1b]10;#ff0000\x07\x1b[#P\x1b]10;#00ff00\x07\x1b[#P");
    t.feed(b"\x1b]4;1;#0000ff\x07");
    assert_eq!(ask(&mut t, "\x1b[#R"), "\x1b[2;2#Q");
    t.feed(b"\x1b[#Q");
    assert_eq!(
        (t.palette().foreground, t.palette().colors[1]),
        (GREEN, Palette::default().colors[1])
    );
    t.feed(b"\x1b]30101\x1b\\");
    assert_eq!(t.palette().foreground, RED, "kitty's pop is the same stack");
    t.feed(b"\x1b[#Q");
    assert_eq!(t.palette().foreground, RED, "an empty stack pops nothing");
    // Slots store and restore without moving the stack.
    t.feed(b"\x1b[3#P\x1b]10;#00ff00\x07\x1b]30001\x1b\\\x1b[3#Q");
    assert_eq!(t.palette().foreground, RED);
    assert_eq!(ask(&mut t, "\x1b[#R"), "\x1b[1;2#Q");
    for _ in 0..20 {
        t.feed(b"\x1b[#P");
    }
    assert_eq!(ask(&mut t, "\x1b[#R"), "\x1b[10;10#Q", "ten deep");
    t.feed(b"\x1bc");
    assert_eq!(ask(&mut t, "\x1b[#R"), "\x1b[0;0#Q");
}

#[test]
fn special_color_modes() {
    let mut t = term(20, 3);
    assert_eq!(t.palette().special_modes, 0x1f);
    t.feed(b"\x1b]6;0;0;4;0\x07\x1b]106;5;1\x1b\\");
    assert_eq!(t.palette().special_modes, 0b10_1110);
    t.feed(b"\x1b]106;0;1;6;1;x;1\x07");
    assert_eq!(
        t.palette().special_modes,
        0b10_1111,
        "bad numbers are skipped"
    );
}
