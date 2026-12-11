//! Grapheme clusters as the terminal places them: UAX #29 boundaries (the
//! rules themselves are checked against GraphemeBreakTest.txt in the width
//! module) plus kitty's placement of zero-width code points.

mod common;

use common::*;

/// Row 0 as one string per cell (a wide cluster's spacer is empty, trailing
/// empty cells dropped) and the cursor column. Whole and byte-at-a-time feeds,
/// which take the batched and the per-character printers, must agree.
fn cells(cols: u16, input: &str) -> (Vec<String>, u16) {
    let whole = run(cols, 1, input);
    let mut bytewise = term(cols, 1);
    for b in input.bytes() {
        bytewise.feed(&[b]);
    }
    assert_eq!(grid(&whole), grid(&bytewise), "{input:?}");
    assert_eq!(pos(&whole), pos(&bytewise), "{input:?}");
    let mut row: Vec<String> = (0..cols)
        .map(|x| {
            let c = cell(&whole, x, 0);
            whole
                .grapheme(&c)
                .map(str::to_owned)
                .or_else(|| c.char().map(String::from))
                .unwrap_or_default()
        })
        .collect();
    while row.last().is_some_and(String::is_empty) {
        row.pop();
    }
    (row, pos(&whole).0)
}

fn layout(cells: &[&str], cursor: u16) -> (Vec<String>, u16) {
    (cells.iter().map(|s| s.to_string()).collect(), cursor)
}

#[test]
fn prepend_joins_what_follows() {
    let reph = "\u{d4e}\u{d15}";
    assert_eq!(cells(8, &format!("{reph}x")), layout(&[reph, "x"], 2));
    // ASCII after a Prepend joins it too, whole or in its own feed.
    assert_eq!(cells(8, "\u{d4e}a b"), layout(&["\u{d4e}a", " ", "b"], 3));
    let mut t = term(8, 1);
    t.feed("\u{d4e}".as_bytes());
    t.feed(b"ab");
    assert_eq!(t.grapheme(&cell(&t, 0, 0)), Some("\u{d4e}a"));
    assert_eq!(cell(&t, 1, 0).char(), Some('b'));
}

#[test]
fn prepended_concatenation_mark_joins_its_neighbours() {
    // Zero width: it joins the cell before it, then the digit after it joins
    // too (GB9b), as in kitty. Without a cell before it, it is dropped.
    assert_eq!(cells(8, "x\u{600}12"), layout(&["x\u{600}1", "2"], 2));
    assert_eq!(cells(8, "\u{600}12"), layout(&["1", "2"], 2));
}

#[test]
fn hangul_jamo_sequences_are_one_cluster() {
    let old = "\u{1100}\u{1100}\u{1161}";
    assert_eq!(cells(8, &format!("{old}x")), layout(&[old, "", "x"], 3));
    let l_lv = "\u{1100}\u{ac00}";
    assert_eq!(cells(8, l_lv), layout(&[l_lv], 2));
    let lv_t = "\u{ac00}\u{11a8}";
    assert_eq!(cells(8, lv_t), layout(&[lv_t], 2));
    let syllables = ["\u{ac00}", "", "\u{ac00}"];
    assert_eq!(cells(8, "\u{ac00}\u{ac00}"), layout(&syllables, 4));
    assert_eq!(
        cells(8, "\u{1100}\u{1100}"),
        layout(&["\u{1100}\u{1100}"], 2)
    );
}

#[test]
fn indic_conjuncts_are_one_cluster() {
    let ksha = "\u{915}\u{94d}\u{937}";
    assert_eq!(cells(8, &format!("{ksha}x")), layout(&[ksha, "x"], 2));
    let chain = "\u{915}\u{94d}\u{937}\u{94d}\u{92e}";
    assert_eq!(cells(8, chain), layout(&[chain], 1));
    let with_zwj = "\u{915}\u{94d}\u{200d}\u{937}";
    assert_eq!(cells(8, with_zwj), layout(&[with_zwj], 1));
    // ZWNJ ends the conjunct; without a virama consonants stay apart.
    let half = "\u{915}\u{94d}\u{200c}";
    assert_eq!(
        cells(8, &format!("{half}\u{937}")),
        layout(&[half, "\u{937}"], 2)
    );
    assert_eq!(
        cells(8, "\u{915}\u{937}"),
        layout(&["\u{915}", "\u{937}"], 2)
    );
    // A spacing vowel sign joins the conjunct.
    let kshi = "\u{915}\u{94d}\u{937}\u{93f}";
    assert_eq!(cells(8, kshi), layout(&[kshi], 1));
}

#[test]
fn sara_am_widens_its_cluster() {
    let nam = "\u{e19}\u{e49}\u{e33}";
    assert_eq!(cells(8, &format!("{nam}x")), layout(&[nam, "", "x"], 3));
    let lao = "\u{e81}\u{eb3}";
    assert_eq!(cells(8, lao), layout(&[lao], 2));
}

#[test]
fn zero_width_code_points_join_across_a_boundary() {
    assert_eq!(cells(8, "a\u{200b}b"), layout(&["a\u{200b}", "b"], 2));
    assert_eq!(
        cells(8, "\u{ad}\u{301}a"),
        layout(&["\u{ad}\u{301}", "a"], 2)
    );
    // After the control a spacing mark is a boundary and takes its own cell.
    let mark = ["a\u{200b}", "\u{93f}"];
    assert_eq!(cells(8, "a\u{200b}\u{93f}"), layout(&mark, 2));
}

#[test]
fn dropped_variation_selector_still_ends_a_hangul_sequence() {
    // VS16 on a base without variations is dropped from the text, but as an
    // Extend it still separates the L from the syllable after it.
    let apart = ["\u{1100}", "", "\u{ac00}"];
    assert_eq!(cells(8, "\u{1100}\u{fe0f}\u{ac00}"), layout(&apart, 4));
}
