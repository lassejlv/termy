//! Terminal, rendering and palette entry points, called the way C would call them.

use std::ffi::CStr;
use std::ptr::{null, null_mut};

use termy::*;

fn new(cols: u16, rows: u16) -> *mut TermyTerminal {
    let t = termy_terminal_new(cols, rows, 100);
    assert!(!t.is_null());
    t
}

fn feed(t: *mut TermyTerminal, s: &[u8]) {
    assert_eq!(
        unsafe { termy_terminal_feed(t, s.as_ptr(), s.len()) },
        TERMY_OK
    );
}

fn row(t: *const TermyTerminal, y: u16) -> Vec<TermyCell> {
    let mut r = TermyRow {
        cells: null(),
        len: 0,
        cols: 0,
        wrapped: false,
        line_size: TERMY_LINE_SINGLE,
    };
    assert_eq!(unsafe { termy_terminal_row(t, y, &mut r) }, TERMY_OK);
    assert!(r.len <= r.cols);
    unsafe { std::slice::from_raw_parts(r.cells, r.len as usize) }.to_vec()
}

fn style(t: *const TermyTerminal, id: u16) -> TermyStyle {
    let mut s = TermyStyle::default();
    assert_eq!(
        unsafe { termy_terminal_style(t, id.into(), &mut s) },
        TERMY_OK
    );
    s
}

fn text(t: *const TermyTerminal) -> String {
    let mut len = 0;
    let rc = unsafe { termy_terminal_text(t, null_mut(), 0, &mut len) };
    assert!(rc == TERMY_OK || rc == TERMY_ERR_BUFFER_TOO_SMALL);
    let mut buf = vec![0u8; len];
    assert_eq!(
        unsafe { termy_terminal_text(t, buf.as_mut_ptr(), buf.len(), &mut len) },
        TERMY_OK
    );
    String::from_utf8(buf).unwrap()
}

#[test]
fn version() {
    assert_eq!(termy_abi_version(), TERMY_ABI_VERSION);
    let v = unsafe { CStr::from_ptr(termy_version()) };
    assert_eq!(v.to_str().unwrap(), env!("CARGO_PKG_VERSION"));
}

#[test]
fn lifecycle_and_size() {
    assert!(termy_terminal_new(0, 24, 0).is_null());
    assert!(termy_terminal_new(80, 0, 0).is_null());
    let t = new(80, 24);
    unsafe {
        assert_eq!((termy_terminal_cols(t), termy_terminal_rows(t)), (80, 24));
        assert_eq!(termy_terminal_resize(t, 0, 10), TERMY_ERR_INVALID);
        assert_eq!(termy_terminal_resize(t, 40, 10), TERMY_OK);
        assert_eq!((termy_terminal_cols(t), termy_terminal_rows(t)), (40, 10));
        termy_terminal_free(t);
        termy_terminal_free(null_mut());
    }
}

#[test]
fn new_with_config_uses_theme_and_scrollback() {
    let src = "[scrollback]\nlines = 3\n[theme]\nforeground = \"#102030\"\n";
    let mut config = null_mut();
    unsafe {
        assert_eq!(
            termy_config_parse(src.as_ptr().cast(), src.len(), &mut config),
            TERMY_OK
        );
        let t = termy_terminal_new_with_config(config, 10, 2);
        termy_config_free(config);
        feed(t, b"1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7");
        assert_eq!(termy_terminal_history_len(t), 3);
        assert_eq!(
            style(t, 0).fg.rgb,
            TermyRgb {
                r: 0x10,
                g: 0x20,
                b: 0x30
            }
        );
        termy_terminal_free(t);
        let t = termy_terminal_new_with_config(null(), 10, 2);
        assert!(!t.is_null());
        assert!(termy_terminal_new_with_config(null(), 0, 2).is_null());
        termy_terminal_free(t);
    }
}

#[test]
fn null_handles_are_errors_not_crashes() {
    let mut len = 0;
    let mut cursor = TermyCursor::default();
    let mut modes = TermyInputModes::default();
    unsafe {
        assert_eq!(
            termy_terminal_feed(null_mut(), b"x".as_ptr(), 1),
            TERMY_ERR_NULL
        );
        assert_eq!(termy_terminal_resize(null_mut(), 1, 1), TERMY_ERR_NULL);
        assert_eq!(termy_terminal_cols(null()), 0);
        assert_eq!(termy_terminal_rows(null()), 0);
        assert_eq!(termy_terminal_cursor(null(), &mut cursor), TERMY_ERR_NULL);
        assert!(termy_terminal_title(null(), &mut len).is_null());
        assert_eq!(
            termy_terminal_read_output(null_mut(), null_mut(), 0, &mut len),
            TERMY_ERR_NULL
        );
        assert!(!termy_terminal_next_event(null_mut(), null_mut()));
        assert_eq!(
            termy_terminal_input_modes(null(), &mut modes),
            TERMY_ERR_NULL
        );
        assert!(!termy_terminal_is_alt_screen(null()));
        assert!(!termy_terminal_reverse_video(null()));
        assert!(!termy_terminal_synchronized_output(null()));
        assert_eq!(
            termy_terminal_text(null(), null_mut(), 0, &mut len),
            TERMY_ERR_NULL
        );
        assert_eq!(termy_terminal_scroll_display(null_mut(), 1), TERMY_ERR_NULL);
        assert_eq!(termy_terminal_display_offset(null()), 0);
        assert_eq!(termy_terminal_history_len(null()), 0);
        assert!(!termy_terminal_compact(null_mut(), 1));
        assert_eq!(termy_terminal_row(null(), 0, null_mut()), TERMY_ERR_NULL);
        assert_eq!(termy_terminal_style(null(), 0, null_mut()), TERMY_ERR_NULL);
        assert!(!termy_terminal_damage_all(null()));
        assert!(!termy_terminal_row_dirty(null(), 0));
        assert_eq!(termy_terminal_dirty_rows(null(), null_mut(), 0), 0);
        assert_eq!(termy_terminal_clear_damage(null_mut()), TERMY_ERR_NULL);
        assert_eq!(termy_terminal_palette(null(), null_mut()), TERMY_ERR_NULL);
        assert_eq!(
            termy_terminal_set_palette(null_mut(), null()),
            TERMY_ERR_NULL
        );

        let t = new(4, 2);
        assert_eq!(termy_terminal_feed(t, null(), 3), TERMY_ERR_NULL);
        assert_eq!(termy_terminal_feed(t, null(), 0), TERMY_OK);
        assert_eq!(termy_terminal_cursor(t, null_mut()), TERMY_ERR_NULL);
        assert!(termy_terminal_title(t, null_mut()).is_null());
        assert_eq!(termy_terminal_row(t, 0, null_mut()), TERMY_ERR_NULL);
        assert_eq!(
            termy_terminal_read_output(t, null_mut(), 0, null_mut()),
            TERMY_ERR_NULL
        );
        assert!(!termy_terminal_next_event(t, null_mut()));
        assert_eq!(termy_terminal_set_palette(t, null()), TERMY_ERR_NULL);
        let (mut p, mut l) = (null(), 0);
        let cell = TermyCell::default();
        assert_eq!(
            termy_terminal_grapheme(t, cell, null_mut(), &mut l),
            TERMY_ERR_NOT_FOUND
        );
        assert_eq!(
            termy_terminal_grapheme(null(), cell, &mut p, &mut l),
            TERMY_ERR_NULL
        );
        let (mut u, mut ul, mut i, mut il) = (null(), 0, null(), 0);
        assert_eq!(
            termy_terminal_hyperlink(null(), cell, &mut u, &mut ul, &mut i, &mut il),
            TERMY_ERR_NULL
        );
        termy_terminal_free(t);
    }
}

#[test]
fn rows_expose_packed_cells_and_resolved_styles() {
    let t = new(20, 3);
    feed(
        t,
        b"\x1b[1;31mred\x1b[0m \x1b[38;2;1;2;3;48;5;21mrgb\x1b[0m\r\n",
    );
    feed(t, "\u{4e2d}e\u{301}\x1b[4:3;58;2;9;8;7mx".as_bytes());
    let r0 = row(t, 0);
    assert_eq!(r0.len(), 7);
    assert_eq!(r0[0].content, 'r' as u32);
    assert_eq!(
        (r0[3].content, r0[3].style, r0[3].flags),
        (' ' as u32, 0, 0)
    );
    let red = style(t, r0[0].style);
    assert_eq!(red.attrs, TERMY_ATTR_BOLD);
    assert_eq!((red.fg.tag, red.fg.index), (TERMY_COLOR_INDEXED, 1));
    assert_eq!(
        red.fg.rgb,
        TermyRgb {
            r: 0xcd,
            g: 0,
            b: 0
        }
    );
    assert_eq!(red.bg.tag, TERMY_COLOR_DEFAULT);
    assert_eq!(red.bg.rgb, TermyRgb { r: 0, g: 0, b: 0 });
    assert_eq!(red.underline_color.rgb, red.fg.rgb);
    let rgb = style(t, r0[4].style);
    assert_eq!(rgb.fg.tag, TERMY_COLOR_RGB);
    assert_eq!(rgb.fg.rgb, TermyRgb { r: 1, g: 2, b: 3 });
    assert_eq!((rgb.bg.tag, rgb.bg.index), (TERMY_COLOR_INDEXED, 21));
    assert_eq!(rgb.bg.rgb, TermyRgb { r: 0, g: 0, b: 255 });

    let r1 = row(t, 1);
    assert_eq!(r1[0].content, 0x4e2d);
    assert_eq!(r1[0].flags, TERMY_CELL_WIDE);
    assert_eq!(r1[1].flags, TERMY_CELL_WIDE_SPACER);
    assert_eq!(r1[2].flags & TERMY_CELL_GRAPHEME, TERMY_CELL_GRAPHEME);
    let (mut p, mut l) = (null(), 0);
    unsafe {
        assert_eq!(termy_terminal_grapheme(t, r1[2], &mut p, &mut l), TERMY_OK);
        let s = std::slice::from_raw_parts(p.cast::<u8>(), l);
        assert_eq!(s, "e\u{301}".as_bytes());
        assert_eq!(
            termy_terminal_grapheme(t, r1[0], &mut p, &mut l),
            TERMY_ERR_NOT_FOUND
        );
        let stale = TermyCell {
            content: 9_999_999,
            ..r1[2]
        };
        assert_eq!(
            termy_terminal_grapheme(t, stale, &mut p, &mut l),
            TERMY_ERR_NOT_FOUND
        );
    }
    let curly = style(t, r1[3].style);
    assert_eq!(curly.underline, TERMY_UNDERLINE_CURLY);
    assert_eq!(curly.underline_color.tag, TERMY_COLOR_RGB);
    assert_eq!(curly.underline_color.rgb, TermyRgb { r: 9, g: 8, b: 7 });
    assert_eq!(
        style(t, 0xffff),
        style(t, 0),
        "unknown ids read as the default style"
    );

    assert!(row(t, 2).is_empty());
    let mut r = TermyRow {
        cells: null(),
        len: 0,
        cols: 0,
        wrapped: false,
        line_size: TERMY_LINE_SINGLE,
    };
    assert_eq!(
        unsafe { termy_terminal_row(t, 3, &mut r) },
        TERMY_ERR_INVALID
    );
    unsafe { termy_terminal_free(t) };
}

#[test]
fn wrapped_rows_and_hyperlinks() {
    let t = new(4, 3);
    feed(t, b"\x1b]8;id=a;https://x.dev\x1b\\abcdef\x1b]8;;\x1b\\");
    let mut r = TermyRow {
        cells: null(),
        len: 0,
        cols: 0,
        wrapped: false,
        line_size: TERMY_LINE_SINGLE,
    };
    unsafe {
        assert_eq!(termy_terminal_row(t, 0, &mut r), TERMY_OK);
        assert!(r.wrapped);
        let cell = *r.cells;
        assert_eq!(cell.flags & TERMY_CELL_HYPERLINK, TERMY_CELL_HYPERLINK);
        let (mut u, mut ul, mut i, mut il) = (null(), 0, null(), 0);
        assert_eq!(
            termy_terminal_hyperlink(t, cell, &mut u, &mut ul, &mut i, &mut il),
            TERMY_OK
        );
        assert_eq!(
            std::slice::from_raw_parts(u.cast::<u8>(), ul),
            b"https://x.dev"
        );
        assert_eq!(std::slice::from_raw_parts(i.cast::<u8>(), il), b"a");
        let plain = TermyCell::default();
        assert_eq!(
            termy_terminal_hyperlink(t, plain, &mut u, &mut ul, &mut i, &mut il),
            TERMY_ERR_NOT_FOUND
        );
        termy_terminal_free(t);
    }
}

#[test]
fn row_runs_coalesce_styles() {
    let t = new(12, 2);
    feed(t, "\x1b[31mab\x1b[0m \u{4e2d}e\u{301}\x1b[7mZ".as_bytes());
    let (mut n_runs, mut n_text) = (0, 0);
    unsafe {
        let rc =
            termy_terminal_row_runs(t, 0, null_mut(), 0, &mut n_runs, null_mut(), 0, &mut n_text);
        assert_eq!(rc, TERMY_ERR_BUFFER_TOO_SMALL);
        let mut runs = vec![TermyRun::default(); n_runs];
        let mut text = vec![0u8; n_text];
        let rc = termy_terminal_row_runs(
            t,
            0,
            runs.as_mut_ptr(),
            runs.len(),
            &mut n_runs,
            text.as_mut_ptr(),
            text.len(),
            &mut n_text,
        );
        assert_eq!(rc, TERMY_OK);
        let text = std::str::from_utf8(&text).unwrap();
        assert_eq!(text, "ab \u{4e2d}e\u{301}Z");
        let got: Vec<_> = runs
            .iter()
            .map(|r| {
                let s = &text[r.text_offset as usize..(r.text_offset + r.text_len) as usize];
                (r.col, r.width, s)
            })
            .collect();
        assert_eq!(
            got,
            [(0, 2, "ab"), (2, 4, " \u{4e2d}e\u{301}"), (6, 1, "Z")]
        );
        assert_eq!(runs[1].style, 0);
        assert_ne!(runs[0].style, runs[2].style);
        assert_eq!(
            termy_terminal_row_runs(t, 1, null_mut(), 0, &mut n_runs, null_mut(), 0, &mut n_text),
            TERMY_OK
        );
        assert_eq!((n_runs, n_text), (0, 0));
        assert_eq!(
            termy_terminal_row_runs(t, 2, null_mut(), 0, &mut n_runs, null_mut(), 0, &mut n_text),
            TERMY_ERR_INVALID
        );
        assert_eq!(
            termy_terminal_row_runs(t, 0, null_mut(), 0, null_mut(), null_mut(), 0, &mut n_text),
            TERMY_ERR_NULL
        );
        termy_terminal_free(t);
    }
}

#[test]
fn cursor_title_events_and_replies() {
    let t = new(10, 3);
    feed(
        t,
        b"ab\x1b[?25l\x1b[5 q\x1b]2;hello\x07\x07\x1b]52;c;aGk=\x07\x1b]52;p;?\x07",
    );
    feed(t, b"\x1b]7;file://host/tmp/a%20b\x07\x1b[6n\x1b[c");
    feed(t, b"\x1b]777;notify;Done;make finished\x07");
    let mut c = TermyCursor::default();
    let mut len = 0;
    unsafe {
        assert_eq!(termy_terminal_cursor(t, &mut c), TERMY_OK);
        assert_eq!(
            (c.x, c.y, c.visible, c.shape, c.blinking),
            (2, 0, false, TERMY_CURSOR_BAR, true)
        );
        let title = termy_terminal_title(t, &mut len);
        assert_eq!(
            std::slice::from_raw_parts(title.cast::<u8>(), len),
            b"hello"
        );

        let mut events = Vec::new();
        let mut ev = TermyEvent {
            kind: 0,
            selection: 0,
            cols: 0,
            rows: 0,
            data: null(),
            len: 0,
        };
        while termy_terminal_next_event(t, &mut ev) {
            let data = if ev.len == 0 {
                assert!(ev.data.is_null());
                Vec::new()
            } else {
                std::slice::from_raw_parts(ev.data, ev.len).to_vec()
            };
            events.push((ev.kind, ev.selection, data));
        }
        assert_eq!(
            events,
            [
                (TERMY_EVENT_TITLE, 0, b"hello".to_vec()),
                (TERMY_EVENT_BELL, 0, vec![]),
                (TERMY_EVENT_CLIPBOARD_STORE, b'c', b"hi".to_vec()),
                (TERMY_EVENT_CLIPBOARD_LOAD, b'p', vec![]),
                (TERMY_EVENT_CWD, 0, b"/tmp/a b".to_vec()),
                (TERMY_EVENT_NOTIFICATION, 0, b"Done\0make finished".to_vec()),
            ]
        );

        let mut out = Vec::new();
        let mut buf = [0u8; 3];
        loop {
            assert_eq!(
                termy_terminal_read_output(t, buf.as_mut_ptr(), buf.len(), &mut len),
                TERMY_OK
            );
            if len == 0 {
                break;
            }
            out.extend_from_slice(&buf[..len]);
        }
        assert!(out.starts_with(b"\x1b[1;3R\x1b[?"), "{out:?}");
        termy_terminal_free(t);
    }
}

#[test]
fn replies_read_in_small_pieces_stay_bounded() {
    let t = new(10, 3);
    let mut buf = [0u8; 4];
    let (mut len, mut total) = (0, 0);
    for _ in 0..50 {
        feed(t, &b"\x1b[6n".repeat(20_000));
        assert_eq!(
            unsafe { termy_terminal_read_output(t, buf.as_mut_ptr(), buf.len(), &mut len) },
            TERMY_OK
        );
        total += len;
    }
    loop {
        assert_eq!(
            unsafe { termy_terminal_read_output(t, buf.as_mut_ptr(), buf.len(), &mut len) },
            TERMY_OK
        );
        if len == 0 {
            break;
        }
        total += len;
    }
    // Each feed's 120 000 reply bytes wait in the engine (capped at 1 MiB) while the
    // reader drains its own copy, instead of piling up beside it.
    assert!(total < 3 << 20, "{total} reply bytes");
    unsafe { termy_terminal_free(t) };
}

#[test]
fn modes_damage_and_scrollback() {
    let t = new(5, 2);
    let mut m = TermyInputModes::default();
    unsafe {
        feed(
            t,
            b"\x1b[?1h\x1b[?2004h\x1b[?1002h\x1b[?1006h\x1b[>5u\x1b[?5h\x1b[?2026h",
        );
        assert_eq!(termy_terminal_input_modes(t, &mut m), TERMY_OK);
        assert!(m.app_cursor && m.bracketed_paste && !m.focus_events);
        assert_eq!(m.mouse, TERMY_MOUSE_MODE_BUTTON_EVENT);
        assert_eq!(m.mouse_encoding, TERMY_MOUSE_ENCODING_SGR);
        assert_eq!(m.kitty_flags, 5);
        assert!(termy_terminal_synchronized_output(t));
        assert!(termy_terminal_reverse_video(t));
        // The update is held until it ends.
        feed(t, b"\x1b[?1049h");
        assert!(!termy_terminal_is_alt_screen(t));
        feed(t, b"\x1b[?2026l");
        assert!(termy_terminal_is_alt_screen(t) && !termy_terminal_synchronized_output(t));
        feed(t, b"\x1b[?1049l");
        assert!(!termy_terminal_is_alt_screen(t));

        assert!(termy_terminal_damage_all(t));
        assert_eq!(termy_terminal_clear_damage(t), TERMY_OK);
        assert!(!termy_terminal_damage_all(t));
        assert_eq!(termy_terminal_dirty_rows(t, null_mut(), 0), 0);
        feed(t, b"\x1b[2;1Hx");
        assert!(!termy_terminal_row_dirty(t, 0));
        assert!(termy_terminal_row_dirty(t, 1));
        assert!(!termy_terminal_row_dirty(t, 7));
        let mut rows = [0u16; 4];
        assert_eq!(
            termy_terminal_dirty_rows(t, rows.as_mut_ptr(), rows.len()),
            1
        );
        assert_eq!(rows[0], 1);

        feed(t, b"\r\n1\r\n2\r\n3");
        assert_eq!(termy_terminal_history_len(t), 3);
        assert_eq!(termy_terminal_scroll_display(t, 100), TERMY_OK);
        assert_eq!(termy_terminal_display_offset(t), 3);
        assert_eq!(text(t), "\nx");
        assert_eq!(termy_terminal_scroll_display(t, -100), TERMY_OK);
        assert_eq!(termy_terminal_display_offset(t), 0);
        assert_eq!(text(t), "2\n3");
        termy_terminal_free(t);
    }
}

#[test]
fn compacted_scrollback_reads_the_same() {
    let t = termy_terminal_new(12, 3, 5000);
    let lines: String = (0..2000).map(|i| format!("line {i}\r\n")).collect();
    feed(t, lines.as_bytes());
    unsafe {
        assert!(termy_terminal_compact(t, 100));
        while termy_terminal_compact(t, 100) {}
        assert_eq!(termy_terminal_scroll_display(t, 2000), TERMY_OK);
        assert_eq!(text(t), "line 0\nline 1\nline 2");
        assert!(!termy_terminal_compact(t, 100));
        termy_terminal_free(t);
    }
}

#[test]
fn palette_round_trips_and_resets_to_the_set_palette() {
    let t = new(4, 1);
    let mut p = TermyPalette {
        colors: [TermyRgb::default(); 256],
        foreground: TermyRgb::default(),
        background: TermyRgb::default(),
        cursor: TermyRgb::default(),
        has_cursor: false,
    };
    unsafe {
        assert_eq!(termy_terminal_palette(t, &mut p), TERMY_OK);
        assert_eq!(
            p.colors[1],
            TermyRgb {
                r: 0xcd,
                g: 0,
                b: 0
            }
        );
        assert!(!p.has_cursor);
        p.colors[1] = TermyRgb { r: 1, g: 1, b: 1 };
        p.foreground = TermyRgb { r: 2, g: 2, b: 2 };
        p.cursor = TermyRgb { r: 3, g: 3, b: 3 };
        p.has_cursor = true;
        termy_terminal_clear_damage(t);
        assert_eq!(termy_terminal_set_palette(t, &p), TERMY_OK);
        assert!(termy_terminal_damage_all(t));
        feed(
            t,
            b"\x1b]4;1;rgb:ff/ff/ff\x07\x1b]10;#ffffff\x07\x1b]104\x07\x1b]110\x07",
        );
        let mut q = p;
        q.colors[1] = TermyRgb::default();
        assert_eq!(termy_terminal_palette(t, &mut q), TERMY_OK);
        assert_eq!(q.colors[1], TermyRgb { r: 1, g: 1, b: 1 });
        assert_eq!(q.foreground, TermyRgb { r: 2, g: 2, b: 2 });
        assert!(q.has_cursor && q.cursor == TermyRgb { r: 3, g: 3, b: 3 });
        feed(t, b"\x1b[31mx");
        let r = row(t, 0);
        assert_eq!(style(t, r[0].style).fg.rgb, TermyRgb { r: 1, g: 1, b: 1 });
        termy_terminal_free(t);
    }
}

#[test]
fn resize_requests_and_line_sizes() {
    let t = new(80, 3);
    feed(t, b"\x1b[?40h\x1b[?3h\x1b#6ab");
    let mut ev = TermyEvent {
        kind: 0,
        selection: 0,
        cols: 0,
        rows: 0,
        data: null(),
        len: 0,
    };
    let mut r = TermyRow {
        cells: null(),
        len: 0,
        cols: 0,
        wrapped: false,
        line_size: TERMY_LINE_SINGLE,
    };
    unsafe {
        assert!(termy_terminal_next_event(t, &mut ev));
        assert_eq!(
            (ev.kind, ev.cols, ev.rows, ev.len),
            (TERMY_EVENT_RESIZE_REQUEST, 132, 3, 0)
        );
        assert!(!termy_terminal_next_event(t, &mut ev));
        assert_eq!(termy_terminal_row(t, 0, &mut r), TERMY_OK);
        assert_eq!((r.cols, r.line_size), (132, TERMY_LINE_DOUBLE_WIDTH));
        termy_terminal_free(t);
    }
}

#[test]
fn sizes_past_4096_are_refused() {
    assert!(termy_terminal_new(4097, 2, 0).is_null());
    assert!(termy_terminal_new(2, 4097, 0).is_null());
    let t = new(4096, 2);
    unsafe {
        assert_eq!(termy_terminal_resize(t, 4097, 2), TERMY_ERR_INVALID);
        assert_eq!(termy_terminal_resize(t, 0, 2), TERMY_ERR_INVALID);
        assert_eq!(termy_terminal_resize(t, 3, 4096), TERMY_OK);
        assert_eq!((termy_terminal_cols(t), termy_terminal_rows(t)), (3, 4096));
        termy_terminal_free(t);
    }
}

#[test]
fn clipboard_policy_and_read_requests() {
    let t = new(10, 3);
    unsafe {
        let mut policy = TermyClipboardPolicy {
            read: 99,
            write: false,
        };
        assert_eq!(termy_terminal_clipboard_policy(t, &mut policy), TERMY_OK);
        assert_eq!(
            (policy.read, policy.write),
            (TERMY_CLIPBOARD_READ_ALLOW, true)
        );
        let bad = TermyClipboardPolicy {
            read: 7,
            write: true,
        };
        assert_eq!(
            termy_terminal_set_clipboard_policy(t, &bad),
            TERMY_ERR_INVALID
        );
        let ask = TermyClipboardPolicy {
            read: TERMY_CLIPBOARD_READ_ASK,
            write: false,
        };
        assert_eq!(termy_terminal_set_clipboard_policy(t, &ask), TERMY_OK);
        let mut selection = 0;
        assert!(!termy_terminal_pending_clipboard_read(t, &mut selection));
        assert_eq!(
            termy_terminal_answer_clipboard_read(t, false, null(), 0),
            TERMY_ERR_NOT_FOUND
        );

        feed(t, b"\x1b]52;c;aGk=\x07\x1b]52;p;?\x07");
        let mut ev = TermyEvent {
            kind: 0,
            selection: 0,
            cols: 0,
            rows: 0,
            data: null(),
            len: 0,
        };
        assert!(termy_terminal_next_event(t, &mut ev));
        assert_eq!(
            (ev.kind, ev.selection),
            (TERMY_EVENT_CLIPBOARD_READ_REQUEST, b'p')
        );
        assert!(
            !termy_terminal_next_event(t, &mut ev),
            "the write was denied"
        );
        assert!(termy_terminal_pending_clipboard_read(t, &mut selection));
        assert_eq!(selection, b'p');
        assert!(termy_terminal_pending_clipboard_read(t, null_mut()));
        let data = b"hi";
        assert_eq!(
            termy_terminal_answer_clipboard_read(t, true, data.as_ptr(), data.len()),
            TERMY_OK
        );
        assert!(!termy_terminal_pending_clipboard_read(t, &mut selection));
        let mut buf = [0u8; 64];
        let mut len = 0;
        assert_eq!(
            termy_terminal_read_output(t, buf.as_mut_ptr(), buf.len(), &mut len),
            TERMY_OK
        );
        assert_eq!(&buf[..len], b"\x1b]52;p;aGk=\x1b\\");
        termy_terminal_free(t);

        let mut config = null_mut();
        assert_eq!(termy_config_new_default(&mut config), TERMY_OK);
        assert_eq!(termy_config_clipboard(config, &mut policy), TERMY_OK);
        assert_eq!(
            (policy.read, policy.write),
            (TERMY_CLIPBOARD_READ_ASK, true)
        );
        termy_config_free(config);
    }
}

#[test]
fn cell_size_color_scheme_and_their_reports() {
    let t = new(80, 24);
    let read = |t| {
        let (mut buf, mut len) = ([0u8; 64], 0);
        assert_eq!(
            unsafe { termy_terminal_read_output(t, buf.as_mut_ptr(), buf.len(), &mut len) },
            TERMY_OK
        );
        String::from_utf8(buf[..len].to_vec()).unwrap()
    };
    unsafe {
        feed(t, b"\x1b[?2048h\x1b[?2031h");
        assert_eq!(read(t), "\x1b[48;24;80;0;0t");
        assert_eq!(termy_terminal_set_cell_pixel_size(t, 8, 16), TERMY_OK);
        assert_eq!(read(t), "\x1b[48;24;80;384;640t");
        assert_eq!(termy_terminal_color_scheme(t), TERMY_COLOR_SCHEME_DARK);
        assert_eq!(
            termy_terminal_set_color_scheme(t, TERMY_COLOR_SCHEME_LIGHT),
            TERMY_OK
        );
        assert_eq!(read(t), "\x1b[?997;2n");
        assert_eq!(termy_terminal_color_scheme(t), TERMY_COLOR_SCHEME_LIGHT);
        assert_eq!(termy_terminal_set_color_scheme(t, 7), TERMY_ERR_INVALID);
        assert_eq!(termy_terminal_color_scheme(null()), 0);
        assert_eq!(
            termy_terminal_set_cell_pixel_size(null_mut(), 1, 1),
            TERMY_ERR_NULL
        );
        termy_terminal_free(t);
    }
}

#[test]
fn colors_beyond_the_palette() {
    let t = new(10, 3);
    let mut c = TermyRgb::default();
    unsafe {
        assert_eq!(
            termy_terminal_color(t, TERMY_COLOR_SELECTION_BACKGROUND, &mut c),
            TERMY_ERR_NOT_FOUND
        );
        feed(t, b"\x1b]17;#102030\x07\x1b]5;4;#405060\x07");
        assert_eq!(
            termy_terminal_color(t, TERMY_COLOR_SELECTION_BACKGROUND, &mut c),
            TERMY_OK
        );
        assert_eq!((c.r, c.g, c.b), (0x10, 0x20, 0x30));
        assert_eq!(
            termy_terminal_color(t, TERMY_COLOR_SPECIAL_ITALIC, &mut c),
            TERMY_OK
        );
        assert_eq!((c.r, c.g, c.b), (0x40, 0x50, 0x60));
        assert_eq!(termy_terminal_color(t, 99, &mut c), TERMY_ERR_INVALID);
        assert_eq!(termy_terminal_color(null(), 1, &mut c), TERMY_ERR_NULL);
        termy_terminal_free(t);
    }
}

#[test]
fn special_color_modes_and_tab_color() {
    let t = new(10, 3);
    let mut c = TermyRgb::default();
    unsafe {
        assert_eq!(termy_terminal_special_color_modes(t), 0x1f);
        assert_eq!(termy_terminal_tab_color(t, &mut c), TERMY_ERR_NOT_FOUND);
        feed(t, b"\x1b]106;1;0\x07\x1b]6;1;bg;green;brightness;128\x07");
        assert_eq!(termy_terminal_special_color_modes(t), 0x1d);
        assert_eq!(termy_terminal_tab_color(t, &mut c), TERMY_OK);
        assert_eq!((c.r, c.g, c.b), (0, 128, 0));
        let mut ev = std::mem::zeroed::<TermyEvent>();
        assert!(termy_terminal_next_event(t, &mut ev));
        assert_eq!((ev.kind, ev.len), (TERMY_EVENT_TAB_COLOR, 0));
        assert_eq!(termy_terminal_special_color_modes(null()), 0x1f);
        assert_eq!(termy_terminal_tab_color(null(), &mut c), TERMY_ERR_NULL);
        termy_terminal_free(t);
    }
}
