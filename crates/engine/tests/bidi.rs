//! Right-to-left text on screen: implicit and explicit modes, paragraph direction, wraps, wide
//! characters, mirroring and the layout cache.

mod common;

use common::{reply, run};
use termy_engine::{Terminal, TerminalOptions};

/// Logical columns in visual order for viewport row `y`, `None` in logical order.
fn order(t: &mut Terminal, y: u16) -> Option<Vec<u16>> {
    let cols = t.cols();
    let row = t.visual_row(y)?;
    Some((0..cols).map(|x| row.logical(x)).collect())
}

#[test]
fn left_to_right_text_stays_in_logical_order() {
    let mut t = run(10, 2, "plain text\r\n\u{661}\u{662} 12");
    assert_eq!(order(&mut t, 0), None);
    assert_eq!(order(&mut t, 1), None, "Arabic digits alone don't reorder");
}

#[test]
fn hebrew_in_a_left_to_right_paragraph() {
    // a b ␠ א ב ג ␠ d, then erased cells.
    let mut t = run(10, 1, "ab \u{5d0}\u{5d1}\u{5d2} d");
    let want: Vec<u16> = [0, 1, 2, 5, 4, 3, 6, 7, 8, 9].into();
    assert_eq!(order(&mut t, 0), Some(want));
    let row = t.visual_row(0).unwrap();
    assert!(!row.is_rtl_paragraph());
    assert_eq!((row.level(0), row.level(3), row.level(6)), (0, 1, 0));
    assert!(row.is_rtl(4) && !row.is_rtl(7));
    assert_eq!((row.visual(3), row.logical(5)), (5, 3));
}

#[test]
fn a_right_to_left_paragraph_aligns_right() {
    // SCP 2: right to left; "אב 12" fills 5 columns of 8 from the right.
    let mut t = run(8, 1, "\x1b[2 k\u{5d0}\u{5d1} 12");
    let row = t.visual_row(0).unwrap();
    assert!(row.is_rtl_paragraph());
    // Visually, left to right: erased 7 6 5, then "12" (3 4), space, ב, א.
    assert_eq!(order(&mut t, 0), Some(vec![7, 6, 5, 3, 4, 2, 1, 0]));
    // Plain text in a right-to-left paragraph aligns right too.
    let mut t = run(6, 1, "\x1b[2 kab");
    assert_eq!(order(&mut t, 0), Some(vec![5, 4, 3, 2, 0, 1]));
    // A paragraph keeps the modes it was written under: SCP 0 mid-line changes the current
    // mode only, at the paragraph's first position it changes the paragraph.
    t.feed(b"\x1b[ k");
    assert_eq!(order(&mut t, 0), Some(vec![5, 4, 3, 2, 0, 1]));
    t.feed(b"\r\x1b[0 k");
    assert_eq!(order(&mut t, 0), None);
    // A line feed gives the new paragraph the current modes.
    let mut t = run(6, 2, "\x1b[2 kab\r\ncd");
    assert_eq!(order(&mut t, 0), Some(vec![5, 4, 3, 2, 0, 1]));
    assert_eq!(order(&mut t, 1), Some(vec![5, 4, 3, 2, 0, 1]));
}

#[test]
fn autodetection_follows_the_first_strong_character() {
    let mut t = run(6, 2, "\x1b[?2501h\u{5d0}\u{5d1} ab\r\nab \u{5d0}");
    // "אב ab" right to left: erased 5, then "ab" (3 4), space, ב, א.
    assert_eq!(order(&mut t, 0), Some(vec![5, 3, 4, 2, 1, 0]));
    assert!(t.visual_row(0).unwrap().is_rtl_paragraph());
    assert!(!t.visual_row(1).unwrap().is_rtl_paragraph());
    t.feed(b"\x1b[?2501$p");
    assert_eq!(reply(&mut t), "\x1b[?2501;1$y");
}

#[test]
fn cached_paragraphs_follow_width_and_edits_on_other_rows() {
    let mut t = run(6, 1, "\x1b[2 kab");
    assert_eq!(t.visual_row(0).unwrap().visual(0), 4);
    t.resize(10, 1);
    assert_eq!(t.visual_row(0).unwrap().visual(0), 8);

    let mut t = run(4, 2, "\x1b[?2501habcd12");
    assert!(t.visual_row(1).is_none());
    t.feed("\x1b[Hא".as_bytes());
    assert!(t.visual_row(1).unwrap().is_rtl_paragraph());
}

#[test]
fn a_soft_wrapped_paragraph_is_laid_out_whole() {
    // Six Hebrew letters on four columns: rows "אבגד" and "הו". In a left-to-right
    // paragraph each row shows its own part reversed.
    let mut t = run(4, 2, "\u{5d0}\u{5d1}\u{5d2}\u{5d3}\u{5d4}\u{5d5}");
    assert_eq!(order(&mut t, 0), Some(vec![3, 2, 1, 0]));
    assert_eq!(order(&mut t, 1), Some(vec![1, 0, 2, 3]));
    // The second row alone has nothing to tell its direction: the first row's strong
    // characters decide (autodetection) for both.
    let mut t = run(4, 2, "\x1b[?2501h\u{5d0}\u{5d1}\u{5d2}\u{5d3}12");
    assert!(t.visual_row(1).unwrap().is_rtl_paragraph());
    assert_eq!(order(&mut t, 1), Some(vec![3, 2, 0, 1]));
}

#[test]
fn wide_characters_keep_their_two_columns() {
    // RTL paragraph: 漢 (columns 0-1) then א at 2.
    let mut t = run(4, 1, "\x1b[2 k\u{6f22}\u{5d0}");
    assert_eq!(order(&mut t, 0), Some(vec![3, 2, 0, 1]));
}

#[test]
fn brackets_mirror_at_right_to_left_levels() {
    let mut t = run(8, 1, "\x1b[2 k\u{5d0}(\u{5d1})");
    let row = t.visual_row(0).unwrap();
    assert!(row.is_mirrored(1) && row.is_mirrored(3));
    assert!(!row.is_mirrored(0));
    assert_eq!(termy_engine::bidi::mirror('('), Some(')'));
    // Box drawing mirrors only under DECSET 2500.
    let mut t = run(8, 1, "\x1b[2 k\u{5d0}\u{250c}");
    assert!(!t.visual_row(0).unwrap().is_mirrored(1));
    t.feed(b"\r\x1b[?2500h");
    assert!(t.visual_row(0).unwrap().is_mirrored(1));
}

#[test]
fn explicit_mode_shows_rows_as_written_on_either_screen() {
    let mut t = run(4, 1, "\x1b[8l\u{5d0}\u{5d1}");
    assert_eq!(order(&mut t, 0), None);
    t.feed(b"\x1b[8$p");
    assert_eq!(reply(&mut t), "\x1b[8;2$y");
    // Explicit right to left: the whole row reversed, a wide character kept whole.
    t.feed(b"\r\x1b[2 k\x1b[K\x1b[2C\xe6\xbc\xa2");
    let row = t.visual_row(0).unwrap();
    assert_eq!(
        (0..4).map(|x| row.logical(x)).collect::<Vec<_>>(),
        [2, 3, 1, 0]
    );
    // The alternate screen is reordered like the main one (a BiDi-unaware `less`), unless the
    // program asks for explicit mode.
    t.feed("\x1b[0 k\x1b[8h\x1b[?1049h\u{5d0}\u{5d1}".as_bytes());
    assert_eq!(order(&mut t, 0), Some(vec![1, 0, 2, 3]));
    t.feed("\x1b[H\x1b[8l".as_bytes());
    assert_eq!(order(&mut t, 0), None);
}

#[test]
fn bidi_off_in_the_options() {
    let mut t = Terminal::new(TerminalOptions {
        cols: 6,
        rows: 1,
        bidi: false,
        ..Default::default()
    });
    t.feed("ab \u{5d0}\u{5d1}".as_bytes());
    assert_eq!(order(&mut t, 0), None);
    // RIS keeps the option.
    t.feed(b"\x1bcab \xd7\x90\xd7\x91");
    assert_eq!(order(&mut t, 0), None);
}

#[test]
fn the_cache_follows_the_content() {
    let mut t = run(6, 3, "\u{5d0}\u{5d1}\r\nab");
    assert_eq!(order(&mut t, 0), Some(vec![1, 0, 2, 3, 4, 5]));
    t.clear_damage();
    t.feed("\x1b[1;1H\u{5d2}".as_bytes());
    // Not reading damage at all still gives the new layout.
    assert_eq!(order(&mut t, 0), Some(vec![1, 0, 2, 3, 4, 5]));
    t.feed(b"\x1b[1;1Hxy");
    assert_eq!(order(&mut t, 0), None);
    t.feed("\x1b[3;1H\u{5d0}\u{5d1}\r\n".as_bytes());
    // Scrolled up one row: row 1 shows what row 2 showed.
    assert_eq!(order(&mut t, 1), Some(vec![1, 0, 2, 3, 4, 5]));
}

#[test]
fn combining_marks_stay_with_their_letter() {
    // שָׁלוֹם: ש with two marks, ל, ו with a mark, ם: four cells reversed.
    let mut t = run(6, 1, "\u{5e9}\u{5b8}\u{5c1}\u{5dc}\u{5d5}\u{5b9}\u{5dd}");
    assert_eq!(order(&mut t, 0), Some(vec![3, 2, 1, 0, 4, 5]));
}
