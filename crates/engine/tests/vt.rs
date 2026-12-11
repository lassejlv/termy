//! The VT510 and xterm long tail: title modes, reverse wraparound, DECBKM, DECNCSM, bell
//! volumes, pointer mode, DECAC, DECSNLS, DECRQSS completeness and the remaining reports.

mod common;

use common::*;
use termy_engine::input::{Key, KeyEvent, Mods};
use termy_engine::{PointerMode, SecurityPolicy};

#[test]
fn titles_in_hex() {
    let mut t = term(20, 3);
    t.set_security_policy(SecurityPolicy {
        allow_title_report: true,
        ..Default::default()
    });
    t.feed(b"\x1b[>0;1t\x1b]2;4869\x1b\\");
    assert_eq!(t.title(), "Hi");
    t.feed(b"\x1b[21t");
    assert_eq!(reply(&mut t), "\x1b]l4869\x1b\\");
    t.feed(b"\x1b[>0T\x1b]2;4869\x1b\\\x1b[21t");
    assert_eq!(t.title(), "4869");
    assert_eq!(
        reply(&mut t),
        "\x1b]l34383639\x1b\\",
        "queries still in hex"
    );
    t.feed(b"\x1b[>T\x1b[21t");
    assert_eq!(
        reply(&mut t),
        "\x1b]l4869\x1b\\",
        "no parameters: the defaults"
    );
    t.feed(b"\x1b[>0t\x1b]0;48zz\x1b\\");
    assert_eq!(
        (t.title(), t.icon_name()),
        ("H", "H"),
        "stops at the first bad pair"
    );
}

#[test]
fn reverse_wraparound() {
    let mut t = term(5, 3);
    t.feed(b"\x1b[?45hABCDEFG\x08\x08\x08");
    assert_eq!(pos(&t), (4, 0), "back onto the line that wrapped");
    t.feed(b"\x1b[2;3H\x1b[3D");
    assert_eq!(pos(&t), (4, 0), "CUB wraps too");
    t.feed(b"\x1b[H\x08");
    assert_eq!(pos(&t), (0, 0), "not past the top");
    t.feed(b"\x1b[2J\x1b[HAB\r\nCD\x08\x08\x08");
    assert_eq!(pos(&t), (0, 1), "a hard line break stops it");
    t.feed(b"\x1b[HABCDE\x08");
    assert_eq!(pos(&t), (4, 0), "a pending wrap takes one step");
    t.feed(b"\x1b[?7l\x1b[2;1H\x08");
    assert_eq!(pos(&t), (0, 1), "needs autowrap");
    t.feed(b"\x1b[?7h\x1b[!p\x1b[2;1H\x08\x1b[?45$p");
    assert_eq!(pos(&t), (0, 1), "DECSTR resets it");
    assert_eq!(reply(&mut t), "\x1b[?45;2$y");
}

#[test]
fn extended_reverse_wraparound() {
    let mut t = term(5, 3);
    t.feed(b"\x1b[?1045hAB\r\nCD\x1b[2;1H\x08");
    assert_eq!(pos(&t), (4, 0), "across a hard line break");
    t.feed(b"\x1b[H\x08");
    assert_eq!(pos(&t), (4, 2), "from the top to the bottom");
    t.feed(b"\x1b[H\x1b[11D");
    assert_eq!(pos(&t), (4, 0), "around the whole screen");
}

#[test]
fn backarrow_key_mode() {
    let mut t = term(10, 2);
    let backspace = |t: &termy_engine::Terminal, mods| {
        let mut out = Vec::new();
        t.encode_key(&KeyEvent::new(Key::Backspace, mods), &mut out);
        out
    };
    assert_eq!(backspace(&t, Mods::NONE), b"\x7f");
    t.feed(b"\x1b[?67h\x1b[?67$p");
    assert_eq!(reply(&mut t), "\x1b[?67;1$y");
    assert_eq!(backspace(&t, Mods::NONE), b"\x08");
    assert_eq!(backspace(&t, Mods::CTRL), b"\x7f");
}

#[test]
fn column_mode_can_keep_the_screen() {
    let mut t = term(80, 3);
    t.feed(b"hi\x1b[?40h\x1b[?95h\x1b[?3h");
    assert_eq!(
        (t.cols(), cell(&t, 0, 0).char()),
        (132, Some('h')),
        "DECNCSM"
    );
    t.feed(b"\x1b[?95l\x1b[?3l");
    assert_eq!((t.cols(), cell(&t, 0, 0).char()), (80, None));
}

#[test]
fn decrqss_covers_every_setting() {
    let mut t = term(20, 5);
    let ask = |t: &mut termy_engine::Terminal, what: &str| {
        t.feed(format!("\x1bP$q{what}\x1b\\").as_bytes());
        reply(t)
    };
    assert_eq!(ask(&mut t, "\"p"), "\x1bP1$r62;1\"p\x1b\\", "DECSCL");
    t.feed(b"\x1b[64;1\"p");
    assert_eq!(ask(&mut t, "\"p"), "\x1bP1$r64;1\"p\x1b\\");
    assert_eq!(ask(&mut t, "t"), "\x1bP1$r5t\x1b\\", "DECSLPP");
    assert_eq!(ask(&mut t, "$|"), "\x1bP1$r20$|\x1b\\", "DECSCPP");
    assert_eq!(ask(&mut t, "*|"), "\x1bP1$r5*|\x1b\\", "DECSNLS");
    assert_eq!(ask(&mut t, "*x"), "\x1bP1$r1*x\x1b\\", "DECSACE");
    t.feed(b"\x1b[2*x");
    assert_eq!(ask(&mut t, "*x"), "\x1bP1$r2*x\x1b\\");
    t.feed(b"\x1b[3 t\x1b[0 u");
    assert_eq!(ask(&mut t, " t"), "\x1bP1$r3 t\x1b\\", "DECSWBV");
    assert_eq!(ask(&mut t, " u"), "\x1bP1$r8 u\x1b\\", "DECSMBV 0 is high");
    assert_eq!(ask(&mut t, "$}"), "\x1bP1$r0$}\x1b\\", "DECSASD");
    assert_eq!(ask(&mut t, "$~"), "\x1bP1$r0$~\x1b\\", "DECSSDT");
}

#[test]
fn decrqss_reports_assigned_colors_keys_and_title_modes() {
    let mut t = term(20, 5);
    t.feed(b"\x1b[1;2;4,|\x1b[1;16;0,|\x1bP$q1,|\x1b\\");
    assert_eq!(reply(&mut t), "\x1bP1$r2,4,|\x1b\\");
    t.feed(b"\x1bP$q>4f\x1b\\\x1b[>4;1f\x1bP$q>4f\x1b\\");
    assert_eq!(reply(&mut t), "\x1bP1$r>4f\x1b\\\x1bP1$r>4;1f\x1b\\");
    t.feed(b"\x1b[>4;2m\x1bP$q>4m\x1b\\\x1bP$q>5m\x1b\\");
    assert_eq!(reply(&mut t), "\x1bP1$r>4;2m\x1b\\\x1bP0$r\x1b\\");
    t.feed(b"\x1b[>0t\x1bP$q>t\x1b\\\x1bP$q>1t\x1b\\");
    assert_eq!(reply(&mut t), "\x1bP1$r>1;0;1;1t\x1b\\\x1bP1$r>0t\x1b\\");
}

#[test]
fn bell_volume_and_pointer_mode() {
    let mut t = term(10, 2);
    assert_eq!(
        (t.bell_volume(), t.pointer_mode()),
        (8, PointerMode::UnlessTracking)
    );
    t.feed(b"\x1b[0 t\x1b[>2p");
    assert_eq!(
        (t.bell_volume(), t.pointer_mode()),
        (0, PointerMode::Always)
    );
    t.feed(b"\x1b[9 t\x1b[>p");
    assert_eq!(
        (t.bell_volume(), t.pointer_mode()),
        (8, PointerMode::UnlessTracking)
    );
}

#[test]
fn assign_color_and_lines_per_screen() {
    let mut t = term(10, 4);
    let p = t.palette().clone();
    t.feed(b"\x1b[1;2;4,|");
    assert_eq!(
        (t.palette().foreground, t.palette().background),
        (p.colors[2], p.colors[4])
    );
    t.feed(b"\x1b[2;1;1,|\x1b[1;300;1,|");
    assert_eq!(
        t.palette().foreground,
        p.colors[2],
        "frame colors and bad indexes do nothing"
    );
    t.feed(b"\x1b[6*|");
    assert_eq!(t.rows(), 4, "DECSNLS waits for mode 40");
    t.feed(b"\x1b[?40h\x1b[6*|");
    assert_eq!(t.rows(), 6);
}

#[test]
fn reports() {
    let mut t = term(20, 5);
    t.feed(b"\x1b[\"v");
    assert_eq!(reply(&mut t), "\x1b[5;20;1;1;1\"w", "DECRQDE");
    t.feed(b"\x1b[&u");
    assert_eq!(reply(&mut t), "\x1bP1!uA\x1b\\", "DECRQUPSS");
    t.feed(b"\x1b[?62n");
    assert_eq!(reply(&mut t), "\x1b[0*{", "DECMSR");
    t.feed(b"\x1b[?63;7n");
    assert_eq!(reply(&mut t), "\x1bP7!~0000\x1b\\", "DECCKSR");
    t.feed(b"\x1b[>4g\x1b[>4;1f\x1b[>4g\x1b[>f\x1b[>4g\x1b[>1g\x1b[>5g");
    assert_eq!(
        reply(&mut t),
        "\x1b[>4;0f\x1b[>4;1f\x1b[>4;0f\x1b[>1;0f",
        "XTQFMTKEYS"
    );
    t.feed(b"\x1bP+Q544e;zz\x1b\\");
    assert_eq!(
        reply(&mut t),
        "\x1bP0+R544e\x1b\\\x1bP0+R\x1b\\",
        "XTGETXRES"
    );
}

#[test]
fn allowed_features() {
    let mut t = term(20, 5);
    t.feed(b"\x1b]60\x1b\\");
    assert_eq!(
        reply(&mut t),
        "\x1b]60;allowColorOps,allowFontOps,allowMouseOps,allowTcapOps,allowTitleOps,\
         allowWindowOps\x1b\\"
    );
    t.feed(b"\x1b]61;allowWindowOps\x07\x1b]62;allowFontOps\x07\x1b]61;nope\x07");
    assert_eq!(
        reply(&mut t),
        "\x1b]61;GetIconTitle,GetWinTitle,SetXprop\x07\x1b]62;SetFont,GetFont\x07\x1b]61;\x07"
    );
    t.set_security_policy(SecurityPolicy {
        allow_title_report: true,
        allow_font_change: false,
        ..Default::default()
    });
    t.feed(b"\x1b]61;allowWindowOps\x07\x1b]61;allowFontOps\x07");
    assert_eq!(
        reply(&mut t),
        "\x1b]61;SetXprop\x07\x1b]61;SetFont,GetFont\x07"
    );
}

#[test]
fn margin_options_are_not_kept() {
    let mut t = term(20, 3);
    t.feed(b"\x1b[?69h\x1b[5;10s\x1b[>1;2e\x1b[1;3H\r\x1b[?e");
    assert_eq!(pos(&t), (0, 0));
    assert_eq!(reply(&mut t), "\x1b[>0e");
}

#[test]
fn title_stack_position() {
    let mut t = term(20, 3);
    t.feed(b"\x1b[#S\x1b[22t\x1b[22t\x1b[#S");
    assert_eq!(reply(&mut t), "\x1b[0;16#S\x1b[2;16#S");
}

#[test]
fn cursor_moves_stay_inside_double_width_rows() {
    let mut t = term(10, 3);
    t.feed(b"\x1b#6\x1b[2;1H\x1b[?1045h\x08");
    assert_eq!(pos(&t), (4, 0), "reverse wrap onto a double row");
    t.feed(b"\x1b[1;5H\x1b9");
    assert_eq!(pos(&t), (4, 0), "DECFI at the end of a double row");
    t.feed(b"\x1bP1$t1;9;1;@;@;@;0;0;@;BBBB\x1b\\");
    assert_eq!(pos(&t), (4, 0), "DECRSPS onto a double row");
}
