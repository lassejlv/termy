mod common;

#[test]
fn empty_repeat_work_and_quantifier_depth_are_bounded() {
    assert!(Query::regex("(){1000}{1000}{1000}", Case::Sensitive).is_err());
    assert!(Query::regex(&format!("x{}", "*".repeat(20000)), Case::Sensitive).is_err());
}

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
fn rows_by_absolute_line_survive_eviction() {
    let mut t = Terminal::new(TerminalOptions {
        cols: 10,
        rows: 2,
        scrollback_lines: 3,
        ..Default::default()
    });
    t.feed(b"zero\r\none\r\ntwo");
    let text = |t: &Terminal, line: u64| {
        t.line_row(line).map(|row| {
            row.cells()
                .iter()
                .filter_map(|c| c.char())
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
    };
    assert_eq!(text(&t, 0).as_deref(), Some("zero"));
    assert_eq!(text(&t, 2).as_deref(), Some("two"));
    assert_eq!(text(&t, 3), None);
    for i in 3..7 {
        t.feed(format!("\r\n{i}").as_bytes());
    }
    assert_eq!(t.lines(), 2..7);
    assert_eq!(text(&t, 1), None, "evicted");
    assert_eq!(text(&t, 2).as_deref(), Some("two"));
    assert_eq!(text(&t, 6).as_deref(), Some("6"));
    t.scroll_display(2);
    assert_eq!(
        text(&t, 4).as_deref(),
        Some("4"),
        "independent of the viewport"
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
    // Lines far past either end scroll to that end without overflowing.
    t.scroll_to_line(0);
    t.scroll_to_line((1 << 63) + 4);
    assert_eq!(t.display_offset(), 0);
    t.scroll_to_line(u64::MAX);
    assert_eq!(t.display_offset(), 0);
}

/// Every match, stepping with `search` from the previous one.
fn stepped(t: &Terminal, q: &Query, direction: Direction) -> Vec<Match> {
    std::iter::successors(t.search(q, None, direction), |m| {
        t.search(q, Some(m.start), direction)
    })
    .collect()
}

#[test]
fn capped_rank_and_visible_search_preserve_wrapped_matches() {
    let mut t = run(4, 2, &"abcd".repeat(90));
    while t.compact(100) {}
    for q in [
        query("abcdabcdabcdabcdabcd", Case::Sensitive),
        Query::regex("a.{18}d", Case::Sensitive).unwrap(),
    ] {
        let all = t.search_all(&q);
        assert!(all.len() > 10);
        assert_eq!(t.search_rank(&q, all[1], 3), (all.len() - 1, 3));
        assert_eq!(t.search_rank(&q, *all.last().unwrap(), 3), (1, 3));
        for offset in [0, 7, 45, 80] {
            t.scroll_display(offset - t.display_offset() as isize);
            let mut visible = Vec::new();
            let top = t.viewport_line(0);
            let expected: Vec<_> = all
                .iter()
                .copied()
                .filter(|m| m.end.line >= top && m.start.line < top + 2)
                .take(2)
                .collect();
            t.search_visible(&q, 2, &mut visible);
            assert_eq!(visible, expected);
            t.search_visible(&q, 0, &mut visible);
            assert!(visible.is_empty());
        }
    }
}

#[test]
fn folded_literals_include_the_kelvin_sign() {
    let t = run(10, 2, "kKK");
    assert_eq!(t.search_all(&query("k", Case::Insensitive)).len(), 3);
}

#[test]
fn stepping_through_a_long_wrapped_line_agrees_with_search_all() {
    let mut t = Terminal::new(TerminalOptions {
        cols: 7,
        rows: 3,
        scrollback_lines: 1000,
        ..Default::default()
    });
    // One logical line of ~100 rows: matches start on every row, cross row
    // ends, sit beside wide characters and clusters, and follow a newline.
    let text = "ab 中é ab\u{301}x 文ab a".repeat(30);
    t.feed(format!("{text}\r\n{text}").as_bytes());
    for needle in ["ab", "a", "b 中", "é a", "文ab", "ab\u{301}", "x 文"] {
        let q = query(needle, Case::Sensitive);
        let all = t.search_all(&q);
        assert!(all.len() > 10, "{needle:?}");
        assert_eq!(
            stepped(&t, &q, Direction::Forward),
            all,
            "{needle:?} forward"
        );
        let mut back = stepped(&t, &q, Direction::Backward);
        back.reverse();
        assert_eq!(back, all, "{needle:?} backward");
    }
}

#[test]
fn stepping_through_a_long_wrapped_line_costs_the_rows_passed() {
    // A minified file is one logical line through the whole scrollback. Walking
    // its matches one search at a time must not rescan the line for each one.
    let mut t = Terminal::new(TerminalOptions {
        cols: 80,
        rows: 10,
        scrollback_lines: 2000,
        ..Default::default()
    });
    t.feed("x=1;fü(x);".repeat(16_000).as_bytes());
    assert!(t.lines().end - t.lines().start > 1500);
    for needle in ["x=", "fü"] {
        let q = query(needle, Case::Sensitive);
        let all = t.search_all(&q);
        let step = || {
            let mut from = None;
            for _ in 0..1000 {
                from = t.search(&q, from, Direction::Forward).map(|m| m.start);
            }
            from
        };
        assert_eq!(step(), Some(all[999].start));
        // Best of five, so a busy machine doesn't decide it.
        let best = |f: &dyn Fn()| {
            (0..5)
                .map(|_| {
                    let start = std::time::Instant::now();
                    f();
                    start.elapsed()
                })
                .min()
                .unwrap()
        };
        let once = best(&|| {
            t.search_all(&q);
        });
        let stepped = best(&|| {
            step();
        });
        // Rescanning the line per call costs about 500 passes over it.
        assert!(
            stepped < once * 20,
            "{needle:?}: 1000 steps {stepped:?}, one full pass {once:?}"
        );
    }
}
