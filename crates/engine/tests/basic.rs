use termy_engine::{Terminal, TerminalOptions};

fn term(cols: u16, rows: u16) -> Terminal {
    Terminal::new(TerminalOptions {
        cols,
        rows,
        scrollback_lines: 100,
        ..Default::default()
    })
}

#[test]
fn prints_wraps_and_scrolls() {
    let mut t = term(5, 3);
    t.feed(b"hello\r\nabcdefgh\r\nxy");
    assert_eq!(
        t.text(),
        "hello\nabcde\nfgh\nxy".split_once('\n').unwrap().1
    );
    assert_eq!(t.history_len(), 1);
    let c = t.cursor();
    assert_eq!((c.x, c.y), (2, 2));
}

#[test]
fn input_modes_follow_decset() {
    let mut t = term(10, 3);
    t.feed(b"\x1b[?1h\x1b[?2004h\x1b[?1002h\x1b[?1006h\x1b[?1004h\x1b=\x1b[>5u\x1b[?1049h");
    let m = t.input_modes();
    assert!(m.app_cursor && m.app_keypad && m.bracketed_paste && m.focus_events && m.alt_screen);
    assert_eq!(m.mouse, termy_engine::MouseMode::ButtonEvent);
    assert_eq!(m.mouse_encoding, termy_engine::MouseEncoding::Sgr);
    assert_eq!(m.kitty_flags, 0, "alt screen has its own kitty stack");
    t.feed(b"\x1b[?1049l\x1b[?1002l");
    let m = t.input_modes();
    assert_eq!(m.kitty_flags, 5);
    assert_eq!(m.mouse, termy_engine::MouseMode::None);
}
