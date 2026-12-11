mod common;

use common::*;
use termy_engine::{Point, SelectionMode, Terminal, TerminalOptions};

fn at(line: u64, col: u16) -> Point {
    Point { line, col }
}

fn select(t: &mut Terminal, from: Point, to: Point, mode: SelectionMode) -> String {
    t.select(from, mode);
    t.select_to(to);
    t.selection_text()
}

#[test]
fn selected_text_can_be_read_in_a_bounded_row_window() {
    let mut t = run(20, 3, "first line\r\nsecond line\r\nthird");
    select(&mut t, at(0, 6), at(2, 2), SelectionMode::Simple);
    assert_eq!(t.selection_text_in(0..2), "line\nsecond line");
    assert_eq!(t.selection_text_in(1..3), "second line\nthi");
    assert!(t.selection_text_in(3..10).is_empty());
    assert_eq!(t.selection_text(), "line\nsecond line\nthi");
}

#[test]
fn simple_selection_runs_from_cell_to_cell() {
    let mut t = run(20, 3, "first line\r\nsecond line\r\nthird");
    assert_eq!(
        select(&mut t, at(0, 6), at(1, 5), SelectionMode::Simple),
        "line\nsecond"
    );
    let sel = *t.selection().unwrap();
    assert_eq!(sel.range(), Some((at(0, 6), at(1, 5))));
    assert!(sel.contains(at(0, 6)) && sel.contains(at(0, 19)) && sel.contains(at(1, 0)));
    assert!(!sel.contains(at(0, 5)) && !sel.contains(at(1, 6)) && !sel.contains(at(2, 0)));
    assert_eq!(sel.columns(0, 20), Some((6, 20)));
    assert_eq!(sel.columns(1, 20), Some((0, 6)));
    assert_eq!(sel.columns(2, 20), None);
    // Dragged back over the anchor: the same cells, the other way.
    assert_eq!(
        select(&mut t, at(1, 5), at(0, 6), SelectionMode::Simple),
        "line\nsecond"
    );
    // A click that hasn't moved covers nothing.
    t.select(at(0, 2), SelectionMode::Simple);
    t.select_to(at(0, 2));
    assert_eq!(t.selection().unwrap().range(), None);
    assert_eq!(t.selection_text(), "");
    t.clear_selection();
    assert!(t.selection().is_none());
    t.select_to(at(0, 4));
    assert!(t.selection().is_none(), "extending nothing selects nothing");
}

#[test]
fn wide_characters_and_clusters_are_taken_whole() {
    let mut t = run(20, 2, "ab漢字cd e\u{301}👍🏽!");
    // a=0 b=1 漢=2-3 字=4-5 c=6 d=7 space=8 é=9 👍🏽=10-11 !=12
    assert_eq!(
        select(&mut t, at(0, 3), at(0, 4), SelectionMode::Simple),
        "漢字"
    );
    assert_eq!(t.selection().unwrap().range(), Some((at(0, 2), at(0, 5))));
    assert_eq!(
        select(&mut t, at(0, 9), at(0, 12), SelectionMode::Simple),
        "e\u{301}👍🏽!"
    );
}

#[test]
fn trailing_blanks_go_and_wrapped_rows_join() {
    let mut t = run(8, 4, "ab   \r\nhello wo\x1b[1mrld\x1b[0m\r\nend");
    // Row 1 "hello wo" wraps onto row 2 "rld".
    assert_eq!(
        select(&mut t, at(0, 0), at(3, 7), SelectionMode::Simple),
        "ab\nhello world\nend"
    );
    let mut t = run(4, 3, "abc 1234");
    assert_eq!(
        select(&mut t, at(0, 0), at(1, 3), SelectionMode::Simple),
        "abc 1234",
        "a blank at the wrap is text"
    );
    let mut t = run(4, 3, "abc漢");
    assert_eq!(
        select(&mut t, at(0, 0), at(1, 3), SelectionMode::Simple),
        "abc漢",
        "the blank a wide character leaves at the wrap is not"
    );
}

#[test]
fn word_selection_uses_the_separators() {
    let mut t = run(40, 2, "cargo build --release && (ok) x=1,y");
    let word = |t: &mut Terminal, col| select(t, at(0, col), at(0, col), SelectionMode::Word);
    assert_eq!(word(&mut t, 8), "build");
    assert_eq!(word(&mut t, 13), "--release");
    assert_eq!(word(&mut t, 26), "ok");
    assert_eq!(word(&mut t, 25), "(", "a separator selects itself");
    assert_eq!(word(&mut t, 5), "", "so does a blank");
    assert_eq!(word(&mut t, 30), "x=1");
    t.set_word_separators("=-,");
    assert_eq!(t.word_separators(), "=-,");
    assert_eq!(word(&mut t, 30), "x");
    assert_eq!(word(&mut t, 16), "release");
    assert_eq!(word(&mut t, 26), "(ok)");
    // Dragging from one word to another takes both whole.
    t.set_word_separators(termy_engine::DEFAULT_WORD_SEPARATORS);
    assert_eq!(
        select(&mut t, at(0, 8), at(0, 1), SelectionMode::Word),
        "cargo build"
    );
}

#[test]
fn a_double_click_takes_a_word_across_a_soft_wrap() {
    // "longword" wraps after "lon" at 8 columns; a wide character wrapped leaves a spacer.
    let mut t = run(8, 4, "say: lonGword ok\r\nxyzabcd漢字 z");
    let word = |t: &mut Terminal, p| select(t, p, p, SelectionMode::Word);
    assert_eq!(word(&mut t, at(0, 6)), "lonGword");
    assert_eq!(word(&mut t, at(1, 2)), "lonGword");
    assert_eq!(word(&mut t, at(2, 1)), "xyzabcd漢字");
    assert_eq!(
        word(&mut t, at(3, 3)),
        "xyzabcd漢字",
        "from the right half of 字"
    );
}

#[test]
fn a_triple_click_takes_the_logical_line() {
    let mut t = run(8, 5, "one\r\nhello wonderful world\r\nlast");
    for row in 1..=3 {
        assert_eq!(
            select(&mut t, at(row, 2), at(row, 2), SelectionMode::Line),
            "hello wonderful world"
        );
    }
    assert_eq!(
        select(&mut t, at(0, 1), at(1, 0), SelectionMode::Line),
        "one\nhello wonderful world"
    );
}

#[test]
fn block_selection_takes_the_same_columns_of_each_line() {
    let mut t = run(20, 4, "abcdef\r\nghij\r\nklmnopqr");
    assert_eq!(
        select(&mut t, at(2, 5), at(0, 2), SelectionMode::Block),
        "cdef\nij\nmnop"
    );
    let sel = *t.selection().unwrap();
    assert_eq!(sel.mode(), SelectionMode::Block);
    assert_eq!(sel.range(), Some((at(0, 2), at(2, 5))));
    assert!(sel.contains(at(1, 3)) && !sel.contains(at(1, 6)) && !sel.contains(at(1, 1)));
    assert_eq!(sel.columns(1, 20), Some((2, 6)));
}

#[test]
fn the_selection_keeps_its_text_through_scrolling_and_eviction() {
    let mut t = Terminal::new(TerminalOptions {
        cols: 10,
        rows: 3,
        scrollback_lines: 5,
        ..Default::default()
    });
    t.feed(b"zero\r\none\r\ntwo\r\nthree");
    assert_eq!(
        select(&mut t, at(1, 0), at(2, 2), SelectionMode::Simple),
        "one\ntwo"
    );
    t.scroll_display(1);
    for i in 0..4 {
        t.feed(format!("\r\nline {i}").as_bytes());
    }
    assert_eq!(t.lines(), 0..8);
    assert_eq!(t.selection_text(), "one\ntwo", "after scrolling");
    t.feed(b"\r\nmore");
    assert_eq!(t.lines(), 1..9);
    assert_eq!(
        t.selection_text(),
        "one\ntwo",
        "after the line before it left"
    );
    t.feed(b"\r\nmore");
    assert!(
        t.selection().is_none(),
        "its first line left the scrollback"
    );
    assert_eq!(t.selection_text(), "");
}

#[test]
fn a_width_change_ends_the_selection_and_a_height_change_keeps_it() {
    let mut t = run(10, 4, "alpha\r\nbeta\r\ngamma");
    assert_eq!(
        select(&mut t, at(1, 0), at(2, 4), SelectionMode::Simple),
        "beta\ngamma"
    );
    t.resize(10, 2);
    assert_eq!(
        t.selection_text(),
        "beta\ngamma",
        "rows only move to scrollback"
    );
    t.resize(10, 6);
    assert_eq!(t.selection_text(), "beta\ngamma");
    t.resize(4, 6);
    assert!(
        t.selection().is_none(),
        "reflow renumbers lines, so a width change ends it"
    );
}

#[test]
fn switching_screens_and_reset_end_the_selection() {
    let mut t = run(10, 3, "text");
    t.select(at(0, 0), SelectionMode::Line);
    t.feed(b"\x1b[?1049h");
    assert!(t.selection().is_none());
    t.select(at(0, 0), SelectionMode::Line);
    t.feed(b"\x1b[?1049l");
    assert!(t.selection().is_none());
    t.set_word_separators(":");
    t.select(at(0, 0), SelectionMode::Line);
    t.feed(b"\x1bc");
    assert!(t.selection().is_none());
    assert_eq!(
        t.word_separators(),
        ":",
        "RIS keeps the configured separators"
    );
}

#[test]
fn selecting_anywhere_never_panics() {
    let mut t = Terminal::new(TerminalOptions {
        cols: 7,
        rows: 4,
        scrollback_lines: 3,
        ..Default::default()
    });
    t.feed("a漢b\u{301}字👍🏽 x,y\r\n\x1b#6wide\r\n漢字漢字漢字".as_bytes());
    let lines = t.lines();
    let modes = [
        SelectionMode::Simple,
        SelectionMode::Word,
        SelectionMode::Line,
        SelectionMode::Block,
    ];
    for mode in modes {
        for line in lines.start.saturating_sub(1)..lines.end + 1 {
            for col in [0, 1, 3, 6, 9] {
                t.select(at(line, col), mode);
                for to in [at(lines.start, 0), at(line + 1, 5), at(lines.end + 2, 0)] {
                    t.select_to(to);
                    let text = t.selection_text();
                    let sel = t.selection().copied();
                    if let Some(sel) = sel {
                        let _ = sel.contains(at(line, col));
                        let _ = sel.columns(line, t.cols());
                    }
                    assert!(text.len() < 200);
                }
            }
        }
    }
}

#[test]
fn points_past_the_lines_select_up_to_the_first_or_last_line() {
    let mut t = run(10, 3, "one\r\ntwo\r\nthree");
    assert_eq!(
        select(&mut t, at(1, 0), at(u64::MAX, 9), SelectionMode::Simple),
        "two\nthree"
    );
    assert_eq!(t.selection().unwrap().range(), Some((at(1, 0), at(2, 9))));
    assert_eq!(
        select(&mut t, at(u64::MAX, 0), at(0, 0), SelectionMode::Block),
        "o\nt\nt"
    );
}
