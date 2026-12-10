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
