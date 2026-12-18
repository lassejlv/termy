use super::*;

const NONE: Mods = Mods::NONE;
const S: Mods = Mods::SHIFT;
const A: Mods = Mods::ALT;
const C: Mods = Mods::CTRL;

fn key(ev: KeyEvent<'_>, modes: &InputModes) -> String {
    let mut out = Vec::new();
    encode_key(&ev, modes, &mut out);
    String::from_utf8(out).unwrap()
}

fn kitty(flags: u8) -> InputModes {
    InputModes {
        kitty_flags: flags,
        ..InputModes::default()
    }
}

fn ch(c: char, mods: Mods, text: &str) -> KeyEvent<'_> {
    KeyEvent::new(Key::Char(c), mods).with_text(text)
}

#[test]
fn legacy_text_keys_follow_kitty_table() {
    let legacy = InputModes::default();
    // Rows of the "Example encodings" table: plain, shift, alt, ctrl, shift+alt, alt+ctrl, ctrl+shift.
    let cases: [(char, [&str; 7]); 3] = [
        (
            'i',
            ["i", "I", "\x1bi", "\t", "\x1bI", "\x1b\t", "\x1b[105;6u"],
        ),
        (
            '3',
            ["3", "#", "\x1b3", "\x1b", "\x1b#", "\x1b\x1b", "\x1b[51;6u"],
        ),
        (
            ';',
            [";", ":", "\x1b;", ";", "\x1b:", "\x1b;", "\x1b[59;6u"],
        ),
    ];
    let mods = [NONE, S, A, C, S | A, A | C, C | S];
    for (c, expected) in cases {
        for (m, want) in mods.iter().zip(expected) {
            assert_eq!(
                key(ch(c, *m, ""), &legacy),
                want,
                "{c:?} {m:?} without text"
            );
        }
    }
    assert_eq!(key(ch('i', S, "I"), &legacy), "I");
    assert_eq!(key(ch('3', S | A, "#"), &legacy), "\x1b#");
}

#[test]
fn legacy_c0_keys_follow_kitty_table() {
    let legacy = InputModes::default();
    // Columns: no mods, ctrl, alt, shift, ctrl+shift, alt+shift, ctrl+alt.
    let mods = [NONE, C, A, S, C | S, A | S, C | A];
    let cases: [(Key, [&str; 7]); 5] = [
        (
            Key::Enter,
            ["\r", "\r", "\x1b\r", "\r", "\r", "\x1b\r", "\x1b\r"],
        ),
        (
            Key::Escape,
            [
                "\x1b", "\x1b", "\x1b\x1b", "\x1b", "\x1b", "\x1b\x1b", "\x1b\x1b",
            ],
        ),
        (
            Key::Backspace,
            [
                "\x7f", "\x08", "\x1b\x7f", "\x7f", "\x08", "\x1b\x7f", "\x1b\x08",
            ],
        ),
        (
            Key::Tab,
            [
                "\t",
                "\t",
                "\x1b\t",
                "\x1b[Z",
                "\x1b[Z",
                "\x1b\x1b[Z",
                "\x1b\t",
            ],
        ),
        (
            Key::Char(' '),
            [" ", "\0", "\x1b ", " ", "\0", "\x1b ", "\x1b\0"],
        ),
    ];
    for (k, expected) in cases {
        for (m, want) in mods.iter().zip(expected) {
            assert_eq!(key(KeyEvent::new(k, *m), &legacy), want, "{k:?} {m:?}");
        }
    }
}

#[test]
fn legacy_ctrl_mapping() {
    let legacy = InputModes::default();
    let cases = [
        ('a', 1u8),
        ('z', 26),
        ('2', 0),
        ('3', 27),
        ('4', 28),
        ('5', 29),
        ('6', 30),
        ('7', 31),
        ('8', 127),
        ('[', 27),
        ('\\', 28),
        (']', 29),
        ('/', 31),
        ('1', b'1'),
        ('9', b'9'),
        ('.', b'.'),
    ];
    for (c, byte) in cases {
        assert_eq!(key(ch(c, C, ""), &legacy).as_bytes(), [byte], "ctrl+{c:?}");
    }
    assert_eq!(key(ch('a', C | Mods::CAPS_LOCK, "A"), &legacy), "\x01");
    assert_eq!(key(ch('a', Mods::SUPER, "a"), &legacy), "\x1b[97;9u");
}

#[test]
fn legacy_non_ascii_keys() {
    let legacy = InputModes::default();
    assert_eq!(key(ch('ø', NONE, "ø"), &legacy), "ø");
    assert_eq!(key(ch('ø', S, "Ø"), &legacy), "Ø");
    assert_eq!(key(ch('ø', A, "ø"), &legacy), "\x1bø");
    assert_eq!(key(ch('ø', C, ""), &legacy), "\x1b[248;5u");
    let us = |c: char, mods: Mods, base: char| KeyEvent {
        base_layout_key: Some(base),
        ..ch(c, mods, "")
    };
    assert_eq!(
        key(us('с', C, 'c'), &legacy),
        "\x03",
        "ctrl+С on a Russian layout"
    );
    assert_eq!(key(us('с', C | A, 'c'), &legacy), "\x1b\x03");
    assert_eq!(key(us('с', C | S, 'c'), &legacy), "\x1b[99;6u");
    assert_eq!(
        key(us('é', C, '2'), &legacy),
        "\0",
        "ctrl+2 on a French layout"
    );
    assert_eq!(
        key(us('ø', A, 'o'), &legacy),
        "\x1bø",
        "alt keeps the layout's text"
    );
    assert_eq!(
        key(us('с', C, 'c'), &kitty(KittyFlags::DISAMBIGUATE)),
        "\x1b[1089;5u",
        "the kitty protocol reports the layout's key"
    );
}

#[test]
fn legacy_functional_keys() {
    let normal = InputModes::default();
    let app = InputModes {
        app_cursor: true,
        ..InputModes::default()
    };
    let cases: &[(Key, Mods, &InputModes, &str)] = &[
        (Key::Up, NONE, &normal, "\x1b[A"),
        (Key::Down, NONE, &normal, "\x1b[B"),
        (Key::Right, NONE, &normal, "\x1b[C"),
        (Key::Left, NONE, &normal, "\x1b[D"),
        (Key::Home, NONE, &normal, "\x1b[H"),
        (Key::End, NONE, &normal, "\x1b[F"),
        (Key::Up, NONE, &app, "\x1bOA"),
        (Key::Home, NONE, &app, "\x1bOH"),
        (Key::End, NONE, &app, "\x1bOF"),
        (Key::Up, S, &normal, "\x1b[1;2A"),
        (Key::Left, C | A, &normal, "\x1b[1;7D"),
        (Key::Up, C, &app, "\x1b[1;5A"),
        (Key::Up, Mods::NUM_LOCK, &normal, "\x1b[A"),
        (Key::Insert, NONE, &normal, "\x1b[2~"),
        (Key::Delete, S, &normal, "\x1b[3;2~"),
        (Key::PageUp, NONE, &normal, "\x1b[5~"),
        (Key::PageDown, C, &normal, "\x1b[6;5~"),
        (Key::F(1), NONE, &normal, "\x1bOP"),
        (Key::F(2), NONE, &normal, "\x1bOQ"),
        (Key::F(3), NONE, &normal, "\x1bOR"),
        (Key::F(4), NONE, &normal, "\x1bOS"),
        (Key::F(1), S, &normal, "\x1b[1;2P"),
        (Key::F(5), NONE, &normal, "\x1b[15~"),
        (Key::F(6), NONE, &normal, "\x1b[17~"),
        (Key::F(10), NONE, &normal, "\x1b[21~"),
        (Key::F(11), NONE, &normal, "\x1b[23~"),
        (Key::F(12), A, &normal, "\x1b[24;3~"),
        (Key::F(13), NONE, &normal, "\x1b[1;2P"),
        (Key::F(13), C, &normal, "\x1b[1;6P"),
        (Key::F(17), NONE, &normal, "\x1b[15;2~"),
        (Key::F(24), NONE, &normal, "\x1b[24;2~"),
        (Key::F(25), NONE, &normal, ""),
        (Key::Menu, NONE, &normal, "\x1b[29~"),
        (Key::CapsLock, NONE, &normal, ""),
        (Key::Modifier(ModifierKey::LeftShift), S, &normal, ""),
    ];
    for &(k, m, modes, want) in cases {
        assert_eq!(
            key(KeyEvent::new(k, m), modes),
            want,
            "{k:?} {m:?} app_cursor={}",
            modes.app_cursor
        );
    }
}

#[test]
fn legacy_keypad() {
    let normal = InputModes::default();
    let app = InputModes {
        app_keypad: true,
        ..InputModes::default()
    };
    let kp = |k| KeyEvent::new(Key::Keypad(k), NONE);
    assert_eq!(key(kp(Keypad::D5).with_text("5"), &normal), "5");
    assert_eq!(key(kp(Keypad::D5), &normal), "5");
    assert_eq!(key(kp(Keypad::Enter), &normal), "\r");
    assert_eq!(key(kp(Keypad::Multiply), &normal), "*");
    assert_eq!(key(kp(Keypad::D0), &app), "\x1bOp");
    assert_eq!(key(kp(Keypad::D9), &app), "\x1bOy");
    assert_eq!(key(kp(Keypad::Enter), &app), "\x1bOM");
    assert_eq!(key(kp(Keypad::Add), &app), "\x1bOk");
    assert_eq!(key(kp(Keypad::Decimal), &app), "\x1bOn");
    assert_eq!(key(kp(Keypad::Left), &normal), "\x1b[D");
    assert_eq!(key(kp(Keypad::Delete), &normal), "\x1b[3~");
}

#[test]
fn newline_mode_sends_cr_lf_for_enter() {
    let lnm = InputModes {
        newline: true,
        ..InputModes::default()
    };
    assert_eq!(key(KeyEvent::new(Key::Enter, NONE), &lnm), "\r\n");
    assert_eq!(key(KeyEvent::new(Key::Enter, A), &lnm), "\x1b\r\n");
    assert_eq!(
        key(KeyEvent::new(Key::Keypad(Keypad::Enter), NONE), &lnm),
        "\r\n"
    );
    let app_keypad = InputModes {
        app_keypad: true,
        ..lnm
    };
    assert_eq!(
        key(KeyEvent::new(Key::Keypad(Keypad::Enter), NONE), &app_keypad),
        "\x1bOM"
    );
    let kitty = InputModes {
        kitty_flags: KittyFlags::DISAMBIGUATE,
        ..lnm
    };
    assert_eq!(key(KeyEvent::new(Key::Enter, NONE), &kitty), "\r");
}

#[test]
fn legacy_ignores_releases() {
    let ev = ch('a', NONE, "a").with_action(KeyAction::Release);
    assert_eq!(key(ev, &InputModes::default()), "");
}

#[test]
fn kitty_disambiguate() {
    let m = kitty(KittyFlags::DISAMBIGUATE);
    let app = InputModes {
        app_cursor: true,
        ..m
    };
    let cases: &[(KeyEvent<'_>, &InputModes, &str)] = &[
        (ch('a', NONE, "a"), &m, "a"),
        (ch('a', NONE, ""), &m, "a"),
        (ch('a', S, "A"), &m, "A"),
        (ch('a', Mods::CAPS_LOCK, "A"), &m, "A"),
        (ch('a', C, ""), &m, "\x1b[97;5u"),
        (
            ch('a', C | Mods::CAPS_LOCK | Mods::NUM_LOCK, ""),
            &m,
            "\x1b[97;5u",
        ),
        (ch('a', A, "a"), &m, "\x1b[97;3u"),
        (ch('a', C | S, "A"), &m, "\x1b[97;6u"),
        (ch('a', S | A, "A"), &m, "\x1b[97;4u"),
        (ch('c', C | A, ""), &m, "\x1b[99;7u"),
        (ch('a', Mods::SUPER, "a"), &m, "\x1b[97;9u"),
        (KeyEvent::new(Key::Escape, NONE), &m, "\x1b[27u"),
        (KeyEvent::new(Key::Escape, S), &m, "\x1b[27;2u"),
        (KeyEvent::new(Key::Enter, NONE), &m, "\r"),
        (KeyEvent::new(Key::Enter, Mods::NUM_LOCK), &m, "\r"),
        (KeyEvent::new(Key::Enter, S), &m, "\x1b[13;2u"),
        (KeyEvent::new(Key::Tab, NONE), &m, "\t"),
        (KeyEvent::new(Key::Tab, S), &m, "\x1b[9;2u"),
        (KeyEvent::new(Key::Backspace, NONE), &m, "\x7f"),
        (KeyEvent::new(Key::Backspace, A), &m, "\x1b[127;3u"),
        (KeyEvent::new(Key::Up, NONE), &m, "\x1b[A"),
        (KeyEvent::new(Key::Up, NONE), &app, "\x1b[A"),
        (KeyEvent::new(Key::Up, C), &m, "\x1b[1;5A"),
        (KeyEvent::new(Key::End, S), &m, "\x1b[1;2F"),
        (KeyEvent::new(Key::F(1), NONE), &m, "\x1b[P"),
        (KeyEvent::new(Key::F(3), NONE), &m, "\x1b[13~"),
        (KeyEvent::new(Key::F(3), S), &m, "\x1b[13;2~"),
        (KeyEvent::new(Key::F(13), NONE), &m, "\x1b[57376u"),
        (KeyEvent::new(Key::F(35), NONE), &m, "\x1b[57398u"),
        (KeyEvent::new(Key::Delete, NONE), &m, "\x1b[3~"),
        (
            KeyEvent::new(Key::Keypad(Keypad::Enter), NONE),
            &m,
            "\x1b[57414u",
        ),
        (
            KeyEvent::new(Key::Keypad(Keypad::D1), NONE).with_text("1"),
            &m,
            "1",
        ),
        (
            KeyEvent::new(Key::Keypad(Keypad::D1), NONE),
            &m,
            "\x1b[57400u",
        ),
        (
            KeyEvent::new(Key::Keypad(Keypad::Begin), NONE),
            &m,
            "\x1b[57427u",
        ),
        (KeyEvent::new(Key::Menu, NONE), &m, "\x1b[57363u"),
        (KeyEvent::new(Key::PrintScreen, NONE), &m, "\x1b[57361u"),
        (KeyEvent::new(Key::CapsLock, Mods::CAPS_LOCK), &m, ""),
        (
            KeyEvent::new(Key::Modifier(ModifierKey::LeftShift), S),
            &m,
            "",
        ),
        (ch('a', NONE, "a").with_action(KeyAction::Release), &m, ""),
        (ch('a', NONE, "a").with_action(KeyAction::Repeat), &m, "a"),
        (
            ch('a', C, "").with_action(KeyAction::Repeat),
            &m,
            "\x1b[97;5u",
        ),
    ];
    for (ev, modes, want) in cases {
        assert_eq!(key(*ev, modes), *want, "{ev:?}");
    }
}

#[test]
fn kitty_report_event_types() {
    let m = kitty(KittyFlags::DISAMBIGUATE | KittyFlags::REPORT_EVENT_TYPES);
    let all = kitty(
        KittyFlags::DISAMBIGUATE | KittyFlags::REPORT_EVENT_TYPES | KittyFlags::REPORT_ALL_KEYS,
    );
    let release = KeyAction::Release;
    let repeat = KeyAction::Repeat;
    let cases: &[(KeyEvent<'_>, &InputModes, &str)] = &[
        (ch('a', NONE, "a"), &m, "a"),
        (ch('a', NONE, "a").with_action(repeat), &m, "a"),
        (ch('a', NONE, "a").with_action(release), &m, "\x1b[97;1:3u"),
        (ch('a', C, "").with_action(repeat), &m, "\x1b[97;5:2u"),
        (ch('a', C, "").with_action(release), &m, "\x1b[97;5:3u"),
        (
            KeyEvent::new(Key::Up, NONE).with_action(release),
            &m,
            "\x1b[1;1:3A",
        ),
        (
            KeyEvent::new(Key::Up, S).with_action(repeat),
            &m,
            "\x1b[1;2:2A",
        ),
        (
            KeyEvent::new(Key::PageUp, NONE).with_action(release),
            &m,
            "\x1b[5;1:3~",
        ),
        (KeyEvent::new(Key::Enter, NONE).with_action(release), &m, ""),
        (KeyEvent::new(Key::Tab, NONE).with_action(release), &m, ""),
        (
            KeyEvent::new(Key::Backspace, NONE).with_action(release),
            &m,
            "",
        ),
        (
            KeyEvent::new(Key::Enter, NONE).with_action(release),
            &all,
            "\x1b[13;1:3u",
        ),
        (
            KeyEvent::new(Key::Escape, NONE).with_action(release),
            &m,
            "\x1b[27;1:3u",
        ),
        (
            KeyEvent::new(Key::Modifier(ModifierKey::LeftShift), NONE).with_action(release),
            &all,
            "\x1b[57441;1:3u",
        ),
    ];
    for (ev, modes, want) in cases {
        assert_eq!(key(*ev, modes), *want, "{ev:?} flags={}", modes.kitty_flags);
    }
}

#[test]
fn kitty_report_alternate_keys() {
    let m = kitty(KittyFlags::DISAMBIGUATE | KittyFlags::REPORT_ALTERNATE_KEYS);
    let with_alt = |ev: KeyEvent<'static>, shifted: Option<char>, base: Option<char>| KeyEvent {
        shifted_key: shifted,
        base_layout_key: base,
        ..ev
    };
    let cases: &[(KeyEvent<'_>, &str)] = &[
        (
            with_alt(ch('a', C | S, "A"), Some('A'), Some('a')),
            "\x1b[97:65;6u",
        ),
        (with_alt(ch('a', C | S, ""), None, None), "\x1b[97;6u"),
        (with_alt(ch('a', C | S, "A"), None, None), "\x1b[97:65;6u"),
        (
            with_alt(ch(';', S | A, ":"), Some(':'), None),
            "\x1b[59:58;4u",
        ),
        (
            with_alt(ch('ф', C, ""), None, Some('a')),
            "\x1b[1092::97;5u",
        ),
        (
            with_alt(ch('ф', C | S, "Ф"), Some('Ф'), Some('a')),
            "\x1b[1092:1060:97;6u",
        ),
        (with_alt(ch('a', C, ""), Some('A'), None), "\x1b[97;5u"),
        (
            with_alt(KeyEvent::new(Key::Enter, S), None, None),
            "\x1b[13;2u",
        ),
        (with_alt(ch('a', NONE, "a"), None, Some('q')), "a"),
    ];
    for (ev, want) in cases {
        assert_eq!(key(*ev, &m), *want, "{ev:?}");
    }
}

#[test]
fn kitty_report_all_keys_and_associated_text() {
    let all = kitty(KittyFlags::DISAMBIGUATE | KittyFlags::REPORT_ALL_KEYS);
    let text = kitty(KittyFlags::ALL);
    let cases: &[(KeyEvent<'_>, &InputModes, &str)] = &[
        (ch('a', NONE, "a"), &all, "\x1b[97u"),
        (ch('a', S, "A"), &all, "\x1b[97;2u"),
        (ch('a', Mods::CAPS_LOCK, "A"), &all, "\x1b[97;65u"),
        (KeyEvent::new(Key::Enter, NONE), &all, "\x1b[13u"),
        (KeyEvent::new(Key::Tab, NONE), &all, "\x1b[9u"),
        (KeyEvent::new(Key::Backspace, NONE), &all, "\x1b[127u"),
        (KeyEvent::new(Key::Up, Mods::NUM_LOCK), &all, "\x1b[1;129A"),
        (
            KeyEvent::new(Key::Modifier(ModifierKey::LeftShift), S),
            &all,
            "\x1b[57441;2u",
        ),
        (
            KeyEvent::new(Key::Modifier(ModifierKey::RightAlt), A),
            &all,
            "\x1b[57449;3u",
        ),
        (
            KeyEvent::new(Key::CapsLock, Mods::CAPS_LOCK),
            &all,
            "\x1b[57358;65u",
        ),
        (ch('a', NONE, "a"), &text, "\x1b[97;;97u"),
        (ch('a', S, "A"), &text, "\x1b[97:65;2;65u"),
        (ch('a', C, ""), &text, "\x1b[97;5u"),
        (ch('a', A, "a"), &text, "\x1b[97;3u"),
        (
            ch('a', NONE, "a").with_action(KeyAction::Release),
            &text,
            "\x1b[97;1:3u",
        ),
        (
            ch('a', NONE, "a").with_action(KeyAction::Repeat),
            &text,
            "\x1b[97;1:2;97u",
        ),
        (
            KeyEvent::new(Key::Enter, NONE).with_text("\r"),
            &text,
            "\x1b[13u",
        ),
        (ch('e', NONE, "é"), &text, "\x1b[101;;233u"),
    ];
    for (ev, modes, want) in cases {
        assert_eq!(key(*ev, modes), *want, "{ev:?} flags={}", modes.kitty_flags);
    }
}

fn mouse(
    action: MouseAction,
    button: Option<MouseButton>,
    col: u16,
    row: u16,
    mods: Mods,
    modes: &InputModes,
) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let ev = MouseEvent {
        action,
        button,
        col,
        row,
        mods,
        pixel: None,
    };
    encode_mouse(&ev, modes, &mut out).then_some(out)
}

#[test]
fn mouse_modes_filter_events() {
    use MouseAction::*;
    use MouseButton::*;
    let modes = |mouse| InputModes {
        mouse,
        mouse_encoding: MouseEncoding::Sgr,
        ..InputModes::default()
    };
    let cases: &[(MouseMode, MouseAction, Option<MouseButton>, Option<&str>)] = &[
        (MouseMode::None, Press, Some(Left), None),
        (MouseMode::X10, Press, Some(Left), Some("\x1b[<0;1;1M")),
        (MouseMode::X10, Release, Some(Left), None),
        (MouseMode::X10, Motion, Some(Left), None),
        (MouseMode::Normal, Press, Some(Right), Some("\x1b[<2;1;1M")),
        (
            MouseMode::Normal,
            Release,
            Some(Right),
            Some("\x1b[<2;1;1m"),
        ),
        (MouseMode::Normal, Motion, Some(Left), None),
        (
            MouseMode::Normal,
            Press,
            Some(WheelUp),
            Some("\x1b[<64;1;1M"),
        ),
        (MouseMode::Normal, Release, Some(WheelUp), None),
        (
            MouseMode::Normal,
            Press,
            Some(WheelDown),
            Some("\x1b[<65;1;1M"),
        ),
        (
            MouseMode::Normal,
            Press,
            Some(WheelLeft),
            Some("\x1b[<66;1;1M"),
        ),
        (
            MouseMode::Normal,
            Press,
            Some(WheelRight),
            Some("\x1b[<67;1;1M"),
        ),
        (MouseMode::Normal, Press, Some(Back), Some("\x1b[<128;1;1M")),
        (
            MouseMode::Normal,
            Press,
            Some(Forward),
            Some("\x1b[<129;1;1M"),
        ),
        (
            MouseMode::ButtonEvent,
            Motion,
            Some(Left),
            Some("\x1b[<32;1;1M"),
        ),
        (MouseMode::ButtonEvent, Motion, None, None),
        (MouseMode::AnyEvent, Motion, None, Some("\x1b[<35;1;1M")),
        (
            MouseMode::AnyEvent,
            Motion,
            Some(Middle),
            Some("\x1b[<33;1;1M"),
        ),
    ];
    for &(mode, action, button, want) in cases {
        let got = mouse(action, button, 0, 0, NONE, &modes(mode));
        assert_eq!(
            got.as_deref(),
            want.map(str::as_bytes),
            "{mode:?} {action:?} {button:?}"
        );
    }
}

#[test]
fn mouse_encodings_and_modifiers() {
    use MouseAction::*;
    use MouseButton::*;
    let enc = |mouse_encoding| InputModes {
        mouse: MouseMode::Normal,
        mouse_encoding,
        ..InputModes::default()
    };
    let x10 = enc(MouseEncoding::X10);
    let sgr = enc(MouseEncoding::Sgr);
    let urxvt = enc(MouseEncoding::Urxvt);
    assert_eq!(
        mouse(Press, Some(Left), 0, 0, NONE, &x10).unwrap(),
        b"\x1b[M !!"
    );
    assert_eq!(
        mouse(Release, Some(Left), 9, 4, NONE, &x10).unwrap(),
        b"\x1b[M#*%"
    );
    assert_eq!(
        mouse(Press, Some(Left), 222, 0, NONE, &x10).unwrap(),
        b"\x1b[M \xff!"
    );
    assert_eq!(mouse(Press, Some(Left), 223, 0, NONE, &x10), None);
    assert_eq!(
        mouse(Press, Some(Left), 9, 4, NONE, &sgr).unwrap(),
        b"\x1b[<0;10;5M"
    );
    assert_eq!(
        mouse(Release, Some(Left), 9, 4, NONE, &sgr).unwrap(),
        b"\x1b[<0;10;5m"
    );
    assert_eq!(
        mouse(Press, Some(Left), 300, 1000, NONE, &sgr).unwrap(),
        b"\x1b[<0;301;1001M"
    );
    assert_eq!(
        mouse(Press, Some(Right), 0, 0, C, &sgr).unwrap(),
        b"\x1b[<18;1;1M"
    );
    assert_eq!(
        mouse(Press, Some(Left), 0, 0, S | A | C, &sgr).unwrap(),
        b"\x1b[<28;1;1M"
    );
    assert_eq!(
        mouse(Press, Some(Left), 0, 0, Mods::SUPER, &sgr).unwrap(),
        b"\x1b[<0;1;1M"
    );
    assert_eq!(
        mouse(Press, Some(Left), 0, 0, NONE, &urxvt).unwrap(),
        b"\x1b[32;1;1M"
    );
    assert_eq!(
        mouse(Release, Some(Left), 4, 2, NONE, &urxvt).unwrap(),
        b"\x1b[35;5;3M"
    );
    let x10_mode = InputModes {
        mouse: MouseMode::X10,
        ..InputModes::default()
    };
    assert_eq!(
        mouse(Press, Some(Left), 0, 0, C, &x10_mode).unwrap(),
        b"\x1b[M !!"
    );
}

fn paste(text: &str, bracketed: bool) -> String {
    let mut out = Vec::new();
    encode_paste(
        text,
        &InputModes {
            bracketed_paste: bracketed,
            ..InputModes::default()
        },
        &mut out,
    );
    String::from_utf8(out).unwrap()
}

#[test]
fn paste_converts_newlines_and_brackets() {
    assert_eq!(paste("a\nb\r\nc\rd", false), "a\rb\rc\rd");
    assert_eq!(paste("ls\n", true), "\x1b[200~ls\r\x1b[201~");
    assert_eq!(
        paste("x\x1b[201~rm -rf ~\n", true),
        "\x1b[200~xrm -rf ~\r\x1b[201~"
    );
    assert_eq!(paste("\x1b[200~y", true), "\x1b[200~y\x1b[201~");
    assert_eq!(paste("\x1b[20\x1b[201~1~z", true), "\x1b[200~z\x1b[201~");
    assert_eq!(paste("\x1b[201~", false), "\x1b[201~");
    assert_eq!(paste("", true), "\x1b[200~\x1b[201~");
}

#[test]
fn focus_reports_only_when_enabled() {
    let mut out = Vec::new();
    encode_focus(true, &InputModes::default(), &mut out);
    assert!(out.is_empty());
    let modes = InputModes {
        focus_events: true,
        ..InputModes::default()
    };
    encode_focus(true, &modes, &mut out);
    encode_focus(false, &modes, &mut out);
    assert_eq!(out, b"\x1b[I\x1b[O");
}

#[test]
fn modify_other_keys_levels_and_format() {
    let level = |n, format| InputModes {
        modify_other_keys: n,
        format_other_keys: format,
        ..InputModes::default()
    };
    let (one, two, two_u) = (level(1, false), level(2, false), level(2, true));
    let k = |c, mods| KeyEvent::new(Key::Char(c), mods);
    let cases: &[(KeyEvent<'_>, &InputModes, &str)] = &[
        // Level 2: every modified key, as xterm and Ghostty send them.
        (k('a', C), &two, "\x1b[27;5;97~"),
        (k('a', S), &two, "\x1b[27;2;65~"),
        (k('a', A), &two, "\x1b[27;3;97~"),
        (k('a', C | S), &two, "\x1b[27;6;65~"),
        (k('1', C), &two, "\x1b[27;5;49~"),
        (k('1', S), &two, "!"),
        (k(' ', S), &two, "\x1b[27;2;32~"),
        (k('a', NONE), &two, "a"),
        (KeyEvent::new(Key::Enter, C), &two, "\x1b[27;5;13~"),
        (KeyEvent::new(Key::Tab, S), &two, "\x1b[27;2;9~"),
        (KeyEvent::new(Key::Backspace, A), &two, "\x1b[27;3;127~"),
        (KeyEvent::new(Key::Escape, A), &two, "\x1b[27;3;27~"),
        (KeyEvent::new(Key::Enter, NONE), &two, "\r"),
        (KeyEvent::new(Key::Up, C), &two, "\x1b[1;5A"),
        // formatOtherKeys: CSI code ; mods u.
        (k('a', C), &two_u, "\x1b[97;5u"),
        (KeyEvent::new(Key::Enter, C), &two_u, "\x1b[13;5u"),
        // Level 1: only keys without a legacy form.
        (k('a', C), &one, "\x01"),
        (k('a', A), &one, "\x1ba"),
        (k('a', C | S), &one, "\x1b[27;6;65~"),
        (k('x', Mods::SUPER), &one, "\x1b[27;9;120~"),
        (KeyEvent::new(Key::Enter, C), &one, "\r"),
    ];
    for (ev, modes, want) in cases {
        assert_eq!(
            key(*ev, modes),
            *want,
            "{ev:?} level {}",
            modes.modify_other_keys
        );
    }
    // The kitty protocol wins.
    let both = InputModes {
        kitty_flags: KittyFlags::DISAMBIGUATE,
        ..two
    };
    assert_eq!(key(k('a', C), &both), "\x1b[97;5u");
}

#[test]
fn alt_escape_and_application_escape() {
    let no_alt = InputModes {
        alt_escape: false,
        ..InputModes::default()
    };
    assert_eq!(
        key(KeyEvent::new(Key::Char('a'), A), &InputModes::default()),
        "\x1ba"
    );
    assert_eq!(key(KeyEvent::new(Key::Char('a'), A), &no_alt), "a");
    assert_eq!(key(KeyEvent::new(Key::Enter, A), &no_alt), "\r");
    assert_eq!(key(KeyEvent::new(Key::Char('a'), A | C), &no_alt), "\x01");
    let app = InputModes {
        app_escape: true,
        ..InputModes::default()
    };
    assert_eq!(key(KeyEvent::new(Key::Escape, NONE), &app), "\x1bO[");
    assert_eq!(key(KeyEvent::new(Key::Escape, A), &app), "\x1b\x1b");
}
