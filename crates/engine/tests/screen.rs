mod common;

use common::*;
use termy_engine::{Cell, Rgb, Scroll, Style};

#[test]
fn cursor_positioning_and_clamping() {
    let mut t = term(10, 5);
    t.feed(b"\x1b[3;4H");
    assert_eq!(pos(&t), (3, 2));
    t.feed(b"\x1b[H");
    assert_eq!(pos(&t), (0, 0));
    t.feed(b"\x1b[99;99H");
    assert_eq!(pos(&t), (9, 4));
    t.feed(b"\x1b[2A\x1b[3D");
    assert_eq!(pos(&t), (6, 2));
    t.feed(b"\x1b[B\x1b[C");
    assert_eq!(pos(&t), (7, 3));
    t.feed(b"\x1b[0A\x1b[0C");
    assert_eq!(pos(&t), (8, 2), "zero counts as one");
    t.feed(b"\x1b[5G\x1b[2d");
    assert_eq!(pos(&t), (4, 1));
    t.feed(b"\x1b[2E");
    assert_eq!(pos(&t), (0, 3));
    t.feed(b"\x1b[5G\x1b[F");
    assert_eq!(pos(&t), (0, 2));
    t.feed(b"\x1b[3;5f\x1b[2a\x1b[e");
    assert_eq!(pos(&t), (6, 3));
    t.feed(b"\x1b[10`");
    assert_eq!(pos(&t), (9, 3));
}

#[test]
fn backspace_stops_at_left_edge_and_clears_pending_wrap() {
    let t = run(5, 1, "abcde\x08X\x08\x08\x08\x08\x08\x08Y");
    assert_eq!(t.text(), "YbcXe");
}

#[test]
fn erase_in_line() {
    assert_eq!(run(6, 1, "abcdef\x1b[3G\x1b[K").text(), "ab");
    assert_eq!(run(6, 1, "abcdef\x1b[3G\x1b[1K").text(), "   def");
    assert_eq!(run(6, 1, "abcdef\x1b[3G\x1b[2K").text(), "");
    assert_eq!(run(6, 1, "abcdef\x1b[2G\x1b[2X").text(), "a  def");
}

#[test]
fn erase_in_display() {
    let input = "aaa\r\nbbb\r\nccc\x1b[2;2H";
    assert_eq!(run(3, 3, &format!("{input}\x1b[J")).text(), "aaa\nb");
    assert_eq!(run(3, 3, &format!("{input}\x1b[1J")).text(), "\n  b\nccc");
    assert_eq!(run(3, 3, &format!("{input}\x1b[2J")).text(), "");
    let mut t = run(3, 2, "1\r\n2\r\n3\r\n4");
    assert_eq!(t.history_len(), 2);
    t.feed(b"\x1b[3J");
    assert_eq!(t.history_len(), 0);
    assert_eq!(t.text(), "3\n4");
}

#[test]
fn erase_uses_background_color() {
    let t = run(4, 1, "\x1b[44m\x1b[2K\x1b[0mx");
    assert_eq!(style(&t, 3, 0).bg, termy_engine::Color::Indexed(4));
    assert_eq!(style(&t, 3, 0).fg, termy_engine::Color::Default);
    assert_eq!(style(&t, 0, 0).bg, termy_engine::Color::Default);
}

#[test]
fn selective_erase_keeps_protected_cells() {
    let t = run(6, 1, "ab\x1b[1\"qcd\x1b[0\"qef\x1b[1G\x1b[?2K");
    assert_eq!(t.text(), "  cd");
    let t = run(6, 1, "ab\x1b[1\"qcd\x1b[0\"qef\x1b[1G\x1b[2K");
    assert_eq!(t.text(), "");
}

#[test]
fn insert_and_delete_characters() {
    assert_eq!(run(6, 1, "abcdef\x1b[2G\x1b[2@").text(), "a  bcd");
    assert_eq!(run(6, 1, "abcdef\x1b[2G\x1b[2P").text(), "adef");
    assert_eq!(run(6, 1, "abcdef\x1b[2G\x1b[9P").text(), "a");
}

#[test]
fn insert_and_delete_lines() {
    let input = "1\r\n2\r\n3\r\n4\x1b[2;1H";
    assert_eq!(run(2, 4, &format!("{input}\x1b[L")).text(), "1\n\n2\n3");
    assert_eq!(run(2, 4, &format!("{input}\x1b[2M")).text(), "1\n4");
    let t = run(2, 4, "1\r\n2\r\n3\r\n4\x1b[1;1H\x1b[M");
    assert_eq!(t.history_len(), 0, "deleted lines never reach scrollback");
}

#[test]
fn scroll_region_confines_scrolling() {
    let mut t = run(3, 5, "a\r\nb\r\nc\r\nd\r\ne\x1b[2;4r");
    assert_eq!(pos(&t), (0, 0), "DECSTBM homes the cursor");
    t.feed(b"\x1b[4;1H\nX");
    assert_eq!(t.text(), "a\nc\nd\nX\ne");
    assert_eq!(t.history_len(), 0);
    t.feed(b"\x1b[2;1H\x1bMY");
    assert_eq!(t.text(), "a\nY\nc\nd\ne");
    t.feed(b"\x1b[S");
    assert_eq!(t.text(), "a\nc\nd\n\ne");
    t.feed(b"\x1b[2T");
    assert_eq!(t.text(), "a\n\n\nc\ne");
}

#[test]
fn region_at_top_feeds_scrollback() {
    let t = run(3, 4, "a\r\nb\r\nc\r\nS\x1b[1;3r\x1b[3;1H\nX");
    assert_eq!(t.history_len(), 1);
    assert_eq!(t.text(), "b\nc\nX\nS");
}

#[test]
fn left_right_margins() {
    let mut t = run(6, 3, "abcdef\r\nghijkl\r\nmnopqr\x1b[?69h\x1b[2;4s");
    assert_eq!(pos(&t), (0, 0));
    t.feed(b"\x1b[1;2H\x1b[2@");
    assert_eq!(t.text(), "a  bef\nghijkl\nmnopqr");
    t.feed(b"\x1b[3;1H\x1bD");
    assert_eq!(
        t.text(),
        "a  bef\nghijkl\nmnopqr",
        "IND outside the margins does nothing at the bottom"
    );
    t.feed(b"\x1b[3;3H\x1bD");
    assert_eq!(t.text(), "ahijef\ngnopkl\nm   qr");
    t.feed(b"\x1b[1;3HXYZW");
    assert_eq!(
        t.text(),
        "ahXYef\ngZWpkl\nm   qr",
        "text wraps at the right margin"
    );
}

#[test]
fn origin_mode_is_relative_to_margins() {
    let mut t = run(10, 6, "\x1b[2;5r\x1b[?6h");
    assert_eq!(pos(&t), (0, 1));
    t.feed(b"\x1b[2;3H");
    assert_eq!(pos(&t), (2, 2));
    t.feed(b"\x1b[99;1H");
    assert_eq!(pos(&t), (0, 4));
    t.feed(b"\x1b[6n");
    assert_eq!(reply(&mut t), "\x1b[4;1R");
    t.feed(b"\x1b[?6l\x1b[6n");
    assert_eq!(reply(&mut t), "\x1b[1;1R");
}

#[test]
fn tab_stops() {
    let mut t = run(20, 1, "\tx");
    assert_eq!(pos(&t), (9, 0));
    t.feed(b"\x1b[1G\x1b[3g\x1b[5GH\x1bH\x1b[1G\tY");
    assert_eq!(pos(&t), (6, 0));
    assert_eq!(t.text(), "    HY  x");
    t.feed(b"\t\t");
    assert_eq!(pos(&t), (19, 0), "no stops left: last column");
    t.feed(b"\x1b[Z");
    assert_eq!(pos(&t), (5, 0));
    t.feed(b"\x1b[g\x1b[1G\x1b[I");
    assert_eq!(pos(&t), (19, 0));
}

#[test]
fn save_and_restore_cursor() {
    let mut t = run(10, 3, "\x1b[2;3H\x1b[1m\x1b7\x1b[0m\x1b[H\x1b8x");
    assert_eq!(pos(&t), (3, 1));
    assert!(style(&t, 2, 1).attrs.contains(termy_engine::Attrs::BOLD));
    t.feed(b"\x1b[3;5H\x1b[s\x1b[H\x1b[u");
    assert_eq!(pos(&t), (4, 2));
}

#[test]
fn alternate_screen_1049_restores_primary() {
    let mut t = run(5, 2, "abc\x1b[?1049h\rxyz");
    assert!(t.is_alt_screen());
    assert_eq!(t.text(), "xyz");
    t.feed(b"\x1b[?1049l");
    assert!(!t.is_alt_screen());
    assert_eq!(t.text(), "abc");
    assert_eq!(pos(&t), (3, 0));
    t.feed(b"\x1b[?1049h");
    assert_eq!(t.text(), "", "1049 clears the alternate screen on entry");
}

#[test]
fn alternate_screen_has_no_scrollback() {
    let t = run(3, 2, "\x1b[?1049h1\r\n2\r\n3\r\n4");
    assert_eq!(t.history_len(), 0);
    assert_eq!(t.text(), "3\n4");
}

#[test]
fn alternate_screen_47_and_1047() {
    let mut t = run(5, 2, "abc\x1b[?47h\rxy\x1b[?47l");
    assert_eq!(t.text(), "abc");
    t.feed(b"\x1b[?47h");
    assert_eq!(t.text(), "xy", "47 keeps the alternate screen");
    t.feed(b"\x1b[?1047l\x1b[?1047h");
    assert_eq!(t.text(), "", "1047 clears on exit");
}

#[test]
fn screen_alignment_fills_with_e() {
    let t = run(3, 2, "\x1b[2;2r\x1b#8");
    assert_eq!(t.text(), "EEE\nEEE");
    assert_eq!(pos(&t), (0, 0));
}

#[test]
fn full_reset() {
    let mut t = run(5, 2, "\x1b[1;31mab\x1b[?7l\x1b[?1049h\x1b[2;2r");
    t.feed(b"\x1bc");
    assert!(!t.is_alt_screen());
    assert_eq!(t.text(), "");
    t.feed(b"abcdefg");
    assert_eq!(t.text(), "abcde\nfg");
    assert_eq!(style(&t, 0, 0), termy_engine::Style::default());
}

#[test]
fn soft_reset() {
    let mut t = run(5, 3, "\x1b[?7l\x1b[4h\x1b[2;3r\x1b[?25l\x1b[1m\x1b[!p");
    assert!(t.cursor().visible);
    t.feed(b"\x1b[3;1Habcdefg");
    assert_eq!(
        t.text(),
        "\nabcde\nfg",
        "autowrap on, insert off, margins reset"
    );
    assert_eq!(style(&t, 0, 2), termy_engine::Style::default());
}

#[test]
fn reflow_on_width_change() {
    let mut t = term(10, 3);
    t.feed(b"abcdefghij\r\n12");
    assert_eq!(pos(&t), (2, 1));
    t.resize(4, 3);
    assert_eq!(t.text(), "efgh\nij\n12", "abcd went to scrollback");
    assert_eq!(t.history_len(), 1);
    assert_eq!(pos(&t), (2, 2));
    t.resize(10, 3);
    assert_eq!(t.text(), "abcdefghij\n12");
    assert_eq!(t.history_len(), 0);
    assert_eq!(pos(&t), (2, 1));
    assert!(!t.viewport_row(0).wrapped());
}

#[test]
fn reflow_moves_wide_chars_whole() {
    let mut t = term(6, 2);
    t.feed("ab中文".as_bytes());
    t.resize(3, 4);
    assert_eq!(t.text(), "ab\n中\n文");
    t.resize(6, 4);
    assert_eq!(t.text(), "ab中文");
}

#[test]
fn reflow_keeps_prompt_row_and_blank_rows() {
    let mut t = term(10, 5);
    t.feed(b"$ ls\r\nfile\r\n$ ");
    t.resize(8, 5);
    assert_eq!(t.text(), "$ ls\nfile\n$");
    assert_eq!(pos(&t), (2, 2));
}

#[test]
fn height_changes_move_rows_through_scrollback() {
    let mut t = term(4, 4);
    t.feed(b"1\r\n2\r\n3\r\n4");
    t.resize(4, 2);
    assert_eq!(t.text(), "3\n4");
    assert_eq!(t.history_len(), 2);
    assert_eq!(pos(&t), (1, 1));
    t.resize(4, 5);
    assert_eq!(t.text(), "1\n2\n3\n4");
    assert_eq!(pos(&t), (1, 3));
    assert_eq!(t.history_len(), 0);
}

#[test]
fn shrinking_height_drops_blank_rows_below_cursor_first() {
    let mut t = term(4, 5);
    t.feed(b"1\r\n2");
    t.resize(4, 2);
    assert_eq!(t.text(), "1\n2");
    assert_eq!(t.history_len(), 0);
}

#[test]
fn alternate_screen_resize_cuts_without_reflow() {
    let mut t = run(6, 2, "\x1b[?1049habcdef");
    t.resize(3, 2);
    assert_eq!(t.text(), "abc");
    t.feed(b"\x1b[?1049l");
    assert_eq!(t.cols(), 3);
}

#[test]
fn damage_tracks_changed_rows() {
    let mut t = term(5, 4);
    assert!(t.damage().is_all());
    t.clear_damage();
    assert!(t.damage().is_empty());
    t.feed(b"\x1b[3;1Hx");
    assert_eq!(t.damage().rows().collect::<Vec<_>>(), [2]);
    t.clear_damage();
    t.feed(b"\x1b[4;1H\n");
    // A full-screen scroll moves every row: all differ, and a renderer that
    // applies the scroll hint draws only the exposed bottom row.
    assert!(!t.damage().is_all());
    assert_eq!(t.damage().rows().collect::<Vec<_>>(), [0, 1, 2, 3]);
    assert_eq!(
        t.damage().scroll(),
        Some(Scroll {
            top: 0,
            bottom: 3,
            delta: 1
        })
    );
    assert_eq!(t.damage().redraw_rows().collect::<Vec<_>>(), [3]);
}

#[test]
fn primary_screen_reflows_around_saved_cursor_while_alt_is_up() {
    let mut t = term(10, 4);
    t.feed(b"0123456789abcdef\r\n$ \x1b[?1049h\x1b[2Jvim");
    t.resize(5, 4);
    t.resize(10, 4);
    t.feed(b"\x1b[?1049l");
    assert_eq!(t.text(), "0123456789\nabcdef\n$");
    assert!(t.viewport_row(0).wrapped());
    assert_eq!(pos(&t), (2, 2));
}

#[test]
fn cells_with_unknown_ids_resolve_without_panicking() {
    let t = run(4, 1, "\x1b]8;;https://x.dev\x1b\\a");
    let linked = cell(&t, 0, 0);
    assert_eq!(t.hyperlink(&linked).map(|l| l.uri()), Some("https://x.dev"));
    // A cell copied out earlier can outlive its ids; embedders (the C ABI) pass such cells back.
    // SAFETY: `Cell` is a transparent u64: content | style << 32 | flags << 48.
    let forged: Cell = unsafe { std::mem::transmute(0xffff_u64 << 32 | 0xff_ffff | 0x38 << 48) };
    assert_eq!(t.grapheme(&forged), None);
    assert_eq!(t.hyperlink(&forged), None);
    assert_eq!(*t.style(forged.style()), Style::default());
}

#[test]
fn set_palette_is_what_resets_return_to() {
    let mut t = term(4, 1);
    let mut palette = t.palette().clone();
    palette.colors[1] = Rgb::new(1, 2, 3);
    palette.foreground = Rgb::new(4, 5, 6);
    t.clear_damage();
    t.set_palette(palette.clone());
    assert!(t.damage().is_all());
    assert_eq!(*t.palette(), palette);
    t.feed(b"\x1b]4;1;#ffffff\x07\x1b]10;#ffffff\x07");
    assert_ne!(*t.palette(), palette);
    t.feed(b"\x1b]104\x07\x1b]110\x07");
    assert_eq!(*t.palette(), palette);
}

#[test]
fn viewport_rows_past_the_screen_are_none() {
    let mut t = run(4, 2, "ab\r\ncd\r\nef");
    t.scroll_display(1);
    assert_eq!(
        t.try_viewport_row(1).map(|r| r.cell(0).char()),
        Some(Some('c'))
    );
    assert!(t.try_viewport_row(2).is_none());
    assert!(std::panic::catch_unwind(|| t.viewport_row(2)).is_err());
}
