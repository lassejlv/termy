//! kitty's text sizing protocol (OSC 66): the width part.

mod common;

use common::*;
use termy_engine::{CellFlags, Terminal};

fn osc66(t: &mut Terminal, meta: &str, text: &str) {
    t.feed(format!("\x1b]66;{meta};{text}\x07").as_bytes());
}

#[test]
fn width_puts_text_in_that_many_cells() {
    let mut t = term(12, 3);
    osc66(&mut t, "w=1", "🐈");
    assert_eq!(pos(&t), (1, 0), "an emoji in one cell");
    assert!(!cell(&t, 0, 0).flags().contains(CellFlags::WIDE));
    osc66(&mut t, "w=2", "a");
    assert_eq!(pos(&t), (3, 0), "a narrow character in two");
    assert!(cell(&t, 1, 0).flags().contains(CellFlags::WIDE));
    osc66(&mut t, "w=2", "👨\u{200d}👩\u{200d}👧");
    assert_eq!(pos(&t), (5, 0));
    assert_eq!(t.grapheme(&cell(&t, 3, 0)), Some("👨\u{200d}👩\u{200d}👧"));
    osc66(&mut t, "w=4", "abcdef");
    assert_eq!(pos(&t), (9, 0), "cut to four cells");
    assert_eq!(grid(&t)[0], "🐈a.👨\u{200d}👩\u{200d}👧.abcd...");
    t.feed(b"\x1b[2;1H");
    osc66(&mut t, "w=3", "ab");
    assert_eq!(pos(&t), (3, 1), "padded to three");
    osc66(&mut t, "", "xyz");
    assert_eq!(pos(&t), (6, 1), "no width: as printed");
}

#[test]
fn width_accounts_for_joining_and_widening() {
    for text in ["👨‍👩‍👧x", "❤️x", "🇩🇰x", "1️⃣x"] {
        let mut t = term(10, 2);
        osc66(&mut t, "w=3", text);
        assert_eq!(pos(&t), (3, 0), "{text:?}");
        assert_eq!(cell(&t, 2, 0).char(), Some('x'), "{text:?}");
    }
    let mut t = term(10, 2);
    osc66(&mut t, "w=3", "ab❤️");
    assert_eq!(pos(&t), (3, 0));
    assert_eq!(cell(&t, 2, 0).char(), Some(' '));
}

#[test]
fn scale_is_drawn_at_the_normal_size() {
    let mut t = term(12, 3);
    osc66(&mut t, "s=2", "ab");
    assert_eq!(
        pos(&t),
        (2, 0),
        "the cursor shows that scale is not supported"
    );
    osc66(&mut t, "s=2:w=1:n=1:d=2:v=2:h=1", "c");
    assert_eq!(pos(&t), (3, 0));
    osc66(&mut t, "w=2:c=1", "猫");
    assert_eq!(pos(&t), (4, 0), "a part takes its cells");
}

#[test]
fn bad_metadata_is_ignored() {
    let mut t = term(12, 3);
    for meta in ["w=8", "s=0", "n=2:d=1", "v=3", "x=1", "w=1:x=1", "w=x", "w"] {
        osc66(&mut t, meta, "a");
    }
    t.feed(format!("\x1b]66;w=1;{}\x07", "a".repeat(4097)).as_bytes());
    t.feed(b"\x1b]66;w=1\x07");
    assert_eq!(pos(&t), (0, 0));
    osc66(&mut t, "w=1:q=9", "a");
    assert_eq!(pos(&t), (1, 0), "unknown keys are skipped");
}
