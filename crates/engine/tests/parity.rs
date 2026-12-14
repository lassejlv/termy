//! Regression cases for the text, cursor, sync and image contracts.
use termy_engine::{Attrs, CellFlags, Color, Terminal, TerminalOptions};

fn term(cols: u16) -> Terminal {
    Terminal::new(TerminalOptions {
        cols,
        rows: 4,
        ..Default::default()
    })
}

fn split_check(input: &str, cols: u16, expected: &str) {
    let mut failures = Vec::new();
    for split in 0..=input.len() {
        let mut t = term(cols);
        let (a, b) = input.as_bytes().split_at(split);
        t.feed(a);
        t.feed(b);
        if t.text() != expected {
            failures.push((split, t.text()));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} splits failed, first {:?}, expected {expected:?}",
        failures.len(),
        input.len() + 1,
        failures.first()
    );
}

#[test]
fn widening_in_insert_mode_preserves_existing_text() {
    split_check("abcd\r\x1b[4h❤️X", 10, "❤️Xabcd");
}
#[test]
fn widening_at_margin_wraps_the_whole_cluster() {
    split_check("abc❤️X", 4, "abc\n❤️X");
    let mut t = term(4);
    t.feed("abc❤️X".as_bytes());
    assert!(
        t.viewport_row(0)
            .cell(3)
            .flags()
            .contains(CellFlags::WRAP_SPACER)
    );
    assert!(t.viewport_row(1).cell(0).flags().contains(CellFlags::WIDE));
}
#[test]
fn selector_after_color_change_keeps_cluster() {
    split_check("❤\x1b[31m\u{fe0f}X", 10, "❤️X");
}
#[test]
fn control_already_wide_glyph() {
    split_check("abcd\r\x1b[4h界X", 10, "界Xabcd");
    split_check("abc界X", 4, "abc\n界X");
}

fn alternate(mode: u16) -> String {
    let mut t = term(8);
    t.feed(format!("abcdef\x1b[?{mode}h").as_bytes());
    t.resize(4, 4);
    t.feed(format!("\x1b[?{mode}lX").as_bytes());
    t.text()
}
#[test]
fn mode_47_primary_cursor_after_resize() {
    assert_eq!(alternate(47), "abcd\nefX");
}
#[test]
fn mode_1047_primary_cursor_after_resize() {
    assert_eq!(alternate(1047), "abcd\nefX");
}
#[test]
fn control_mode_1049_primary_cursor_after_resize() {
    assert_eq!(alternate(1049), "abcd\nefX");
}

#[test]
fn mode_1049_releases_alternate_rows() {
    let mut t = term(20);
    t.feed(b"\x1b[?1049hTEST\x1b[?1049l\x1b[?47h");
    assert_eq!(t.text(), "");
}

#[test]
fn closed_links_stay_closed_after_restore() {
    let mut reopened = Vec::new();
    for (save, restore) in [("\x1b7", "\x1b8"), ("\x1b[?1049h", "\x1b[?1049l")] {
        let mut t = term(10);
        t.feed(
            format!("\x1b]8;;https://old.example\x1b\\{save}\x1b]8;;\x1b\\{restore}x").as_bytes(),
        );
        if let Some(link) = t.hyperlink(&t.viewport_row(0).cell(0)) {
            reopened.push((save, link.uri().to_owned()));
        }
    }
    assert!(reopened.is_empty(), "reopened {reopened:?}");
}

#[test]
fn mixed_color_form() {
    let mut t = term(10);
    t.feed(b"\x1b[38;2:1:2:3;1mX");
    let style = t.style(t.viewport_row(0).cell(0).style());
    assert_eq!(
        (style.fg, style.attrs.contains(Attrs::BOLD)),
        (Color::Rgb(1, 2, 3), true)
    );
}
#[test]
fn unsupported_subparameters_leave_style_alone() {
    let mut t = term(10);
    t.feed(b"\x1b[32;4:3mA\x1b[1:2mB");
    let row = t.viewport_row(0);
    assert_eq!(t.style(row.cell(0).style()), t.style(row.cell(1).style()));
}

#[test]
fn restoring_disabled_sync_commits_immediately() {
    let ending = b"\x1b[?2026rEND";
    let mut stuck = 0;
    for split in 0..=ending.len() {
        let mut t = term(16);
        t.feed(b"old\x1b[?2026s\x1b[?2026h\r");
        t.feed(&ending[..split]);
        t.feed(&ending[split..]);
        if t.sync_deadline().is_some() || t.text() != "END" {
            stuck += 1;
        }
        t.flush_sync();
        assert_eq!(t.text(), "END");
    }
    assert_eq!(
        stuck,
        0,
        "{stuck} of {} split points failed",
        ending.len() + 1
    );
}

// crates/engine/src/image/mod.rs:42 promises unique ImageIds for the lifetime of a terminal.
#[test]
fn reset_cannot_reuse_live_renderer_texture_key() {
    let mut t = term(20);
    t.set_cell_pixel_size(10, 20);
    let mut keys = Vec::new();
    for (color, expected) in [("/wAA", [255, 0, 0, 255]), ("AP8A", [0, 255, 0, 255])] {
        t.feed(format!("\x1bc\x1b_Ga=T,f=24,s=1,v=1,i=1,q=2;{color}\x1b\\").as_bytes());
        let mut places = Vec::new();
        t.image_placements(&mut places);
        let image = t.image(places[0].image).unwrap();
        assert_eq!(image.rgba, expected);
        keys.push((places[0].image.get(), image.version, t.images_generation()));
    }
    assert_ne!(
        keys[0].0, keys[1].0,
        "(image,version,generation) = {keys:?}"
    );
}
#[test]
fn reset_invalidates_content_generation() {
    let mut t = term(20);
    t.feed(b"\x1bcred");
    let before = t.content_generation();
    t.feed(b"\x1bcnew");
    assert_eq!(t.text(), "new");
    assert_ne!(t.content_generation(), before);
}

#[test]
fn inactive_screen_and_byte_cap_survive_resize_and_reset() {
    let mut t = Terminal::new(TerminalOptions {
        cols: 8,
        rows: 2,
        scrollback_bytes: 256,
        ..Default::default()
    });
    t.feed(b"a\r\nb\r\nc\r\nd\r\ne");
    assert_eq!(t.history_len(), 2);
    t.feed(b"\x1b[?47h");
    t.set_scrollback_bytes(128);
    t.feed(b"\x1b[?47l");
    assert_eq!(t.history_len(), 1);
    t.resize(16, 2);
    assert_eq!(t.history_len(), 0);
    t.resize(8, 2);
    t.feed(b"\x1bca\r\nb\r\nc\r\nd\r\ne");
    assert_eq!(t.history_len(), 1);
    assert_eq!(Terminal::bounded_size(4096, 4096), (4096, 256));
}

#[test]
fn color_omissions_are_distinct_from_zero_in_both_parsers() {
    for rendition in [
        "38:2::1::3",
        "38:5:3:4",
        "38;2;0;;0",
        "4:99",
        "0:2",
        "4:2:3",
    ] {
        let bytes = format!("\x1b[32;4:3mA\x1b[{rendition}mB");
        for i in 0..=bytes.len() {
            let mut t = term(8);
            t.feed(&bytes.as_bytes()[..i]);
            t.feed(&bytes.as_bytes()[i..]);
            let row = t.viewport_row(0);
            assert_eq!(row.cell(0).style(), row.cell(1).style(), "{rendition}:{i}");
        }
    }
}
