//! Regex search: a conformance table against Rust's `regex` crate for the supported syntax
//! (generated with it, outside the repository), the terminal-specific rules (cells, soft
//! wraps, case), errors, and bounds on hostile patterns.

mod common;

use std::time::{Duration, Instant};

use common::*;
use termy_engine::{Case, CellFlags, Direction, Match, Point, Query, Terminal, TerminalOptions};

/// Matches of `pattern` in a one-line terminal showing `text`, as code point index ranges.
fn matches(pattern: &str, case: Case, text: &str) -> Vec<(usize, usize)> {
    let t = run(120, 2, text);
    let q = Query::regex(pattern, case).unwrap_or_else(|e| panic!("{pattern:?}: {e}"));
    let row = t.viewport_row(0);
    let index = |col: u16| {
        (0..col)
            .filter(|&x| {
                !row.cell(x)
                    .flags()
                    .intersects(CellFlags::WIDE_SPACER.union(CellFlags::WRAP_SPACER))
            })
            .count()
    };
    t.search_all(&q)
        .iter()
        .map(|m| {
            assert_eq!((m.start.line, m.end.line), (0, 0));
            (index(m.start.col), index(m.end.col) + 1)
        })
        .collect()
}

/// Pattern, case, text and the matches the `regex` crate finds (non-empty ones, as code
/// point ranges).
type Conformance = (&'static str, Case, &'static str, &'static [(usize, usize)]);

const TABLE: &[Conformance] = &[
    (
        r#"error"#,
        Case::Sensitive,
        "an error and another error",
        &[(3, 8), (21, 26)],
    ),
    (
        r#"err(or)?"#,
        Case::Sensitive,
        "error err errand",
        &[(0, 5), (6, 9), (10, 13)],
    ),
    (
        r#"e.r"#,
        Case::Sensitive,
        "ear err e r eXr",
        &[(0, 3), (4, 7), (8, 11), (12, 15)],
    ),
    (
        r#"a.c"#,
        Case::Sensitive,
        "abc a c a c axxc",
        &[(0, 3), (4, 7), (8, 11)],
    ),
    (
        r#"[a-c]+"#,
        Case::Sensitive,
        "xxabcabcyy cab",
        &[(2, 8), (11, 14)],
    ),
    (
        r#"[^a-c ]+"#,
        Case::Sensitive,
        "abc def ghi",
        &[(4, 7), (8, 11)],
    ),
    (
        r#"[a-zA-Z_][a-zA-Z0-9_]*"#,
        Case::Sensitive,
        "fn main_1() { let x2 = 3; }",
        &[(0, 2), (3, 9), (14, 17), (18, 20)],
    ),
    (
        r#"\d+"#,
        Case::Sensitive,
        "port 8080 and 443, 7",
        &[(5, 9), (14, 17), (19, 20)],
    ),
    (
        r#"\d{3}-\d{4}"#,
        Case::Sensitive,
        "call 555-1234 or 55-12345",
        &[(5, 13)],
    ),
    (
        r#"\w+"#,
        Case::Sensitive,
        "h\u{e9}llo w\u{f6}rld_1 a-b",
        &[(0, 5), (6, 13), (14, 15), (16, 17)],
    ),
    (
        r#"\W+"#,
        Case::Sensitive,
        "h\u{e9}llo, w\u{f6}rld! a-b",
        &[(5, 7), (12, 14), (15, 16)],
    ),
    (
        r#"\s+"#,
        Case::Sensitive,
        "a  b c   d",
        &[(1, 3), (4, 5), (6, 9)],
    ),
    (
        r#"\S+"#,
        Case::Sensitive,
        "a  b c   d",
        &[(0, 1), (3, 4), (5, 6), (9, 10)],
    ),
    (
        r#"\bcat\b"#,
        Case::Sensitive,
        "cat concat cat's bobcat cat",
        &[(0, 3), (11, 14), (24, 27)],
    ),
    (
        r#"\Bcat"#,
        Case::Sensitive,
        "cat concat bobcat",
        &[(7, 10), (14, 17)],
    ),
    (
        r#"\<foo"#,
        Case::Sensitive,
        "foo xfoo foo_bar",
        &[(0, 3), (9, 12)],
    ),
    (
        r#"foo\>"#,
        Case::Sensitive,
        "foo foox foo-bar",
        &[(0, 3), (9, 12)],
    ),
    (r#"^\w+"#, Case::Sensitive, "start of line", &[(0, 5)]),
    (r#"\w+$"#, Case::Sensitive, "end of line", &[(7, 11)]),
    (r#"^$"#, Case::Sensitive, "", &[]),
    (r#"^abc$"#, Case::Sensitive, "abc", &[(0, 3)]),
    (r#"^abc$"#, Case::Sensitive, "abcd", &[]),
    (
        r#"a|b|c"#,
        Case::Sensitive,
        "xaybzc",
        &[(1, 2), (3, 4), (5, 6)],
    ),
    (
        r#"cat|category"#,
        Case::Sensitive,
        "category cat",
        &[(0, 3), (9, 12)],
    ),
    (
        r#"(cat|category)s?"#,
        Case::Sensitive,
        "categorys cats",
        &[(0, 3), (10, 14)],
    ),
    (r#"a*"#, Case::Sensitive, "baaab", &[(1, 4)]),
    (r#"a+?"#, Case::Sensitive, "aaa", &[(0, 1), (1, 2), (2, 3)]),
    (
        r#"a*?b"#,
        Case::Sensitive,
        "aaab ab b",
        &[(0, 4), (5, 7), (8, 9)],
    ),
    (r#"a{2}"#, Case::Sensitive, "aaaaa", &[(0, 2), (2, 4)]),
    (r#"a{2,3}"#, Case::Sensitive, "aaaaaaa", &[(0, 3), (3, 6)]),
    (
        r#"a{2,}"#,
        Case::Sensitive,
        "a aa aaaaa",
        &[(2, 4), (5, 10)],
    ),
    (r#"a{2,3}?"#, Case::Sensitive, "aaaaa", &[(0, 2), (2, 4)]),
    (
        r#"(ab)+"#,
        Case::Sensitive,
        "ababab abab",
        &[(0, 6), (7, 11)],
    ),
    (
        r#"(?:ab|cd)+"#,
        Case::Sensitive,
        "abcdab xcd",
        &[(0, 6), (8, 10)],
    ),
    (r#"(a|ab)(c|bcd)"#, Case::Sensitive, "abcd", &[(0, 4)]),
    (
        r#"(a+)(b+)?"#,
        Case::Sensitive,
        "aaabbb aaa",
        &[(0, 6), (7, 10)],
    ),
    (r#"x*y*z*"#, Case::Sensitive, "xyzzy", &[(0, 4), (4, 5)]),
    (
        r#"colou?r"#,
        Case::Sensitive,
        "color colour colouur",
        &[(0, 5), (6, 12)],
    ),
    (
        r#"https?://[^ ]+"#,
        Case::Sensitive,
        "see https://example.com/a?b=c and http://x.y",
        &[(4, 29), (34, 44)],
    ),
    (
        r#"[0-9a-f]{6,}"#,
        Case::Sensitive,
        "sha 1a2b3c4d5e and abcdef0 zzz",
        &[(4, 14), (19, 26)],
    ),
    (
        r#"\.rs\b"#,
        Case::Sensitive,
        "main.rs lib.rsx mod.rs",
        &[(4, 7), (19, 22)],
    ),
    (
        r#"\[\w+\]"#,
        Case::Sensitive,
        "[info] [warn] [x-y]",
        &[(0, 6), (7, 13)],
    ),
    (r#"\(\)"#, Case::Sensitive, "fn x() {}", &[(4, 6)]),
    (r#"[\[\]]"#, Case::Sensitive, "a[b]c", &[(1, 2), (3, 4)]),
    (r#"[]a]+"#, Case::Sensitive, "]a] b", &[(0, 3)]),
    (r#"[a-]+"#, Case::Sensitive, "a-a -b", &[(0, 3), (4, 5)]),
    (r#"[-a]+"#, Case::Sensitive, "-a- c", &[(0, 3)]),
    (r#"[^]a]+"#, Case::Sensitive, "]]xyz]a", &[(2, 5)]),
    (r#"\x41\x{42}\u{43}"#, Case::Sensitive, "ABC abc", &[(0, 3)]),
    (
        r#"[[:digit:]]+"#,
        Case::Sensitive,
        "a1b22c333",
        &[(1, 2), (3, 5), (6, 9)],
    ),
    (
        r#"[[:alpha:]]+"#,
        Case::Sensitive,
        "ab1cd2",
        &[(0, 2), (3, 5)],
    ),
    (
        r#"[[:^alpha:]]+"#,
        Case::Sensitive,
        "ab12cd-",
        &[(2, 4), (6, 7)],
    ),
    (
        r#"[[:upper:]][[:lower:]]+"#,
        Case::Sensitive,
        "Hello World hELLO",
        &[(0, 5), (6, 11)],
    ),
    (
        r#"[[:punct:]]+"#,
        Case::Sensitive,
        "a,b;c!?d",
        &[(1, 2), (3, 4), (5, 7)],
    ),
    (
        r#"(?i)hello"#,
        Case::Sensitive,
        "Hello HELLO hello hElLo",
        &[(0, 5), (6, 11), (12, 17), (18, 23)],
    ),
    (
        r#"(?i:a)b"#,
        Case::Sensitive,
        "ab Ab aB AB",
        &[(0, 2), (3, 5)],
    ),
    (
        r#"a(?i)b|c"#,
        Case::Sensitive,
        "ab aB C c",
        &[(0, 2), (3, 5), (6, 7), (8, 9)],
    ),
    (
        r#"(?i)é"#,
        Case::Sensitive,
        "\u{e9} \u{c9} e",
        &[(0, 1), (2, 3)],
    ),
    (
        r#"(?i)[a-c]+"#,
        Case::Sensitive,
        "ABC abc xYz",
        &[(0, 3), (4, 7)],
    ),
    (r#"(?i)[^a]"#, Case::Sensitive, "aAb", &[(2, 3)]),
    (
        r#"hello"#,
        Case::Insensitive,
        "Hello HELLO hello",
        &[(0, 5), (6, 11), (12, 17)],
    ),
    (r#"[A-C]+"#, Case::Insensitive, "abc ABC", &[(0, 3), (4, 7)]),
    (r#"(?-i)A"#, Case::Insensitive, "A a", &[(0, 1)]),
    (r#"é+"#, Case::Insensitive, "\u{c9}\u{e9}\u{c9}", &[(0, 3)]),
    (
        r#"straße"#,
        Case::Insensitive,
        "STRASSE stra\u{df}e STRA\u{df}E",
        &[(8, 14), (15, 21)],
    ),
    (
        r#".+"#,
        Case::Sensitive,
        "h\u{e9}llo \u{4e16}\u{754c} ok",
        &[(0, 11)],
    ),
    (r#".."#, Case::Sensitive, "a\u{e9}", &[(0, 2)]),
    (r#"^."#, Case::Sensitive, "xyz", &[(0, 1)]),
    (r#".$"#, Case::Sensitive, "xyz", &[(2, 3)]),
    (
        r#"\bé\w*"#,
        Case::Sensitive,
        "\u{e9}a \u{e9}t\u{e9} e",
        &[(0, 2), (3, 6)],
    ),
    (r#"(?:a?)*b"#, Case::Sensitive, "aab b", &[(0, 3), (4, 5)]),
    (r#"(a*)*b"#, Case::Sensitive, "aaab", &[(0, 4)]),
    (r#"(a|)+b"#, Case::Sensitive, "aab", &[(0, 3)]),
    (r#"(|a)+b"#, Case::Sensitive, "aab", &[(0, 3)]),
    (r#"(?:)+"#, Case::Sensitive, "abc", &[]),
    (r#"(?:a*?)+?b"#, Case::Sensitive, "aab", &[(0, 3)]),
    (r#"a**"#, Case::Sensitive, "aaa", &[(0, 3)]),
    (r#"a{2}{2}"#, Case::Sensitive, "aaaaa", &[(0, 4)]),
    (r#"(?P<name>ab)c"#, Case::Sensitive, "abc", &[(0, 3)]),
    (r#"(?<n>x)+"#, Case::Sensitive, "xxx", &[(0, 3)]),
    (
        r#"\$\d+(\.\d\d)?"#,
        Case::Sensitive,
        "$5 $12.50 $3.1",
        &[(0, 2), (3, 9), (10, 12)],
    ),
    (
        r#"[^\s]+@[^\s]+\.\w+"#,
        Case::Sensitive,
        "mail bob@example.com now",
        &[(5, 20)],
    ),
    (
        r#"\b\w{4}\b"#,
        Case::Sensitive,
        "the quick brown fox jumps over",
        &[(26, 30)],
    ),
    (
        r#"(\w+)\s+\w+"#,
        Case::Sensitive,
        "one two three four",
        &[(0, 7), (8, 18)],
    ),
    (
        r#"\d+(ms|s)\b"#,
        Case::Sensitive,
        "took 15ms then 2s and 3sec",
        &[(5, 9), (15, 17)],
    ),
    (
        r#"(?i)ERROR|warn(ing)?"#,
        Case::Sensitive,
        "Error: warning WARN errors",
        &[(0, 5), (7, 14), (15, 19), (20, 25)],
    ),
    (
        r#"TODO|FIXME"#,
        Case::Sensitive,
        "// TODO fix FIXME later",
        &[(3, 7), (12, 17)],
    ),
    (r#"\s$"#, Case::Sensitive, "trailing ", &[(8, 9)]),
    (r#"^\s+"#, Case::Sensitive, "   indented", &[(0, 3)]),
    (r#"a\.b"#, Case::Sensitive, "a.b axb", &[(0, 3)]),
    (r#"a\\b"#, Case::Sensitive, "a\\b ab", &[(0, 3)]),
    (r#"\t"#, Case::Sensitive, "a b", &[]),
    (r#"[\t ]+"#, Case::Sensitive, "a   b", &[(1, 4)]),
    (r#"a|"#, Case::Sensitive, "ba", &[(1, 2)]),
    (r#"|a"#, Case::Sensitive, "ba", &[]),
    (r#"\b"#, Case::Sensitive, "ab cd", &[]),
    (
        r#"(a|b)*c"#,
        Case::Sensitive,
        "abababc ac c",
        &[(0, 7), (8, 10), (11, 12)],
    ),
    (r#"(ab|a)(bc|c)"#, Case::Sensitive, "abc", &[(0, 3)]),
    (r#".*?x"#, Case::Sensitive, "aaxbbx", &[(0, 3), (3, 6)]),
    (r#".*x"#, Case::Sensitive, "aaxbbx", &[(0, 6)]),
    (
        r#"[α-ω]+"#,
        Case::Sensitive,
        "\u{3b1}\u{3b2}\u{3b3} ABC \u{3b4}",
        &[(0, 3), (8, 9)],
    ),
    (
        r#"\w+"#,
        Case::Sensitive,
        "\u{65e5}\u{672c}\u{8a9e} \u{30c6}\u{30b9}\u{30c8}",
        &[(0, 3), (4, 7)],
    ),
    (r#"\d"#, Case::Sensitive, "\u{663} 3", &[(0, 1), (2, 3)]),
    (r#"\s"#, Case::Sensitive, "a\u{a0}b", &[(1, 2)]),
    (r#"[^a-z]+"#, Case::Sensitive, "ABC123abc", &[(0, 6)]),
    (
        r#"(?i)k"#,
        Case::Sensitive,
        "K k \u{212a}",
        &[(0, 1), (2, 3), (4, 5)],
    ),
    (r#"\x{212a}"#, Case::Sensitive, "\u{212a}", &[(0, 1)]),
];

#[test]
fn matches_agree_with_rusts_regex() {
    for &(pattern, case, text, want) in TABLE {
        assert_eq!(
            matches(pattern, case, text),
            want,
            "/{pattern}/ {case:?} in {text:?}"
        );
    }
}

fn found(t: &Terminal, pattern: &str, case: Case) -> Vec<(u64, u16, u64, u16)> {
    t.search_all(&Query::regex(pattern, case).unwrap())
        .iter()
        .map(|m| (m.start.line, m.start.col, m.end.line, m.end.col))
        .collect()
}

#[test]
fn a_soft_wrapped_line_is_one_line() {
    // "hello world" wraps after "hello wo" at 8 columns.
    let t = run(8, 4, "hello world\r\nworld");
    assert_eq!(
        found(&t, "wo+rld", Case::Sensitive),
        [(0, 6, 1, 2), (2, 0, 2, 4)]
    );
    assert_eq!(found(&t, "^hello", Case::Sensitive), [(0, 0, 0, 4)]);
    assert_eq!(
        found(&t, "^rld", Case::Sensitive),
        [],
        "a wrapped row doesn't start a line"
    );
    assert_eq!(found(&t, "wo$", Case::Sensitive), [], "nor end one");
    assert_eq!(
        found(&t, "world$", Case::Sensitive),
        [(0, 6, 1, 2), (2, 0, 2, 4)]
    );
    assert_eq!(
        found(&t, "^.*$", Case::Sensitive),
        [(0, 0, 1, 2), (2, 0, 2, 4)]
    );
    // A hard line break ends a line.
    let t = run(8, 3, "hello wo\r\nrld");
    assert!(found(&t, "wo\\s*rld", Case::Sensitive).is_empty());
    // The blank a wide character leaves at a wrap is not text.
    let t = run(4, 3, "abc漢字");
    assert_eq!(found(&t, "c漢", Case::Sensitive), [(0, 2, 1, 0)]);
}

#[test]
fn matches_start_and_end_on_cell_boundaries() {
    // Columns: e+U+0301 = 0, x = 1, 中 = 2-3, y = 4.
    let t = run(20, 2, "e\u{301}x中y");
    assert!(
        found(&t, "e", Case::Sensitive).is_empty(),
        "not inside a cluster"
    );
    assert_eq!(found(&t, "e.", Case::Sensitive), [(0, 0, 0, 0)]);
    assert_eq!(found(&t, "e\u{301}x", Case::Sensitive), [(0, 0, 0, 1)]);
    assert_eq!(found(&t, "\u{301}", Case::Sensitive), []);
    assert_eq!(found(&t, "x.y", Case::Sensitive), [(0, 1, 0, 4)]);
    assert_eq!(
        found(&t, "中", Case::Sensitive),
        [(0, 2, 0, 2)],
        "a wide match ends on its first column"
    );
    assert_eq!(
        found(&t, "\\w+", Case::Sensitive),
        [(0, 0, 0, 4)],
        "marks are word characters"
    );
    // The literal prefix scan must not skip a cluster that starts with the prefix.
    let t = run(20, 2, "be\u{301}e");
    assert_eq!(found(&t, "be.e", Case::Sensitive), [(0, 0, 0, 2)]);
}

#[test]
fn smart_case_follows_the_pattern_and_flags_override_it() {
    let t = run(40, 2, "Error error ERROR");
    assert_eq!(found(&t, "error", Case::Smart).len(), 3);
    assert_eq!(found(&t, "Error", Case::Smart).len(), 1);
    assert_eq!(
        found(&t, "\\Werror", Case::Smart).len(),
        2,
        "an escape isn't an uppercase literal"
    );
    assert_eq!(found(&t, "[A-Z]rror", Case::Smart).len(), 1);
    assert_eq!(found(&t, "(?i)Error", Case::Smart).len(), 3);
    assert_eq!(found(&t, "(?-i)error", Case::Insensitive).len(), 1);
    assert_eq!(found(&t, "error", Case::Sensitive).len(), 1);
    assert_eq!(found(&t, "ERR", Case::Insensitive).len(), 3);
}

#[test]
fn bad_patterns_say_what_and_where() {
    let err = |p: &str| Query::regex(p, Case::Sensitive).unwrap_err();
    for (pattern, pos, msg) in [
        ("", 0, "empty pattern"),
        ("ab(c", 2, "unclosed group"),
        ("ab)c", 2, "unopened group"),
        ("a[bc", 1, "unclosed character class"),
        ("*a", 0, "repetition operator missing expression"),
        ("x{3,2}", 1, "invalid repetition range"),
        ("x{2000}", 1, "repetition count over 1000"),
        ("[z-a]", 1, "invalid class range"),
        ("a\\q", 1, "unrecognized escape"),
        ("(a)\\1", 3, "backreferences are not supported"),
        ("\\p{L}", 0, "Unicode classes"),
        ("(?=a)", 0, "lookaround is not supported"),
        ("(?x)a", 2, "only the i, m and s flags are supported"),
        ("a{1000}{1000}", 13, "pattern too large"),
    ] {
        let e = err(pattern);
        assert_eq!(e.pos, pos, "{pattern:?}: {e}");
        assert!(e.msg.starts_with(msg), "{pattern:?}: {e}");
    }
    // Braces that don't make a quantifier are literals, as in most tools.
    let t = run(20, 2, "fn x() { a{1 }");
    assert_eq!(found(&t, "\\{ a\\{1", Case::Sensitive).len(), 1);
    assert_eq!(found(&t, "{ a{1 }", Case::Sensitive).len(), 1);
}

#[test]
fn next_and_previous_from_a_position() {
    let t = run(12, 4, "foo1 foo22\r\nbar foo333\r\nfoo4");
    let q = Query::regex("foo\\d+", Case::Sensitive).unwrap();
    let at = |line, col| Point { line, col };
    let next = |from: Option<Point>| t.search(&q, from, Direction::Forward).map(|m| m.start);
    let prev = |from: Option<Point>| t.search(&q, from, Direction::Backward).map(|m| m.start);
    assert_eq!(next(None), Some(at(0, 0)));
    assert_eq!(next(Some(at(0, 0))), Some(at(0, 5)));
    assert_eq!(next(Some(at(0, 5))), Some(at(1, 4)));
    assert_eq!(next(Some(at(1, 4))), Some(at(2, 0)));
    assert_eq!(next(Some(at(2, 0))), None);
    assert_eq!(prev(None), Some(at(2, 0)));
    assert_eq!(prev(Some(at(2, 0))), Some(at(1, 4)));
    assert_eq!(prev(Some(at(1, 4))), Some(at(0, 5)));
    assert_eq!(prev(Some(at(0, 0))), None);
    let all: Vec<Point> = t.search_all(&q).iter().map(|m| m.start).collect();
    assert_eq!(all, [at(0, 0), at(0, 5), at(1, 4), at(2, 0)]);
}

#[test]
fn positions_survive_eviction() {
    let mut t = Terminal::new(TerminalOptions {
        cols: 10,
        rows: 3,
        scrollback_lines: 5,
        ..Default::default()
    });
    for i in 0..20 {
        t.feed(format!("line {i}\r\n").as_bytes());
    }
    let q = Query::regex("line 1\\d", Case::Sensitive).unwrap();
    let starts: Vec<u64> = t.search_all(&q).iter().map(|m| m.start.line).collect();
    assert_eq!(t.lines(), 13..21);
    assert_eq!(
        starts,
        (13..=19).collect::<Vec<_>>(),
        "line 1n is on absolute line n"
    );
}

#[test]
fn hostile_patterns_stay_linear() {
    let mut t = Terminal::new(TerminalOptions {
        cols: 200,
        rows: 50,
        scrollback_lines: 2000,
        ..Default::default()
    });
    let line = "a".repeat(199);
    for _ in 0..2000 {
        t.feed(line.as_bytes());
        t.feed(b"\r\n");
    }
    for pattern in [
        "(a*)*b",
        "(a|aa)*c",
        "(a+a+)+b",
        "(?:a?){30}a{30}",
        "(x+x+)+y",
        "(.*a){20}",
        "^(a|a)*$",
    ] {
        let q = Query::regex(pattern, Case::Sensitive).unwrap();
        let start = Instant::now();
        let _ = t.search_all(&q);
        let _ = t.search(&q, None, Direction::Backward);
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "{pattern:?} took {:?}",
            start.elapsed()
        );
    }
}

/// Random patterns, valid or not, and random screens: no panic, matches in order, apart and
/// on cell boundaries, and the same matches stepping forward one at a time.
#[test]
fn random_patterns_never_panic_and_agree_with_stepping() {
    const ATOMS: &[&str] = &[
        "a", "b", "é", "中", ".", "\\w", "\\W", "\\d", "\\s", "\\b", "\\B", "^", "$", "[a-c]",
        "[^a]", "(", ")", "|", "*", "+", "?", "{2}", "{1,3}", "{", "}", "[", "]", "\\", "(?i)",
        "(?:", "\\<", "\\>", "x", " ", "\u{301}",
    ];
    const PIECES: &[&str] = &[
        "ab", "a b", "\u{e9}", "e\u{301}", "\u{4e2d}", "\r\n", "x", "  ", "1",
    ];
    let mut seed = 0x51ed_270b_27a4_9a6bu64;
    let mut next = move |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize % n
    };
    for _ in 0..400 {
        let cols = 3 + next(12) as u16;
        let mut t = Terminal::new(TerminalOptions {
            cols,
            rows: 3,
            scrollback_lines: 10,
            ..Default::default()
        });
        let input: String = (0..40).map(|_| PIECES[next(PIECES.len())]).collect();
        t.feed(input.as_bytes());
        for _ in 0..8 {
            let pattern: String = (0..1 + next(6)).map(|_| ATOMS[next(ATOMS.len())]).collect();
            let case = [Case::Sensitive, Case::Insensitive, Case::Smart][next(3)];
            let Ok(q) = Query::regex(&pattern, case) else {
                continue;
            };
            let all = t.search_all(&q);
            for pair in all.windows(2) {
                assert!(
                    pair[0].end < pair[1].start,
                    "/{pattern}/ in {input:?} at {cols}: {all:?}"
                );
            }
            for m in &all {
                assert!(m.start <= m.end);
                for p in [m.start, m.end] {
                    let cell = t.line_row(p.line).unwrap().cell(p.col);
                    assert!(!cell.flags().contains(CellFlags::WIDE_SPACER));
                }
            }
            let mut stepped: Vec<Match> = Vec::new();
            let mut from = None;
            while let Some(m) = t.search(&q, from, Direction::Forward) {
                stepped.push(m);
                from = Some(m.start);
            }
            assert_eq!(
                stepped, all,
                "/{pattern}/ {case:?} in {input:?} at {cols} columns"
            );
        }
    }
}
