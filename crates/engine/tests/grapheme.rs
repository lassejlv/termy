//! Grapheme clusters as the terminal places them. The widths are the ones
//! TUIs lay out by: each case below is how far Claude Code (Ink) moved its
//! caret past the text, which glibc's wcswidth and string-width agree with
//! except where noted. The UAX #29 rules themselves are checked against
//! GraphemeBreakTest.txt in the width module.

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
fn widths_match_what_tuis_lay_out() {
    let cases = [
        ("\u{2764}\u{fe0f}", 2),
        ("\u{2764}", 1),
        ("\u{231a}\u{fe0e}", 2), // VS15 does not narrow (kitty narrows; Ink, glibc do not)
        ("#\u{fe0f}", 1),        // a keycap base widens with its keycap only
        ("#\u{fe0f}\u{20e3}", 2),
        ("1\u{20e3}", 2),
        ("\u{1f1e9}", 2),
        ("\u{1f1e9}\u{1f1f0}", 2),
        ("\u{1f1e9}\u{1f1f0}\u{1f1f8}", 4),
        ("\u{1f44b}\u{1f3fd}", 2),
        ("a\u{1f3fd}", 3), // a stray modifier is a swatch of its own
        ("\u{2764}\u{1f3fd}", 3),
        ("\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}", 2),
        (
            "\u{1f469}\u{200d}\u{2764}\u{fe0f}\u{200d}\u{1f48b}\u{200d}\u{1f468}",
            2,
        ),
        ("a\u{200d}\u{1f469}", 3),
        (
            "\u{1f3f4}\u{e0067}\u{e0062}\u{e0073}\u{e0063}\u{e0074}\u{e007f}",
            2,
        ),
        ("\u{e19}\u{e49}\u{e33}", 2), // Thai SARA AM takes a cell
        ("\u{915}\u{94d}\u{937}", 2), // Indic conjunct: each consonant a cell
        ("\u{915}\u{93f}", 2),
        ("\u{939}\u{93f}\u{928}\u{94d}\u{926}\u{940}", 5),
        ("\u{1100}\u{1100}", 4),
        ("\u{1100}\u{1161}\u{11a8}", 2),
        ("x\u{600}\u{661}", 2), // the number sign has no width (glibc: 3)
        ("\u{ad}", 0),          // soft hyphen (glibc: 1)
        ("e\u{301}", 1),
        ("a\u{200b}b", 2),
        (
            "\u{23fa} \u{273b} \u{23bf} \u{2714} \u{25cf} \u{25b6} \u{2605}",
            13,
        ),
        ("\u{25b6}\u{fe0f}", 2),
    ];
    for (input, width) in cases {
        let (_, x) = cells(20, input);
        assert_eq!(x, width, "{input:?}");
    }
}

#[test]
fn visible_code_points_take_cells_of_their_own() {
    let ksha = ["\u{915}\u{94d}", "\u{937}", "x"];
    assert_eq!(cells(8, "\u{915}\u{94d}\u{937}x"), layout(&ksha, 3));
    let nam = ["\u{e19}\u{e49}", "\u{e33}", "x"];
    assert_eq!(cells(8, "\u{e19}\u{e49}\u{e33}x"), layout(&nam, 3));
    let hangul = ["\u{1100}", "", "\u{ac00}"];
    assert_eq!(cells(8, "\u{1100}\u{ac00}"), layout(&hangul, 4));
    let jamo = "\u{1100}\u{1161}\u{11a8}";
    assert_eq!(cells(8, &format!("{jamo}x")), layout(&[jamo, "", "x"], 3));
    let swatch = ["a", "\u{1f3fd}"];
    assert_eq!(cells(8, "a\u{1f3fd}"), layout(&swatch, 3));
}

#[test]
fn zero_width_code_points_join_the_cell_before() {
    assert_eq!(cells(8, "a\u{200b}b"), layout(&["a\u{200b}", "b"], 2));
    assert_eq!(cells(8, "x\u{600}1"), layout(&["x\u{600}", "1"], 2));
    // With no cell before them they are dropped.
    assert_eq!(cells(8, "\u{600}\u{301}1"), layout(&["1"], 1));
}

#[test]
fn emoji_sequences_join_one_wide_cell() {
    let family = "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}";
    assert_eq!(
        cells(8, &format!("{family}x")),
        layout(&[family, "", "x"], 3)
    );
    let keycap = "1\u{fe0f}\u{20e3}";
    assert_eq!(cells(8, keycap), layout(&[keycap], 2));
    let bare = "#\u{fe0f}";
    assert_eq!(cells(8, &format!("{bare}x")), layout(&[bare, "x"], 2));
    let watch = "\u{231a}\u{fe0e}";
    assert_eq!(cells(8, watch), layout(&[watch], 2));
}

#[test]
fn dropped_variation_selector_still_ends_a_hangul_sequence() {
    // VS16 on a base without variations is dropped from the text.
    let apart = ["\u{1100}", "", "\u{ac00}"];
    assert_eq!(cells(8, "\u{1100}\u{fe0f}\u{ac00}"), layout(&apart, 4));
}
