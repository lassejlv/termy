mod common;

use common::*;
use termy_engine::{Case, Direction, Match, Point, Query, Terminal, TerminalOptions};

fn query(text: &str, case: Case) -> Query {
    Query::new(text, case).unwrap()
}

fn at(line: u64, col: u16) -> Point {
    Point { line, col }
}

fn found(t: &Terminal, text: &str, case: Case) -> Vec<(u64, u16, u64, u16)> {
    t.search_all(&query(text, case))
        .iter()
        .map(|m| (m.start.line, m.start.col, m.end.line, m.end.col))
        .collect()
}

#[test]
fn finds_every_occurrence_in_screen_order() {
    let t = run(20, 4, "foo bar foo\r\nbarfoo\r\nfo o");
    assert_eq!(
        found(&t, "foo", Case::Sensitive),
        [(0, 0, 0, 2), (0, 8, 0, 10), (1, 3, 1, 5)]
    );
    assert_eq!(found(&t, "o o", Case::Sensitive), [(2, 1, 2, 3)]);
    assert!(Query::new("", Case::Sensitive).is_none());
}

#[test]
fn case_modes() {
    let t = run(30, 2, "Error error ERROR\r\nÉcole école");
    assert_eq!(found(&t, "error", Case::Sensitive).len(), 1);
    assert_eq!(found(&t, "error", Case::Insensitive).len(), 3);
    assert_eq!(found(&t, "error", Case::Smart).len(), 3);
    assert_eq!(found(&t, "Error", Case::Smart).len(), 1);
    assert_eq!(found(&t, "école", Case::Smart).len(), 2);
    assert_eq!(found(&t, "École", Case::Smart).len(), 1);
}

#[test]
fn soft_wrapped_rows_are_one_line() {
    // "hello world" wraps after "hello wo" at 8 columns.
    let t = run(8, 3, "hello world\r\nworld");
    assert_eq!(
        found(&t, "world", Case::Sensitive),
        [(0, 6, 1, 2), (2, 0, 2, 4)]
    );
    // A hard line break does not join lines.
    let t = run(8, 3, "hello wo\r\nrld");
    assert!(found(&t, "world", Case::Sensitive).is_empty());
}

#[test]
fn wide_characters_and_clusters_match_whole_cells() {
    let t = run(20, 2, "a中文b e\u{301}x é");
    // Columns: a=0, 中=1-2, 文=3-4, b=5, space=6, e+U+0301=7, x=8, space=9, é=10.
    assert_eq!(found(&t, "中文b", Case::Sensitive), [(0, 1, 0, 5)]);
    assert_eq!(found(&t, "a中", Case::Sensitive), [(0, 0, 0, 1)]);
    assert_eq!(found(&t, "e\u{301}x", Case::Sensitive), [(0, 7, 0, 8)]);
    // A cluster is matched whole: its base alone does not match.
    assert!(found(&t, "ex", Case::Sensitive).is_empty());
    assert_eq!(found(&t, "é", Case::Sensitive), [(0, 10, 0, 10)]);
    // ASCII text does not match across a wide character.
    assert!(found(&t, "ab", Case::Sensitive).is_empty());
}

#[test]
fn wide_character_wrapped_to_the_next_row() {
    // At 4 columns "abc" leaves one column, too narrow for 中: it wraps.
    let t = run(4, 3, "abc中d");
    assert_eq!(found(&t, "c中d", Case::Sensitive), [(0, 2, 1, 2)]);
}

#[test]
fn blanks_inside_a_row_are_spaces() {
    let t = run(20, 2, "a\x1b[5Gb");
    assert_eq!(found(&t, "a   b", Case::Sensitive), [(0, 0, 0, 4)]);
}

#[test]
fn next_and_previous_from_a_position() {
    let t = run(20, 4, "x1 x2\r\nx3\r\n\r\nx4");
    let q = query("x", Case::Sensitive);
    let starts: Vec<Point> = std::iter::successors(t.search(&q, None, Direction::Forward), |m| {
        t.search(&q, Some(m.start), Direction::Forward)
    })
    .map(|m| m.start)
    .collect();
    assert_eq!(starts, [at(0, 0), at(0, 3), at(1, 0), at(3, 0)]);
    let back: Vec<Point> = std::iter::successors(t.search(&q, None, Direction::Backward), |m| {
        t.search(&q, Some(m.start), Direction::Backward)
    })
    .map(|m| m.start)
    .collect();
    assert_eq!(back, [at(3, 0), at(1, 0), at(0, 3), at(0, 0)]);
    assert_eq!(t.search(&q, Some(at(3, 0)), Direction::Forward), None);
}

#[test]
fn positions_survive_scrolling_and_eviction() {
    let mut t = Terminal::new(TerminalOptions {
        cols: 10,
        rows: 3,
        scrollback_lines: 5,
        ..Default::default()
    });
    t.feed(b"zero\r\nneedle\r\ntwo");
    let m: Match = t
        .search(&query("needle", Case::Sensitive), None, Direction::Forward)
        .unwrap();
    assert_eq!(m.start, at(1, 0));
    for i in 0..4 {
        t.feed(format!("\r\nline {i}").as_bytes());
    }
    // Scrolled into history: same line number.
    assert_eq!(
        t.search_all(&query("needle", Case::Sensitive))[0].start,
        at(1, 0)
    );
    for i in 4..20 {
        t.feed(format!("\r\nline {i}").as_bytes());
    }
    // Evicted: the numbers of the lines that remain did not shift.
    assert!(t.search_all(&query("needle", Case::Sensitive)).is_empty());
    let lines = t.lines();
    assert_eq!(lines.end - lines.start, 8);
    assert_eq!(
        t.search_all(&query("line 19", Case::Sensitive))[0].start,
        at(lines.end - 1, 0)
    );
    assert_eq!(
        t.search_all(&query("line 15", Case::Sensitive))[0]
            .start
            .line,
        lines.end - 5
    );
}

#[test]
fn viewport_mapping_and_scrolling_to_a_line() {
    let mut t = run(10, 3, "a\r\nb\r\nc\r\nd\r\ne");
    assert_eq!(t.lines(), 0..5);
    assert_eq!(t.viewport_line(0), 2);
    assert_eq!(t.line_viewport_row(4), Some(2));
    assert_eq!(t.line_viewport_row(0), None);
    t.scroll_to_line(0);
    assert_eq!(t.display_offset(), 2);
    assert_eq!(t.line_viewport_row(0), Some(0));
    t.scroll_to_line(4);
    assert_eq!(t.display_offset(), 0);
}
