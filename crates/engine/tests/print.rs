mod common;

use common::*;
use termy_engine::{CellFlags, Event};

#[test]
fn text_wraps_at_the_right_edge_with_pending_wrap() {
    let mut t = term(5, 3);
    t.feed(b"abcde");
    assert_eq!(pos(&t), (4, 0), "cursor stays on the last column");
    t.feed(b"f");
    assert_eq!(t.text(), "abcde\nf");
    assert!(t.viewport_row(0).wrapped());
    assert!(!t.viewport_row(1).wrapped());
    assert_eq!(pos(&t), (1, 1));
}

#[test]
fn carriage_return_clears_pending_wrap() {
    let t = run(5, 3, "abcde\rX");
    assert_eq!(t.text(), "Xbcde");
    assert!(!t.viewport_row(0).wrapped());
}

#[test]
fn linefeed_at_bottom_scrolls_into_history() {
    let mut t = run(4, 2, "1\r\n2\r\n3\r\n4");
    assert_eq!(t.text(), "3\n4");
    assert_eq!(t.history_len(), 2);
    t.scroll_display(1);
    assert_eq!(t.text(), "2\n3");
    t.scroll_display(10);
    assert_eq!(t.display_offset(), 2);
    assert_eq!(t.text(), "1\n2");
    t.feed(b"\r\n5");
    assert_eq!(t.display_offset(), 3, "viewport stays on the same lines");
    assert_eq!(t.text(), "1\n2");
    t.scroll_display(-100);
    assert_eq!(t.text(), "4\n5");
}

#[test]
fn scrollback_limit_drops_oldest_lines() {
    let mut t = termy_engine::Terminal::new(termy_engine::TerminalOptions {
        cols: 4,
        rows: 2,
        scrollback_lines: 3,
        ..Default::default()
    });
    for i in 0..10 {
        t.feed(format!("{i}\r\n").as_bytes());
    }
    assert_eq!(t.history_len(), 3);
    t.scroll_display(3);
    assert_eq!(t.text(), "6\n7");
}

#[test]
fn autowrap_off_overwrites_last_column() {
    let t = run(5, 2, "\x1b[?7labcdefgh");
    assert_eq!(t.text(), "abcdh");
    assert_eq!(pos(&t), (4, 0));
    let t = run(5, 2, "\x1b[?7labcd\u{e9}\u{fc}");
    assert_eq!(t.text(), "abcd\u{fc}");
}

#[test]
fn wide_characters_take_two_cells() {
    let t = run(6, 2, "a中b");
    assert_eq!(t.text(), "a中b");
    assert!(cell(&t, 1, 0).flags().contains(CellFlags::WIDE));
    assert!(cell(&t, 2, 0).flags().contains(CellFlags::WIDE_SPACER));
    assert_eq!(cell(&t, 3, 0).char(), Some('b'));
    assert_eq!(pos(&t), (4, 0));
}

#[test]
fn wide_character_at_last_column_wraps_with_spacer() {
    let t = run(5, 2, "abcd中");
    assert!(cell(&t, 4, 0).flags().contains(CellFlags::WRAP_SPACER));
    assert!(t.viewport_row(0).wrapped());
    assert_eq!(t.text(), "abcd\n中");
    assert_eq!(pos(&t), (2, 1));
}

#[test]
fn overwriting_half_of_a_wide_character_clears_the_other_half() {
    let t = run(6, 1, "中文\x1b[2GX");
    assert_eq!(grid(&t), [".X文..."]);
    let t = run(6, 1, "中文\x1b[1GX");
    assert_eq!(t.text(), "X 文");
}

#[test]
fn combining_marks_join_the_previous_cell() {
    let t = run(5, 1, "e\u{301}x");
    assert_eq!(t.text(), "e\u{301}x");
    assert!(cell(&t, 0, 0).flags().contains(CellFlags::GRAPHEME));
    assert_eq!(t.grapheme(&cell(&t, 0, 0)), Some("e\u{301}"));
    assert_eq!(cell(&t, 0, 0).content(), 0, "the first cluster gets id 0");
    assert!(!cell(&t, 0, 0).is_empty());
    assert_eq!(pos(&t), (2, 0));
}

#[test]
fn combining_mark_after_pending_wrap_joins_last_column() {
    let t = run(3, 2, "abc\u{301}d");
    assert_eq!(t.text(), "abc\u{301}\nd");
}

#[test]
fn stray_combining_mark_after_control_is_dropped() {
    let t = run(5, 1, "a\x1b[C\u{301}b");
    assert_eq!(t.text(), "a b");
}

#[test]
fn emoji_zwj_sequence_is_one_wide_cluster() {
    let family = "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}";
    let t = run(8, 1, &format!("{family}x"));
    assert_eq!(t.grapheme(&cell(&t, 0, 0)), Some(family));
    assert!(cell(&t, 0, 0).flags().contains(CellFlags::WIDE));
    assert_eq!(cell(&t, 2, 0).char(), Some('x'));
    assert_eq!(pos(&t), (3, 0));
}

#[test]
fn regional_indicators_pair_into_flags() {
    let t = run(10, 1, "\u{1f1e9}\u{1f1f0}\u{1f1f8}\u{1f1ea}\u{1f1eb}");
    assert_eq!(t.grapheme(&cell(&t, 0, 0)), Some("\u{1f1e9}\u{1f1f0}"));
    assert_eq!(t.grapheme(&cell(&t, 2, 0)), Some("\u{1f1f8}\u{1f1ea}"));
    assert_eq!(cell(&t, 4, 0).char(), Some('\u{1f1eb}'));
    assert_eq!(pos(&t), (6, 0));
}

#[test]
fn variation_selectors_change_width() {
    let t = run(6, 1, "\u{2764}\u{fe0f}x");
    assert!(cell(&t, 0, 0).flags().contains(CellFlags::WIDE));
    assert_eq!(cell(&t, 2, 0).char(), Some('x'));
    // VS15 keeps the width, as Ink and glibc lay it out (tests/grapheme.rs).
    let t = run(6, 1, "\u{231a}\u{fe0e}x");
    assert!(cell(&t, 0, 0).flags().contains(CellFlags::WIDE));
    assert_eq!(cell(&t, 2, 0).char(), Some('x'));
    let t = run(6, 1, "a\u{fe0f}x");
    assert_eq!(
        cell(&t, 0, 0).char(),
        Some('a'),
        "VS16 on a non-emoji is ignored"
    );
    assert_eq!(pos(&t), (2, 0));
    let t = run(6, 1, "1\u{fe0f}\u{20e3}");
    assert_eq!(t.grapheme(&cell(&t, 0, 0)), Some("1\u{fe0f}\u{20e3}"));
    assert_eq!(pos(&t), (2, 0));
}

#[test]
fn skin_tone_modifier_joins_and_widens() {
    let t = run(6, 1, "\u{261d}\u{1f3fd}x");
    assert_eq!(t.grapheme(&cell(&t, 0, 0)), Some("\u{261d}\u{1f3fd}"));
    assert!(cell(&t, 0, 0).flags().contains(CellFlags::WIDE));
    assert_eq!(pos(&t), (3, 0));
}

#[test]
fn clusters_sharing_a_prefix_keep_their_own_text() {
    // 16, 24 and 44 bytes long: the cluster cache keys texts of up to 32 bytes by value.
    let short = format!("e{}{}", "\u{20dd}".repeat(3), "\u{301}".repeat(3));
    let longer = format!("{short}{}", "\u{302}".repeat(4));
    let longest = format!("{longer}{}", "\u{303}".repeat(10));
    let clusters = [longer, short, longest];
    let t = run(10, 1, &(clusters.concat().repeat(2) + "x"));
    for (x, cluster) in (0..6).zip(clusters.iter().cycle()) {
        assert_eq!(t.grapheme(&cell(&t, x, 0)), Some(cluster.as_str()));
    }
    assert_eq!(cell(&t, 6, 0).char(), Some('x'));
}

#[test]
fn hangul_jamo_compose_into_one_cell() {
    let t = run(6, 1, "\u{1100}\u{1161}\u{11a8}x");
    assert_eq!(
        t.grapheme(&cell(&t, 0, 0)),
        Some("\u{1100}\u{1161}\u{11a8}")
    );
    assert_eq!(cell(&t, 2, 0).char(), Some('x'));
}

#[test]
fn malformed_utf8_prints_replacement() {
    let mut t = term(6, 1);
    t.feed(b"a\xffb\xe4\xb8");
    t.feed(b"\xadc");
    assert_eq!(t.text(), "a\u{fffd}b中c");
}

#[test]
fn insert_mode_shifts_text_right() {
    let t = run(8, 1, "abcdef\x1b[3G\x1b[4hXY\x1b[4lZ");
    assert_eq!(t.text(), "abXYZdef");
}

#[test]
fn dec_special_graphics() {
    let t = run(10, 1, "\x1b(0lqqk\x1b(Bq");
    assert_eq!(t.text(), "┌──┐q");
    let t = run(10, 1, "\x1b)0a\x0eq\x0fq");
    assert_eq!(t.text(), "a─q");
}

#[test]
fn repeat_previous_character() {
    let t = run(10, 1, "ab\x1b[3b");
    assert_eq!(t.text(), "abbbb");
}

#[test]
fn bell_is_an_event() {
    let mut t = term(5, 1);
    t.feed(b"\x07");
    assert_eq!(t.drain_events().collect::<Vec<_>>(), [Event::Bell]);
}

#[test]
fn split_feeds_match_whole_feed() {
    let input = "a\u{301}中\x1b[1;31mx\x1b[0m\u{1f468}\u{200d}\u{1f469}\r\n\x1b]0;t\x07\x1b[2;3Hz\u{1f1e9}\u{1f1f0}";
    let whole = run(10, 4, input);
    for at in 0..=input.len() {
        let mut t = term(10, 4);
        t.feed(&input.as_bytes()[..at]);
        t.feed(&input.as_bytes()[at..]);
        assert_eq!(grid(&t), grid(&whole), "split at {at}");
        assert_eq!(pos(&t), pos(&whole));
    }
}
