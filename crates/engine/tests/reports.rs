mod common;

use common::*;
use termy_engine::{CursorShape, Event, Rgb};

fn ask(t: &mut termy_engine::Terminal, query: &str) -> String {
    t.feed(query.as_bytes());
    reply(t)
}

#[test]
fn device_attributes() {
    let mut t = term(10, 3);
    assert_eq!(ask(&mut t, "\x1b[c"), "\x1b[?62;4;22c");
    assert_eq!(ask(&mut t, "\x1b[0c"), "\x1b[?62;4;22c");
    assert_eq!(ask(&mut t, "\x1b[>c"), "\x1b[>1;10;0c");
    assert_eq!(ask(&mut t, "\x1b[=c"), "\x1bP!|00000000\x1b\\");
    assert_eq!(ask(&mut t, "\x1bZ"), "\x1b[?62;4;22c");
    assert!(ask(&mut t, "\x1b[>q").starts_with("\x1bP>|termy("));
    assert_eq!(t.take_output(), None);
}

#[test]
fn status_and_position_reports() {
    let mut t = term(10, 5);
    assert_eq!(ask(&mut t, "\x1b[5n"), "\x1b[0n");
    assert_eq!(ask(&mut t, "\x1b[3;7H\x1b[6n"), "\x1b[3;7R");
    assert_eq!(ask(&mut t, "\x1b[?6n"), "\x1b[?3;7;1R");
    assert_eq!(ask(&mut t, "\x1b[18t"), "\x1b[8;5;10t");
    assert_eq!(ask(&mut t, "\x1b[x"), "\x1b[2;1;1;128;128;1;0x");
}

#[test]
fn mode_reports() {
    let mut t = term(10, 3);
    assert_eq!(ask(&mut t, "\x1b[?7$p"), "\x1b[?7;1$y");
    assert_eq!(ask(&mut t, "\x1b[?7l\x1b[?7$p"), "\x1b[?7;2$y");
    assert_eq!(ask(&mut t, "\x1b[?2004h\x1b[?2004$p"), "\x1b[?2004;1$y");
    assert_eq!(ask(&mut t, "\x1b[?2026$p"), "\x1b[?2026;2$y");
    assert_eq!(ask(&mut t, "\x1b[?2027$p"), "\x1b[?2027;3$y");
    assert_eq!(
        ask(&mut t, "\x1b[?1000h\x1b[?1000$p\x1b[?1003$p"),
        "\x1b[?1000;1$y\x1b[?1003;2$y"
    );
    assert_eq!(ask(&mut t, "\x1b[?9999$p"), "\x1b[?9999;0$y");
    assert_eq!(
        ask(&mut t, "\x1b[4h\x1b[4$p\x1b[20$p"),
        "\x1b[4;1$y\x1b[20;2$y"
    );
}

#[test]
fn synchronized_output_mode() {
    let mut t = term(10, 3);
    t.feed(b"\x1b[?2026h");
    assert!(t.synchronized_output());
    t.feed(b"\x1b[?2026l");
    assert!(!t.synchronized_output());
}

#[test]
fn decrqss() {
    let mut t = term(10, 5);
    assert_eq!(
        ask(&mut t, "\x1b[1;4:3;38:2::1:2:3;41m\x1bP$qm\x1b\\"),
        "\x1bP1$r0;1;4:3;38:2::1:2:3;41m\x1b\\"
    );
    assert_eq!(ask(&mut t, "\x1b[2;4r\x1bP$qr\x1b\\"), "\x1bP1$r2;4r\x1b\\");
    assert_eq!(ask(&mut t, "\x1b[5 q\x1bP$q q\x1b\\"), "\x1bP1$r5 q\x1b\\");
    assert_eq!(ask(&mut t, "\x1bP$qz\x1b\\"), "\x1bP0$r\x1b\\");
}

#[test]
fn decrqm_reports_every_supported_mode() {
    let mut t = term(10, 5);
    // Latched DEC modes follow DECSET / DECRST.
    for mode in [
        1, 5, 6, 7, 12, 25, 9, 1000, 1002, 1003, 1006, 1015, 1004, 47, 1047, 1049, 66, 69, 2004,
        2026,
    ] {
        assert_eq!(
            ask(&mut t, &format!("\x1b[?{mode}h\x1b[?{mode}$p")),
            format!("\x1b[?{mode};1$y")
        );
        assert_eq!(
            ask(&mut t, &format!("\x1b[?{mode}l\x1b[?{mode}$p")),
            format!("\x1b[?{mode};2$y")
        );
    }
    assert_eq!(ask(&mut t, "\x1b[?2$p"), "\x1b[?2;1$y");
    assert_eq!(ask(&mut t, "\x1b[?1048$p"), "\x1b[?1048;2$y");
    assert_eq!(ask(&mut t, "\x1b[2$p\x1b[12$p"), "\x1b[2;4$y\x1b[12;3$y");
}

#[test]
fn xtgettcap() {
    let mut t = term(10, 5);
    // TN, then Co and an unknown name in one request, then the boolean Tc.
    assert_eq!(
        ask(&mut t, "\x1bP+q544e\x1b\\"),
        "\x1bP1+r544e=787465726D2D323536636F6C6F72\x1b\\"
    );
    assert_eq!(
        ask(&mut t, "\x1bP+q436f;7a7a\x1b\\"),
        "\x1bP1+r436f=323536\x1b\\\x1bP0+r7a7a\x1b\\"
    );
    assert_eq!(ask(&mut t, "\x1bP+q5463\x1b\\"), "\x1bP1+r5463\x1b\\");
    // Values are the capability's bytes: Se is ESC [ 2 SP q.
    assert_eq!(
        ask(&mut t, "\x1bP+q5365\x1b\\"),
        "\x1bP1+r5365=1B5B322071\x1b\\"
    );
    // A name that is not hex is answered without being echoed into the input.
    assert_eq!(ask(&mut t, "\x1bP+qzz\x1b\\"), "\x1bP0+r\x1b\\");
    assert_eq!(
        ask(&mut t, "\x1bP+q544e;\rexit\r;\x03;5\x1b\\"),
        "\x1bP1+r544e=787465726D2D323536636F6C6F72\x1b\\\x1bP0+r\x1b\\\x1bP0+r\x1b\\\x1bP0+r\x1b\\"
    );
}

#[test]
fn window_size_reports() {
    let mut t = term(80, 24);
    assert_eq!(ask(&mut t, "\x1b[18t"), "\x1b[8;24;80t");
    assert_eq!(ask(&mut t, "\x1b[19t"), "\x1b[9;24;80t");
    // Pixel sizes only once the host has given the cell size.
    assert_eq!(ask(&mut t, "\x1b[14t\x1b[16t"), "");
    t.set_cell_pixel_size(9, 18);
    assert_eq!(ask(&mut t, "\x1b[14t"), "\x1b[4;432;720t");
    assert_eq!(ask(&mut t, "\x1b[16t"), "\x1b[6;18;9t");
}

#[test]
fn cursor_style() {
    let mut t = term(10, 3);
    t.feed(b"\x1b[3 q");
    assert_eq!(
        (t.cursor().shape, t.cursor().blinking),
        (CursorShape::Underline, true)
    );
    t.feed(b"\x1b[6 q");
    assert_eq!(
        (t.cursor().shape, t.cursor().blinking),
        (CursorShape::Bar, false)
    );
    t.feed(b"\x1b[0 q");
    assert_eq!(
        (t.cursor().shape, t.cursor().blinking),
        (CursorShape::Block, false)
    );
    t.feed(b"\x1b[?25l");
    assert!(!t.cursor().visible);
}

#[test]
fn kitty_keyboard_flags() {
    let mut t = term(10, 3);
    assert_eq!(ask(&mut t, "\x1b[?u"), "\x1b[?0u");
    assert_eq!(ask(&mut t, "\x1b[>1u\x1b[>3u\x1b[?u"), "\x1b[?3u");
    assert_eq!(ask(&mut t, "\x1b[=8;2u\x1b[?u"), "\x1b[?11u");
    assert_eq!(ask(&mut t, "\x1b[<u\x1b[?u"), "\x1b[?1u");
    assert_eq!(t.input_modes().kitty_flags, 1);
}

#[test]
fn titles_and_title_stack() {
    let mut t = term(10, 3);
    t.feed(b"\x1b]0;one\x07\x1b]2;two\x1b\\\x1b]2;two\x07");
    assert_eq!(t.title(), "two");
    let events: Vec<_> = t.drain_events().collect();
    assert_eq!(
        events,
        [Event::Title("one".into()), Event::Title("two".into())]
    );
    t.feed(b"\x1b[22t\x1b]2;three\x07\x1b[23t");
    assert_eq!(t.title(), "two");
    t.feed("\x1b]2;a;b \u{2713}\x07".as_bytes());
    assert_eq!(t.title(), "a;b \u{2713}");
}

#[test]
fn working_directory() {
    let mut t = term(10, 3);
    t.feed(b"\x1b]7;file://host/home/me/my%20dir\x07");
    assert_eq!(
        t.drain_events().collect::<Vec<_>>(),
        [Event::Cwd("/home/me/my dir".into())]
    );
}

#[test]
fn clipboard() {
    let mut t = term(10, 3);
    t.feed(b"\x1b]52;c;aGVsbG8=\x07\x1b]52;;?\x07\x1b]52;p;!!\x07");
    assert_eq!(
        t.drain_events().collect::<Vec<_>>(),
        [
            Event::ClipboardStore {
                selection: b'c',
                data: b"hello".to_vec()
            },
            Event::ClipboardLoad { selection: b'c' }
        ]
    );
    let mut out = Vec::new();
    termy_engine::encode_clipboard_reply(b'c', b"hi", &mut out);
    assert_eq!(out, b"\x1b]52;c;aGk=\x1b\\");
}

#[test]
fn palette_set_query_reset() {
    let mut t = term(10, 3);
    t.feed(b"\x1b]4;1;rgb:12/34/56;2;#abcdef\x07");
    assert_eq!(t.palette().colors[1], Rgb::new(0x12, 0x34, 0x56));
    assert_eq!(t.palette().colors[2], Rgb::new(0xab, 0xcd, 0xef));
    assert_eq!(
        ask(&mut t, "\x1b]4;1;?\x07"),
        "\x1b]4;1;rgb:1212/3434/5656\x07"
    );
    assert_eq!(
        ask(&mut t, "\x1b]4;1;?\x1b\\"),
        "\x1b]4;1;rgb:1212/3434/5656\x1b\\"
    );
    t.feed(b"\x1b]104;1\x07");
    assert_eq!(
        t.palette().colors[1],
        termy_engine::Palette::default().colors[1]
    );
    assert_eq!(t.palette().colors[2], Rgb::new(0xab, 0xcd, 0xef));
    t.feed(b"\x1b]104\x07");
    assert_eq!(t.palette(), &termy_engine::Palette::default());
}

#[test]
fn dynamic_colors() {
    let mut t = term(10, 3);
    t.feed(b"\x1b]10;#102030\x07\x1b]11;rgb:ff/ff/ff\x07\x1b]12;#00ff00\x07");
    let p = t.palette();
    assert_eq!(
        (p.foreground, p.background, p.cursor),
        (
            Rgb::new(16, 32, 48),
            Rgb::new(255, 255, 255),
            Some(Rgb::new(0, 255, 0))
        )
    );
    assert_eq!(
        ask(&mut t, "\x1b]11;?\x07"),
        "\x1b]11;rgb:ffff/ffff/ffff\x07"
    );
    assert_eq!(
        ask(&mut t, "\x1b]10;?;?\x07"),
        "\x1b]10;rgb:1010/2020/3030\x07\x1b]11;rgb:ffff/ffff/ffff\x07"
    );
    t.feed(b"\x1b]110\x07\x1b]111\x07\x1b]112\x07");
    assert_eq!(t.palette(), &termy_engine::Palette::default());
}

#[test]
fn hyperlink_ids() {
    let t = run(
        10,
        1,
        "\x1b]8;id=a;http://x\x07ab\x1b]8;;\x07\x1b]8;id=a;http://x\x07c",
    );
    let (a, c) = (cell(&t, 0, 0), cell(&t, 2, 0));
    assert_eq!(a.style(), c.style());
    assert_eq!(t.hyperlink(&a).unwrap().id(), Some("a"));
}

#[test]
fn oversized_hyperlink_ids_and_uris_are_ignored() {
    let id = "i".repeat(256);
    let mut t = run(10, 1, &format!("\x1b]8;id={id};http://x\x07a"));
    assert_eq!(t.hyperlink(&cell(&t, 0, 0)).unwrap().id(), Some(&id[..]));
    t.feed(format!("\x1b]8;id={id}i;http://x\x07b").as_bytes());
    assert_eq!(t.hyperlink(&cell(&t, 1, 0)), None);
    t.feed(format!("\x1b]8;;http://{}\x07c", "x".repeat(8192)).as_bytes());
    assert_eq!(t.hyperlink(&cell(&t, 2, 0)), None);
}

#[test]
fn vt52_mode() {
    let mut t = term(10, 5);
    t.feed(b"\x1b[?2l\x1bY$%X\x1bA\x1bDY\x1bHZ\x1bZ");
    assert_eq!(t.text(), "Z\n\n\n     Y\n     X");
    assert_eq!(reply(&mut t), "\x1b/Z");
    t.feed(b"\x1bYz\x22");
    assert_eq!(pos(&t), (2, 0), "an out-of-range row leaves the row alone");
    t.feed(b"\x1bY\x21z");
    assert_eq!(
        pos(&t),
        (2, 1),
        "an out-of-range column leaves the column alone"
    );
    t.feed(b"\x1bH\x1bC\x1bJ\x1b<\x1b[1;1H\x1b[K");
    assert_eq!(
        t.text(),
        "",
        "ESC J erased below the cursor; ESC < returned to ANSI mode"
    );
}

#[test]
fn a_new_default_cursor_applies_unless_the_application_set_one() {
    let mut t = term(10, 3);
    t.set_default_cursor(CursorShape::Bar, true);
    assert_eq!(
        (t.cursor().shape, t.cursor().blinking),
        (CursorShape::Bar, true)
    );
    t.feed(b"\x1b[4 q");
    t.set_default_cursor(CursorShape::Block, false);
    assert_eq!(
        (t.cursor().shape, t.cursor().blinking),
        (CursorShape::Underline, false),
        "the application's DECSCUSR stays"
    );
    t.feed(b"\x1b[0 q");
    assert_eq!(
        (t.cursor().shape, t.cursor().blinking),
        (CursorShape::Block, false)
    );
}

#[test]
fn clear_history_drops_the_scrollback_and_keeps_the_screen() {
    let mut t = term(10, 3);
    t.feed(b"1\r\n2\r\n3\r\n4\r\n5");
    assert_eq!(t.history_len(), 2);
    t.scroll_display(1);
    t.clear_history();
    assert_eq!((t.history_len(), t.display_offset()), (0, 0));
    assert!(t.text().contains('5'));
}

#[test]
fn replies_nobody_takes_stay_bounded() {
    let mut t = term(80, 24);
    t.feed(&b"\x1b[6n".repeat(400_000));
    t.feed(&b"\x1bP+q544e\x1b\\".repeat(100_000));
    let output = t.take_output().unwrap();
    assert!(((1 << 20) - 5..=1 << 20).contains(&output.len()));
    assert!(output.ends_with(b"\x1b[1;1R"));
    assert!(output.starts_with(b"\x1b[1;1R"));
    assert_eq!(ask(&mut t, "\x1b[6n"), "\x1b[1;1R");
}

#[test]
fn events_nobody_drains_stay_bounded() {
    let mut t = term(80, 24);
    let mut bulk = Vec::new();
    for i in 0..100 {
        bulk.extend_from_slice(format!("\x1b]2;title {i}\x07").as_bytes());
        bulk.extend_from_slice(b"\x1b]7;file://host/");
        bulk.extend(std::iter::repeat_n(b'd', 64 << 10));
        bulk.push(7);
        bulk.extend_from_slice(format!("\x1b]9;note {i}\x07").as_bytes());
    }
    t.feed(&bulk);
    t.feed(&[7; 1_000_000]);
    let events: Vec<Event> = t.drain_events().collect();
    assert_eq!(events.len(), 64);
    assert_eq!(events.last(), Some(&Event::Bell));
    assert_eq!(events.iter().filter(|e| **e == Event::Bell).count(), 1);
    assert!(events.contains(&Event::Title("title 99".into())));
    assert_eq!(
        events.iter().filter(|e| matches!(e, Event::Cwd(_))).count(),
        1
    );
    assert!(events.contains(&Event::Notification {
        title: String::new(),
        body: "note 99".into()
    }));
}

#[test]
fn key_modifier_resources() {
    let mut t = term(10, 3);
    assert_eq!(t.input_modes().modify_other_keys, 0);
    t.feed(b"\x1b[>4;2m");
    assert_eq!(t.input_modes().modify_other_keys, 2);
    assert_eq!(ask(&mut t, "\x1b[?4m"), "\x1b[>4;2m");
    assert_eq!(ask(&mut t, "\x1b[?1m\x1b[?0m"), "\x1b[>1;2m\x1b[>0;0m");
    assert_eq!(ask(&mut t, "\x1b[?5m"), "", "no such resource");
    t.feed(b"\x1b[>4;1f");
    assert!(t.input_modes().format_other_keys);
    t.feed(b"\x1b[>4;9m");
    assert_eq!(t.input_modes().modify_other_keys, 2, "clamped");
    t.feed(b"\x1b[>4n");
    assert_eq!(t.input_modes().modify_other_keys, 0);
    t.feed(b"\x1b[>4;1m\x1b[>4m");
    assert_eq!(
        t.input_modes().modify_other_keys,
        0,
        "no value restores the default"
    );
    t.feed(b"\x1b[>1;0m");
    assert_eq!(
        ask(&mut t, "\x1b[?1m"),
        "\x1b[>1;2m",
        "fixed resources stay"
    );

    // Alt as ESC (1036 / 1039) and the application escape key (7727).
    assert!(t.input_modes().alt_escape);
    assert_eq!(
        ask(&mut t, "\x1b[?1039$p\x1b[?1036$p"),
        "\x1b[?1039;1$y\x1b[?1036;2$y"
    );
    t.feed(b"\x1b[?1039l");
    assert!(!t.input_modes().alt_escape);
    t.feed(b"\x1b[?1036h");
    assert!(t.input_modes().alt_escape, "either mode prefixes ESC");
    t.feed(b"\x1b[?7727h");
    assert!(t.input_modes().app_escape);
    assert_eq!(ask(&mut t, "\x1b[?7727$p"), "\x1b[?7727;1$y");
    t.feed(b"\x1bc");
    let m = t.input_modes();
    assert!(m.alt_escape && !m.app_escape && !m.format_other_keys);
}
