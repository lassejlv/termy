//! Synchronized output (mode 2026), held in the engine until the update ends.

mod common;

use std::time::{Duration, Instant};

use common::*;
use termy_engine::Terminal;

const BEGIN: &str = "\x1b[?2026h";
const END: &str = "\x1b[?2026l";

fn row(t: &Terminal, y: u16) -> String {
    grid(t)[y as usize].trim_end_matches('.').to_owned()
}

#[test]
fn a_query_pauses_before_following_text_even_in_one_read() {
    let bytes = format!("{BEGIN}a\x1b[6nb");
    for split in 0..=bytes.len() {
        let mut t = term(20, 3);
        t.feed(&bytes.as_bytes()[..split]);
        t.feed(&bytes.as_bytes()[split..]);
        assert_eq!(row(&t, 0), "a", "split {split}");
        assert_eq!(reply(&mut t), "\x1b[1;2R");
        t.program_exited();
        assert_eq!(row(&t, 0), "ab");
        assert!(!t.synchronized_output());
    }
}

#[test]
fn extended_queries_are_answered_inside_a_held_frame() {
    for request in [
        "\x1bZ",
        "\x1b[x",
        "\x1b[1$w",
        "\x1b[1;1*y",
        "\x1b[#|",
        "\x1b[#S",
        "\x1b[#R",
        "\x1b[\"v",
        "\x1b[&u",
        "\x1b[>4g",
        "\x1b['|",
        "\x1b[?e",
        "\x1bP+Q544e\x1b\\",
        "\x1b]60\x07",
        "\x1b]61;allowWindowOps\x07",
        "\x1b]62;allowFontOps\x07",
        "\x1b]1337;ReportCellSize\x07",
        "\x1b]99;i=id:p=?;\x1b\\",
        "\x1b]21;foreground=?;background=?\x07",
    ] {
        let mut t = term(20, 3);
        t.set_cell_pixel_size(8, 16);
        for byte in format!("{BEGIN}a{request}b").as_bytes() {
            t.feed(std::slice::from_ref(byte));
        }
        assert!(!reply(&mut t).is_empty(), "no reply to {request:?}");
        assert_eq!(row(&t, 0), "a", "{request:?}");
        assert!(t.synchronized_output());
    }
}

#[test]
fn clipboard_queries_are_identified_by_metadata_not_field_order() {
    let mut t = term(20, 3);
    t.feed(format!("{BEGIN}a\x1b]5522;id=a:type=read;Lg==\x1b\\b").as_bytes());
    assert!(t.pending_clipboard_mime_read().is_some());
    assert_eq!(row(&t, 0), "a");
    assert!(t.synchronized_output());
}

#[test]
fn question_marks_in_text_are_not_queries() {
    let mut t = term(20, 3);
    t.feed(format!("{BEGIN}a\x1b]2;Ready?\x07b\x1b]66;w=1;?\x07c").as_bytes());
    assert_eq!(row(&t, 0), "");
    assert_eq!(t.title(), "");
    t.feed(END.as_bytes());
    assert_eq!(row(&t, 0), "ab?c");
    assert_eq!(t.title(), "Ready?");
}

#[test]
fn an_update_shows_at_once() {
    let mut t = term(20, 3);
    t.feed(format!("a{BEGIN}b\x1b[1;5Hc").as_bytes());
    assert_eq!(row(&t, 0), "a", "held");
    assert!(t.synchronized_output());
    assert!(t.sync_deadline().is_some());
    t.feed(format!("d{END}e").as_bytes());
    assert_eq!(row(&t, 0), "ab..cde");
    assert!(!t.synchronized_output() && t.sync_deadline().is_none());
}

#[test]
fn splits_anywhere_hold_the_same() {
    let input = format!("1{BEGIN}23\x1b]0;t\x07{END}4{BEGIN}5\x1b[3;1H6{END}7");
    let mut whole = term(10, 3);
    whole.feed(input.as_bytes());
    for chunk in 1..input.len() {
        let mut t = term(10, 3);
        for piece in input.as_bytes().chunks(chunk) {
            t.feed(piece);
            // Never half an update: either 5 and 6 are both there or neither is.
            let five = row(&t, 0).contains('5');
            let six = row(&t, 2).contains('6');
            assert_eq!(five, six, "chunks of {chunk}");
        }
        assert_eq!(grid(&t), grid(&whole), "chunks of {chunk}");
        assert_eq!(t.title(), "t");
    }
}

#[test]
fn timeouts_and_the_longest_hold() {
    let mut t = term(20, 3);
    t.feed(format!("{BEGIN}x").as_bytes());
    let deadline = t.sync_deadline().unwrap();
    assert!(!t.commit_sync_if_due(Instant::now()));
    assert_eq!(row(&t, 0), "");
    assert!(t.commit_sync_if_due(deadline));
    assert_eq!(row(&t, 0), "x", "150 ms without an end: shown anyway");
    t.feed(b"y");
    assert_eq!(row(&t, 0), "xy", "no longer held");

    // A new begin holds again, and extends the wait, but not past one second.
    t.feed(format!("{BEGIN}1").as_bytes());
    let first = t.sync_deadline().unwrap();
    std::thread::sleep(Duration::from_millis(20));
    t.feed(format!("{BEGIN}2").as_bytes());
    assert!(t.sync_deadline().unwrap() > first);
    t.feed(END.as_bytes());
    assert_eq!(row(&t, 0), "xy12");

    // An expired update is shown before new output is held.
    t.feed(format!("{BEGIN}z").as_bytes());
    let deadline = t.sync_deadline().unwrap();
    std::thread::sleep(
        deadline.saturating_duration_since(Instant::now()) + Duration::from_millis(5),
    );
    t.feed(b"!");
    assert_eq!(row(&t, 0), "xy12z!");
}

#[test]
fn ris_and_size_end_it() {
    let mut t = term(20, 3);
    t.feed(format!("old{BEGIN}new\x1bcfresh").as_bytes());
    assert_eq!(row(&t, 0), "fresh");
    assert!(!t.synchronized_output());

    let mut t = term(20, 3);
    t.feed(BEGIN.as_bytes());
    let big = "z".repeat(3 << 20);
    t.feed(big.as_bytes());
    assert!(t.sync_deadline().is_none(), "2 MiB: shown at once");
    assert_eq!(row(&t, 1), "z".repeat(20));
}

#[test]
fn a_query_is_answered_at_once_and_the_rest_held() {
    // A program that asks mid-update and waits must not stall until the timeout.
    let mut t = term(20, 3);
    t.feed(format!("{BEGIN}ab\x1b[6n").as_bytes());
    assert_eq!(reply(&mut t), "\x1b[1;3R");
    assert_eq!(row(&t, 0), "ab", "what came before the query shows");
    t.feed(b"cd");
    assert_eq!(row(&t, 0), "ab", "the rest is held again");
    assert!(t.synchronized_output());
    t.feed(format!("\x1bP$qm\x1b\\\x1b]11;?\x07e{END}").as_bytes());
    assert_eq!(row(&t, 0), "abcde");
    assert_eq!(
        reply(&mut t),
        "\x1bP1$r0m\x1b\\\x1b]11;rgb:0000/0000/0000\x07"
    );
    assert!(!t.synchronized_output());
}
