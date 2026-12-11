//! Double-width and double-height lines (DECDWL, DECDHL, DECSWL).

mod common;

use common::*;
use termy_engine::{LineSize, Terminal};

fn sizes(t: &Terminal) -> Vec<LineSize> {
    (0..t.rows())
        .map(|y| t.viewport_row(y).line_size())
        .collect()
}

/// Size of the newest scrollback line.
fn last_history(t: &mut Terminal) -> LineSize {
    t.scroll_display(1);
    let size = t.viewport_row(0).line_size();
    t.scroll_display(-1);
    size
}

#[test]
fn escapes_set_the_cursor_row_size() {
    use LineSize::*;
    let t = run(10, 5, "\x1b#3\n\x1b#4\n\x1b#6\n\x1b#6\x1b#5");
    assert_eq!(
        sizes(&t),
        [
            DoubleHeightTop,
            DoubleHeightBottom,
            DoubleWidth,
            Single,
            Single
        ]
    );
}

#[test]
fn a_double_row_prints_and_wraps_at_half_width() {
    let t = run(10, 3, "\x1b#6abcdefgh");
    assert_eq!(t.text(), "abcde\nfgh");
    assert!(
        !t.viewport_row(0).wrapped(),
        "rewrapping must not join a double row"
    );
    assert_eq!(t.viewport_row(1).line_size(), LineSize::Single);
    let t = run(10, 3, "\x1b#6\x1b[?7labcdefgh");
    assert_eq!(t.text(), "abcdh");
    assert_eq!(pos(&t), (4, 0));
    let t = run(10, 3, "\x1b#6abcd\u{4e2d}x");
    assert_eq!(
        t.text(),
        "abcd\n\u{4e2d}x",
        "a wide character that does not fit wraps"
    );
}

#[test]
fn the_cursor_stays_in_the_left_half() {
    let mut t = run(10, 3, "\x1b#6\x1b[1;9H");
    assert_eq!(pos(&t), (4, 0));
    t.feed(b"\x1b[6n");
    assert_eq!(reply(&mut t), "\x1b[1;5R");
    t.feed(b"\x1b[1G\x1b[20C");
    assert_eq!(pos(&t), (4, 0));
    t.feed(b"\x1b[1G\t\t");
    assert_eq!(pos(&t), (4, 0));
    // Coming from a single row past the middle.
    t.feed(b"\x1b[2;9H\x1bM");
    assert_eq!(pos(&t), (4, 0));
    t.feed(b"\x1b[2;9H\x1b[A");
    assert_eq!(pos(&t), (4, 0));
    t.feed(b"\x1b[2;8H\x1b7\x1b[3;1H\x1b8");
    assert_eq!(pos(&t), (7, 1));
    t.feed(b"\x1b[1;1H\x1b8\x1b[1d");
    assert_eq!(pos(&t), (4, 0));
}

#[test]
fn a_double_row_hides_its_right_half_until_it_is_single_again() {
    let mut t = run(10, 2, "abcdefghij\x1b#6");
    assert_eq!(t.text(), "abcde");
    assert_eq!(t.viewport_row(0).cells().len(), 5);
    assert_eq!(
        pos(&t),
        (4, 0),
        "the pending wrap at the last column is gone"
    );
    t.feed(b"\x1b#3\x1b[1;2HX");
    assert_eq!(t.text(), "aXcde", "double to double keeps the text");
    t.feed(b"\x1b#5\x1b[1;7Hz");
    assert_eq!(t.text(), "aXcdefzhij");
    // A wide character across the middle goes.
    let t = run(10, 1, "abcd\u{4e2d}xyz\x1b#6\x1b#5");
    assert_eq!(t.text(), "abcd  xyz");
}

#[test]
fn insert_and_delete_stay_in_the_left_half() {
    let mut t = run(10, 1, "\x1b#6abcde\x1b[1G\x1b[@");
    assert_eq!(t.text(), " abcd");
    t.feed(b"\x1b[3P");
    assert_eq!(t.text(), "cd");
    t.feed(b"\x1b#5");
    assert_eq!(t.text(), "cd");
}

#[test]
fn erasing_whole_rows_makes_them_single() {
    use LineSize::*;
    let mut t = run(10, 4, "\x1b#6\n\x1b#6\n\x1b#6\n\x1b#6\x1b[2;3H");
    t.feed(b"\x1b[K");
    assert_eq!(sizes(&t)[1], DoubleWidth, "EL keeps the size");
    t.feed(b"\x1b[J");
    assert_eq!(sizes(&t), [DoubleWidth, DoubleWidth, Single, Single]);
    t.feed(b"\x1b[2J");
    assert_eq!(sizes(&t), [Single; 4]);
    t.feed(b"\x1b#6\x1b#8");
    assert_eq!(sizes(&t), [Single; 4], "DECALN");
}

#[test]
fn sizes_move_with_their_rows() {
    use LineSize::*;
    let mut t = run(10, 3, "\x1b#6top\r\n\x1b#3mid\r\n\x1b#4low\r\n");
    assert_eq!(sizes(&t), [DoubleHeightTop, DoubleHeightBottom, Single]);
    assert_eq!(last_history(&mut t), DoubleWidth, "kept in scrollback");
    t.feed(b"\x1b[1;1H\x1b[L");
    assert_eq!(sizes(&t), [Single, DoubleHeightTop, DoubleHeightBottom]);
    t.resize(14, 3);
    assert_eq!(
        sizes(&t),
        [Single, DoubleHeightTop, DoubleHeightBottom],
        "reflow"
    );
    assert_eq!(last_history(&mut t), DoubleWidth);
}

#[test]
fn a_size_change_damages_the_row() {
    let mut t = run(10, 3, "");
    t.clear_damage();
    t.feed(b"\x1b[2;1H\x1b#6");
    assert_eq!(t.damage().rows().collect::<Vec<_>>(), [1]);
}
