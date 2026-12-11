//! Input encoders, called the way C would call them.

use std::ptr::{null, null_mut};

use termy::*;

fn key(key: TermyKey, codepoint: u32, mods: TermyMods) -> TermyKeyEvent {
    TermyKeyEvent {
        key,
        codepoint,
        shifted_codepoint: 0,
        base_layout_codepoint: 0,
        mods,
        action: TERMY_KEY_PRESS,
        text: null(),
        text_len: 0,
    }
}

fn encode_key(ev: &TermyKeyEvent, modes: &TermyInputModes) -> Result<Vec<u8>, TermyResult> {
    let mut buf = [0u8; 64];
    let mut len = 0;
    match unsafe { termy_encode_key(ev, modes, buf.as_mut_ptr(), buf.len(), &mut len) } {
        TERMY_OK => Ok(buf[..len].to_vec()),
        rc => Err(rc),
    }
}

fn encode_mouse(ev: &TermyMouseEvent, modes: &TermyInputModes) -> Result<Vec<u8>, TermyResult> {
    let mut buf = [0u8; 64];
    let mut len = 0;
    match unsafe { termy_encode_mouse(ev, modes, buf.as_mut_ptr(), buf.len(), &mut len) } {
        TERMY_OK => Ok(buf[..len].to_vec()),
        rc => Err(rc),
    }
}

#[test]
fn legacy_keys() {
    let m = TermyInputModes::default();
    assert_eq!(encode_key(&key(TERMY_KEY_ENTER, 0, 0), &m).unwrap(), b"\r");
    assert_eq!(encode_key(&key(TERMY_KEY_UP, 0, 0), &m).unwrap(), b"\x1b[A");
    assert_eq!(
        encode_key(&key(TERMY_KEY_CHAR, 'c' as u32, TERMY_MOD_CTRL), &m).unwrap(),
        b"\x03"
    );
    assert_eq!(
        encode_key(&key(TERMY_KEY_F1 + 4, 0, 0), &m).unwrap(),
        b"\x1b[15~"
    );
    assert_eq!(encode_key(&key(TERMY_KEY_F35, 0, 0), &m).unwrap(), b"");
    assert_eq!(
        encode_key(&key(TERMY_KEY_KP_ENTER, 0, 0), &m).unwrap(),
        b"\r"
    );
    assert_eq!(
        encode_key(&key(TERMY_KEY_LEFT_SHIFT, 0, TERMY_MOD_SHIFT), &m).unwrap(),
        b""
    );
    let app = TermyInputModes {
        app_cursor: true,
        ..m
    };
    assert_eq!(
        encode_key(&key(TERMY_KEY_UP, 0, 0), &app).unwrap(),
        b"\x1bOA"
    );

    let mut ev = key(TERMY_KEY_CHAR, 'a' as u32, TERMY_MOD_SHIFT);
    ev.text = c"A".as_ptr();
    ev.text_len = 1;
    assert_eq!(encode_key(&ev, &m).unwrap(), b"A");
    ev.action = TERMY_KEY_RELEASE;
    assert_eq!(encode_key(&ev, &m).unwrap(), b"");
}

#[test]
fn kitty_keys() {
    let m = TermyInputModes {
        kitty_flags: TERMY_KITTY_DISAMBIGUATE | TERMY_KITTY_REPORT_EVENT_TYPES,
        ..TermyInputModes::default()
    };
    assert_eq!(
        encode_key(&key(TERMY_KEY_ESCAPE, 0, 0), &m).unwrap(),
        b"\x1b[27u"
    );
    let mut ev = key(TERMY_KEY_CHAR, 'a' as u32, TERMY_MOD_CTRL);
    ev.action = TERMY_KEY_RELEASE;
    assert_eq!(encode_key(&ev, &m).unwrap(), b"\x1b[97;5:3u");
}

#[test]
fn invalid_key_events() {
    let m = TermyInputModes::default();
    for bad in [
        key(0, 0, 0),
        key(22, 0, 0),
        key(TERMY_KEY_F35 + 1, 0, 0),
        key(TERMY_KEY_KP_BEGIN + 1, 0, 0),
        key(TERMY_KEY_RIGHT_SUPER + 1, 0, 0),
        key(TERMY_KEY_CHAR, 0, 0),
        key(TERMY_KEY_CHAR, 0xd800, 0),
        key(TERMY_KEY_ENTER, 0, 0x100),
        TermyKeyEvent {
            action: 3,
            ..key(TERMY_KEY_ENTER, 0, 0)
        },
        TermyKeyEvent {
            shifted_codepoint: 0x110000,
            ..key(TERMY_KEY_ENTER, 0, 0)
        },
        TermyKeyEvent {
            text: c"\xff".as_ptr(),
            text_len: 1,
            ..key(TERMY_KEY_ENTER, 0, 0)
        },
        TermyKeyEvent {
            text_len: 1,
            ..key(TERMY_KEY_ENTER, 0, 0)
        },
    ] {
        let rc = encode_key(&bad, &m).unwrap_err();
        assert!(
            rc == TERMY_ERR_INVALID || rc == TERMY_ERR_NULL,
            "{bad:?}: {rc}"
        );
    }
    let bad_modes = TermyInputModes { mouse: 5, ..m };
    assert_eq!(
        encode_key(&key(TERMY_KEY_ENTER, 0, 0), &bad_modes),
        Err(TERMY_ERR_INVALID)
    );
}

#[test]
fn small_buffers_report_the_needed_size() {
    let m = TermyInputModes::default();
    let ev = key(TERMY_KEY_F1 + 11, 0, TERMY_MOD_CTRL);
    let mut len = 0;
    let mut buf = [0u8; 2];
    unsafe {
        let rc = termy_encode_key(&ev, &m, buf.as_mut_ptr(), buf.len(), &mut len);
        assert_eq!((rc, len), (TERMY_ERR_BUFFER_TOO_SMALL, 7));
        let rc = termy_encode_key(&ev, &m, null_mut(), 0, &mut len);
        assert_eq!((rc, len), (TERMY_ERR_BUFFER_TOO_SMALL, 7));
        let rc = termy_encode_key(&ev, &m, null_mut(), 8, &mut len);
        assert_eq!(rc, TERMY_ERR_NULL);
        assert_eq!(
            termy_encode_key(&ev, &m, buf.as_mut_ptr(), 2, null_mut()),
            TERMY_ERR_NULL
        );
        assert_eq!(
            termy_encode_key(null(), &m, buf.as_mut_ptr(), 2, &mut len),
            TERMY_ERR_NULL
        );
        assert_eq!(
            termy_encode_key(&ev, null(), buf.as_mut_ptr(), 2, &mut len),
            TERMY_ERR_NULL
        );
    }
}

#[test]
fn mouse() {
    let off = TermyInputModes::default();
    let sgr = TermyInputModes {
        mouse: TERMY_MOUSE_MODE_NORMAL,
        mouse_encoding: TERMY_MOUSE_ENCODING_SGR,
        ..off
    };
    let press = TermyMouseEvent {
        action: TERMY_MOUSE_PRESS,
        button: TERMY_MOUSE_BUTTON_LEFT,
        mods: 0,
        col: 4,
        row: 1,
        has_pixel: false,
        pixel_x: 0,
        pixel_y: 0,
    };
    assert_eq!(encode_mouse(&press, &off).unwrap(), b"");
    assert_eq!(encode_mouse(&press, &sgr).unwrap(), b"\x1b[<0;5;2M");
    let release = TermyMouseEvent {
        action: TERMY_MOUSE_RELEASE,
        ..press
    };
    assert_eq!(encode_mouse(&release, &sgr).unwrap(), b"\x1b[<0;5;2m");
    let wheel = TermyMouseEvent {
        button: TERMY_MOUSE_BUTTON_WHEEL_DOWN,
        ..press
    };
    assert_eq!(encode_mouse(&wheel, &sgr).unwrap(), b"\x1b[<65;5;2M");
    let motion = TermyMouseEvent {
        action: TERMY_MOUSE_MOTION,
        button: TERMY_MOUSE_BUTTON_NONE,
        ..press
    };
    assert_eq!(encode_mouse(&motion, &sgr).unwrap(), b"");
    for bad in [
        TermyMouseEvent { action: 3, ..press },
        TermyMouseEvent {
            button: 12,
            ..press
        },
        TermyMouseEvent {
            mods: 0x1000,
            ..press
        },
    ] {
        assert_eq!(encode_mouse(&bad, &sgr), Err(TERMY_ERR_INVALID));
    }
    let bad_modes = TermyInputModes {
        mouse_encoding: 5,
        ..sgr
    };
    assert_eq!(encode_mouse(&press, &bad_modes), Err(TERMY_ERR_INVALID));
    let mut len = 0;
    unsafe {
        assert_eq!(
            termy_encode_mouse(null(), &sgr, null_mut(), 0, &mut len),
            TERMY_ERR_NULL
        );
    }
}

#[test]
fn mouse_extensions() {
    let any = TermyInputModes {
        mouse: TERMY_MOUSE_MODE_ANY_EVENT,
        mouse_encoding: TERMY_MOUSE_ENCODING_SGR_PIXELS,
        ..TermyInputModes::default()
    };
    let motion = TermyMouseEvent {
        action: TERMY_MOUSE_MOTION,
        button: TERMY_MOUSE_BUTTON_NONE,
        mods: 0,
        col: 2,
        row: 1,
        has_pixel: true,
        pixel_x: 21,
        pixel_y: -3,
    };
    assert_eq!(encode_mouse(&motion, &any).unwrap(), b"\x1b[<35;21;-3M");
    let no_pixel = TermyMouseEvent {
        has_pixel: false,
        ..motion
    };
    let sized = TermyInputModes {
        cell_width: 10,
        cell_height: 20,
        ..any
    };
    assert_eq!(encode_mouse(&no_pixel, &sized).unwrap(), b"\x1b[<35;20;20M");
    let utf8 = TermyInputModes {
        mouse_encoding: TERMY_MOUSE_ENCODING_UTF8,
        ..any
    };
    let button10 = TermyMouseEvent {
        action: TERMY_MOUSE_PRESS,
        button: TERMY_MOUSE_BUTTON_10,
        col: 150,
        ..motion
    };
    assert_eq!(
        encode_mouse(&button10, &utf8).unwrap(),
        "\x1b[M\u{a2}\u{b7}\"".as_bytes()
    );

    let mut tracker = TermyMouseTracker::default();
    let (mut buf, mut len) = ([0u8; 32], 0);
    let mut tracked = |ev: &TermyMouseEvent, modes: &TermyInputModes| unsafe {
        assert_eq!(
            termy_encode_mouse_tracked(&mut tracker, ev, modes, buf.as_mut_ptr(), 32, &mut len),
            TERMY_OK
        );
        buf[..len].to_vec()
    };
    let sgr = TermyInputModes {
        mouse_encoding: TERMY_MOUSE_ENCODING_SGR,
        ..any
    };
    assert_eq!(tracked(&motion, &sgr), b"\x1b[<35;3;2M");
    assert_eq!(
        tracked(
            &TermyMouseEvent {
                pixel_x: 25,
                ..motion
            },
            &sgr
        ),
        b""
    );
    assert_eq!(
        tracked(
            &TermyMouseEvent {
                pixel_x: 25,
                ..motion
            },
            &any
        ),
        b"\x1b[<35;25;-3M"
    );
    assert_eq!(
        tracked(
            &TermyMouseEvent {
                pixel_x: 25,
                ..motion
            },
            &any
        ),
        b""
    );

    let alt = TermyInputModes {
        alt_screen: true,
        alternate_scroll: true,
        ..TermyInputModes::default()
    };
    unsafe {
        assert_eq!(
            termy_encode_scroll(-2, &alt, buf.as_mut_ptr(), 32, &mut len),
            TERMY_OK
        );
        assert_eq!(&buf[..len], b"\x1b[B\x1b[B");
        assert_eq!(
            termy_encode_scroll(1, &any, buf.as_mut_ptr(), 32, &mut len),
            TERMY_OK
        );
        assert_eq!(len, 0);
        assert_eq!(
            termy_encode_mouse_tracked(null_mut(), &motion, &any, buf.as_mut_ptr(), 32, &mut len),
            TERMY_ERR_NULL
        );
    }
}

#[test]
fn paste_focus_and_clipboard_reply() {
    let mut buf = [0u8; 64];
    let mut len = 0;
    let plain = TermyInputModes::default();
    let modes = TermyInputModes {
        bracketed_paste: true,
        focus_events: true,
        ..plain
    };
    unsafe {
        let text = "a\nb\x1b[201~";
        let rc = termy_encode_paste(
            text.as_ptr().cast(),
            text.len(),
            &modes,
            buf.as_mut_ptr(),
            64,
            &mut len,
        );
        assert_eq!(rc, TERMY_OK);
        assert_eq!(&buf[..len], b"\x1b[200~a\rb\x1b[201~");
        let rc = termy_encode_paste(c"\xff".as_ptr(), 1, &modes, buf.as_mut_ptr(), 64, &mut len);
        assert_eq!(rc, TERMY_ERR_INVALID);
        assert_eq!(
            termy_encode_paste(null(), 0, &plain, buf.as_mut_ptr(), 64, &mut len),
            TERMY_OK
        );
        assert_eq!(len, 0);
        assert_eq!(
            termy_encode_paste(null(), 2, &plain, buf.as_mut_ptr(), 64, &mut len),
            TERMY_ERR_NULL
        );

        assert_eq!(
            termy_encode_focus(true, &modes, buf.as_mut_ptr(), 64, &mut len),
            TERMY_OK
        );
        assert_eq!(&buf[..len], b"\x1b[I");
        assert_eq!(
            termy_encode_focus(false, &plain, buf.as_mut_ptr(), 64, &mut len),
            TERMY_OK
        );
        assert_eq!(len, 0);
        assert_eq!(
            termy_encode_focus(true, null(), buf.as_mut_ptr(), 64, &mut len),
            TERMY_ERR_NULL
        );

        let rc =
            termy_encode_clipboard_reply(b'c', b"hi".as_ptr(), 2, buf.as_mut_ptr(), 64, &mut len);
        assert_eq!(rc, TERMY_OK);
        assert_eq!(&buf[..len], b"\x1b]52;c;aGk=\x1b\\");
        let rc = termy_encode_clipboard_reply(b'c', null(), 2, buf.as_mut_ptr(), 64, &mut len);
        assert_eq!(rc, TERMY_ERR_NULL);
    }
}

#[test]
fn key_modes() {
    let k = |c: char, mods| key(TERMY_KEY_CHAR, c as u32, mods);
    let m = TermyInputModes::default();
    assert_eq!(encode_key(&k('a', TERMY_MOD_ALT), &m).unwrap(), b"\x1ba");
    let no_alt = TermyInputModes {
        alt_no_escape: true,
        ..m
    };
    assert_eq!(encode_key(&k('a', TERMY_MOD_ALT), &no_alt).unwrap(), b"a");
    let mok = TermyInputModes {
        modify_other_keys: 2,
        ..m
    };
    assert_eq!(
        encode_key(&k('a', TERMY_MOD_CTRL), &mok).unwrap(),
        b"\x1b[27;5;97~"
    );
    let csi_u = TermyInputModes {
        format_other_keys: true,
        ..mok
    };
    assert_eq!(
        encode_key(&k('a', TERMY_MOD_CTRL), &csi_u).unwrap(),
        b"\x1b[97;5u"
    );
    let app = TermyInputModes {
        app_escape: true,
        ..m
    };
    assert_eq!(
        encode_key(&key(TERMY_KEY_ESCAPE, 0, 0), &app).unwrap(),
        b"\x1bO["
    );
}

#[test]
fn mouse_highlight_tracking() {
    let t = termy_terminal_new(40, 10, 0);
    let s = b"\x1b[?1001h\x1b[1;5;3;1;11T";
    unsafe {
        assert_eq!(termy_terminal_feed(t, s.as_ptr(), s.len()), TERMY_OK);
        let (mut sx, mut sy, mut ex, mut ey) = (0, 0, 0, 0);
        assert_eq!(
            termy_terminal_mouse_highlight_range(t, &mut sx, &mut sy, &mut ex, &mut ey),
            TERMY_OK
        );
        assert_eq!((sx, sy, ex, ey), (4, 2, 4, 2));
        let release = TermyMouseEvent {
            action: TERMY_MOUSE_RELEASE,
            button: TERMY_MOUSE_BUTTON_LEFT,
            mods: 0,
            col: 4,
            row: 2,
            has_pixel: false,
            pixel_x: 0,
            pixel_y: 0,
        };
        assert!(termy_terminal_mouse_highlight(t, &release));
        let (mut buf, mut len) = ([0u8; 16], 0);
        assert_eq!(
            termy_terminal_read_output(t, buf.as_mut_ptr(), 16, &mut len),
            TERMY_OK
        );
        assert_eq!(&buf[..len], b"\x1b[t%#");
        assert!(!termy_terminal_mouse_highlight(t, &release));
        assert_eq!(
            termy_terminal_mouse_highlight_range(t, &mut sx, &mut sy, &mut ex, &mut ey),
            TERMY_ERR_NOT_FOUND
        );
        termy_terminal_free(t);
    }
}

#[test]
fn dec_locator() {
    let t = termy_terminal_new(40, 10, 0);
    let press = TermyMouseEvent {
        action: TERMY_MOUSE_PRESS,
        button: TERMY_MOUSE_BUTTON_LEFT,
        mods: 0,
        col: 4,
        row: 2,
        has_pixel: false,
        pixel_x: 0,
        pixel_y: 0,
    };
    unsafe {
        assert!(!termy_terminal_locator_event(t, &press));
        let s = b"\x1b[1'z\x1b[1'{";
        assert_eq!(termy_terminal_feed(t, s.as_ptr(), s.len()), TERMY_OK);
        assert!(termy_terminal_locator_event(t, &press));
        let (mut buf, mut len) = ([0u8; 32], 0);
        assert_eq!(
            termy_terminal_read_output(t, buf.as_mut_ptr(), 32, &mut len),
            TERMY_OK
        );
        assert_eq!(&buf[..len], b"\x1b[2;4;3;5;1&w");
        assert!(!termy_terminal_locator_event(std::ptr::null_mut(), &press));
        assert!(!termy_terminal_locator_event(t, std::ptr::null()));
        termy_terminal_free(t);
    }
}

#[test]
fn user_defined_keys() {
    let src = "[security]\nallow_udk = true\n";
    unsafe {
        let mut config = std::ptr::null_mut();
        assert_eq!(
            termy_config_parse(src.as_ptr().cast(), src.len(), &mut config),
            TERMY_OK
        );
        let t = termy_terminal_new_with_config(config, 20, 4);
        termy_config_free(config);
        let def = b"\x1bP|17/6869\x1b\\";
        assert_eq!(termy_terminal_feed(t, def.as_ptr(), def.len()), TERMY_OK);
        let mut ev = std::mem::zeroed::<TermyKeyEvent>();
        ev.key = TERMY_KEY_F1 + 5;
        ev.mods = TERMY_MOD_SHIFT;
        ev.action = TERMY_KEY_PRESS;
        let (mut buf, mut len) = ([0u8; 16], 0);
        assert_eq!(
            termy_terminal_encode_key(t, &ev, buf.as_mut_ptr(), 16, &mut len),
            TERMY_OK
        );
        assert_eq!(&buf[..len], b"hi");
        assert_eq!(termy_terminal_unlock_user_defined_keys(t, true), TERMY_OK);
        assert_eq!(
            termy_terminal_encode_key(t, &ev, buf.as_mut_ptr(), 16, &mut len),
            TERMY_OK
        );
        assert_eq!(&buf[..len], b"\x1b[17;2~");
        termy_terminal_free(t);
    }
}
