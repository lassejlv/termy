//! Clearing everything but the cursor's line (Cmd+K): the line moves to the top with the
//! cursor, a marked prompt stays whole, the alternate screen keeps its screen. And a smaller
//! scrollback (a tab put away) keeps the newest lines.

mod common;

use common::*;

fn text(t: &termy_engine::Terminal, y: u16) -> String {
    grid(t)[usize::from(y)].trim_end_matches('.').to_owned()
}

#[test]
fn the_cursor_line_moves_to_the_top_and_history_goes() {
    let lines: String = (0..30).map(|i| format!("line {i}\r\n")).collect();
    let mut t = run(20, 6, &format!("{lines}$ ls -la"));
    assert!(t.history_len() > 0);
    t.clear_keeping_cursor_line();
    assert_eq!(t.history_len(), 0);
    assert_eq!(text(&t, 0), "$ ls -la");
    assert!((1..6).all(|y| text(&t, y).is_empty()));
    assert_eq!(pos(&t), (8, 0));
}

#[test]
fn a_marked_prompt_stays_whole() {
    let mut t = run(
        20,
        6,
        "out 1\r\nout 2\r\n\x1b]133;A\x1b\\~/src\r\n$ \x1b]133;B\x1b\\git st",
    );
    t.clear_keeping_cursor_line();
    assert_eq!(text(&t, 0), "~/src");
    assert_eq!(text(&t, 1), "$ git st");
    assert_eq!(pos(&t), (8, 1));
}

#[test]
fn a_wrapped_cursor_line_stays_whole() {
    let mut t = run(10, 6, "a\r\nb\r\n0123456789abc");
    t.clear_keeping_cursor_line();
    assert_eq!(text(&t, 0), "0123456789");
    assert_eq!(text(&t, 1), "abc");
    assert_eq!(pos(&t), (3, 1));
}

#[test]
fn the_alternate_screen_keeps_its_screen() {
    let lines: String = (0..30).map(|i| format!("line {i}\r\n")).collect();
    let mut t = run(20, 6, &format!("{lines}\x1b[?1049h\x1b[3;1Hfull screen"));
    t.clear_keeping_cursor_line();
    assert_eq!(text(&t, 2), "full screen");
    assert_eq!(pos(&t), (11, 2));
    t.feed(b"\x1b[?1049l");
    assert_eq!(t.history_len(), 0, "the main screen's history went");
}

#[test]
fn a_smaller_scrollback_keeps_the_newest_lines_and_grows_again() {
    let lines: String = (0..100).map(|i| format!("line {i}\r\n")).collect();
    let mut t = run(20, 6, &lines);
    assert_eq!(t.history_len(), 95);
    t.scroll_display(3);
    t.set_scrollback_lines(10);
    assert_eq!(t.history_len(), 10);
    t.scroll_display(100);
    assert_eq!(t.display_offset(), 10);
    assert_eq!(text(&t, 0), "line 85", "the oldest lines go");
    t.scroll_display(-100);
    t.feed(b"more\r\n".repeat(5).as_slice());
    assert_eq!(t.history_len(), 10, "and stay gone");
    t.set_scrollback_lines(1000);
    t.feed(b"more\r\n".repeat(20).as_slice());
    assert_eq!(t.history_len(), 30);
}

#[test]
fn a_smaller_scrollback_keeps_packed_lines_too() {
    let lines: String = (0..800).map(|i| format!("line {i}\r\n")).collect();
    let mut t = run(20, 6, "");
    t.set_scrollback_lines(2000);
    t.feed(lines.as_bytes());
    t.compact(usize::MAX);
    t.set_scrollback_lines(600);
    assert_eq!(t.history_len(), 600);
    t.scroll_display(600);
    assert_eq!(text(&t, 0), "line 195");
    t.scroll_display(-300);
    assert_eq!(text(&t, 0), "line 495");
}
