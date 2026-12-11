//! Link detection on the screen: soft wraps, wide characters, OSC 8, the shell's directory.

mod common;

use common::run;
use termy_engine::Point;
use termy_engine::detect::{DetectOptions, Kind};

fn p(t: &termy_engine::Terminal, y: u16, col: u16) -> Point {
    Point {
        line: t.viewport_line(y),
        col,
    }
}

#[test]
fn a_path_resolves_against_the_reported_directory() {
    let t = run(
        40,
        4,
        "\x1b]7;file://host/home/me/proj\x07  --> src/main.rs:10:5",
    );
    assert_eq!(t.cwd(), Some("/home/me/proj"));
    let d = t.detect_at(p(&t, 0, 8), DetectOptions::default()).unwrap();
    assert_eq!(d.kind, Kind::Path);
    assert_eq!((d.start, d.end), (p(&t, 0, 6), p(&t, 0, 21)));
    assert_eq!(d.target, "src/main.rs");
    assert_eq!(d.candidates, ["/home/me/proj/src/main.rs"]);
    assert_eq!((d.line, d.column), (Some(10), Some(5)));
    assert!(d.contains(p(&t, 0, 21)));
    // Off the span, on the arrow.
    assert_eq!(t.detect_at(p(&t, 0, 3), DetectOptions::default()), None);
    // Without a directory a relative path has nowhere to be.
    let t = run(40, 4, "src/main.rs");
    let d = t.detect_at(p(&t, 0, 0), DetectOptions::default()).unwrap();
    assert!(d.candidates.is_empty());
}

#[test]
fn a_soft_wrapped_url_is_one_link() {
    let url = "https://example.com/a/very/long/path?q=1";
    let t = run(16, 5, &format!("see {url} ok"));
    for (y, x) in [(0, 4), (1, 3), (2, 0), (2, 11)] {
        let d = t.detect_at(p(&t, y, x), DetectOptions::default()).unwrap();
        assert_eq!(d.target, url, "at {y},{x}");
        assert_eq!((d.start, d.end), (p(&t, 0, 4), p(&t, 2, 11)));
    }
    assert_eq!(t.detect_at(p(&t, 2, 13), DetectOptions::default()), None);
}

#[test]
fn wide_characters_map_to_their_cells() {
    let t = run(40, 3, "開く 日本語/ファイル.txt です");
    // 開く is 4 columns, then a space: the path starts at column 5.
    let d = t.detect_at(p(&t, 0, 6), DetectOptions::default()).unwrap();
    assert_eq!(d.target, "日本語/ファイル.txt");
    assert_eq!(d.start, p(&t, 0, 5));
    // 日本語 6 + / 1 + ファイル 8 + .txt 4: the last cell is column 23.
    assert_eq!(d.end, p(&t, 0, 23));
    // The spacer half of a wide character belongs to it.
    assert_eq!(
        t.detect_at(p(&t, 0, 6), DetectOptions::default()),
        t.detect_at(p(&t, 0, 5), DetectOptions::default())
    );
    let t = run(40, 3, "x src/👍🏽/a.txt");
    let d = t.detect_at(p(&t, 0, 2), DetectOptions::default()).unwrap();
    assert_eq!(d.target, "src/👍🏽/a.txt");
    assert_eq!(d.end, p(&t, 0, 13));
}

#[test]
fn osc8_hyperlinks_win() {
    let t = run(
        60,
        3,
        "\x1b]8;;https://a.example\x07https://b.example\x1b]8;;\x07 https://c.example",
    );
    assert_eq!(t.detect_at(p(&t, 0, 3), DetectOptions::default()), None);
    let d = t.detect_at(p(&t, 0, 20), DetectOptions::default()).unwrap();
    assert_eq!(d.target, "https://c.example");
    let all = t.detect_viewport(DetectOptions::default());
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].target, "https://c.example");
}

#[test]
fn the_viewport_lists_every_link_top_to_bottom() {
    let t = run(
        24,
        4,
        "old https://gone.example\r\nsrc/a.rs:1 x\r\nhttps://example.com/b\r\nplain\r\nREADME.md",
    );
    let found: Vec<(Kind, String, u64)> = t
        .detect_viewport(DetectOptions::default())
        .into_iter()
        .map(|d| (d.kind, d.target, d.start.line - t.viewport_line(0)))
        .collect();
    assert_eq!(
        found,
        [
            (Kind::Path, "src/a.rs".into(), 0),
            (Kind::Url, "https://example.com/b".into(), 1),
            (Kind::Path, "README.md".into(), 3),
        ]
    );
    let urls = DetectOptions {
        urls: true,
        paths: false,
    };
    assert_eq!(t.detect_viewport(urls).len(), 1);
    assert_eq!(t.detect_at(p(&t, 3, 0), urls), None);
}

#[test]
fn a_link_wrapping_into_the_viewport_is_listed_whole() {
    let t = run(10, 2, "https://example.com/x\r\nend");
    // The URL fills rows 0..=2; row 2 and `end` are on screen.
    let all = t.detect_viewport(DetectOptions::default());
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].target, "https://example.com/x");
    assert!(all[0].start.line < t.viewport_line(0));
}

#[test]
fn reset_keeps_the_directory() {
    let t = run(20, 2, "\x1b]7;file://h/tmp\x07\x1bc");
    assert_eq!(t.cwd(), Some("/tmp"));
}
