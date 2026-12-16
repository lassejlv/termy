//! The remote display is a projection, never a replayable checkpoint.

mod common;
#[path = "common/streams.rs"]
mod streams;

use common::{cell, run, term};
use termy_engine::{
    Case, Direction, DisplayEncoder, ImagePlacement, Key, Mods, Point, Query, SecurityPolicy,
    SelectionMode, Terminal, TerminalOptions,
};

fn encode(encoder: &mut DisplayEncoder, source: &mut Terminal) -> Vec<u8> {
    let mut out = b"prefix".to_vec();
    encoder.encode(source, &mut out).unwrap();
    assert_eq!(&out[..6], b"prefix");
    assert!(source.damage().is_empty());
    assert!(out.len() - 6 <= DisplayEncoder::MAX_BYTES);
    out.split_off(6)
}

fn fresh() -> Terminal {
    Terminal::new(Default::default())
}

fn sync(encoder: &mut DisplayEncoder, source: &mut Terminal, viewer: &mut Terminal) -> usize {
    let bytes = encode(encoder, source);
    viewer.apply_display(&bytes).unwrap();
    assert_eq!(
        (viewer.cols(), viewer.rows()),
        (source.cols(), source.rows())
    );
    assert_eq!(viewer.cursor(), source.cursor());
    assert_eq!(viewer.input_modes(), source.input_modes());
    assert_eq!(viewer.reverse_video(), source.reverse_video());
    assert_eq!(viewer.palette(), source.palette());
    assert_eq!(viewer.lines().end, source.lines().end);
    if viewer.display_offset() == 0 {
        assert_eq!(viewer.text(), source.text());
    }
    assert!(viewer.drain_events().next().is_none());
    assert_eq!(viewer.take_output(), None);
    bytes.len()
}

#[test]
fn typing_sends_a_small_patch_and_tracks_render_and_input_modes() {
    let (mut source, mut viewer, mut encoder) = (term(200, 40), fresh(), DisplayEncoder::default());
    source.set_cell_pixel_size(12, 23);
    source.feed(b"\x1b]2;window title\x07\x1b[?1;5;66;1003;1004;1016;2004h\x1b[>31u\x1b[5 q");
    source.feed(b"\x1b[1;3;4:3;38:2::1:2:3;48;5;42;58;5;33m");
    source.feed(&[b'X'; 200]);
    source.feed(b"\x1b[1;101H");
    let full = encode(&mut encoder, &mut source);
    viewer.apply_display(&full).unwrap();
    assert_eq!(viewer.title(), "window title");
    viewer.clear_damage();
    let before = viewer.content_generation();
    source.feed("e\u{301}界".as_bytes());
    let patch = encode(&mut encoder, &mut source);
    assert!(patch.len() < 128, "typing patch: {} bytes", patch.len());
    assert!(fresh().apply_display(&patch).is_err());
    viewer.apply_display(&patch).unwrap();
    assert_eq!(viewer.damage().rows().collect::<Vec<_>>(), [0]);
    assert_ne!(viewer.content_generation(), before);
    assert_eq!(viewer.grapheme(&cell(&viewer, 100, 0)), Some("e\u{301}"));
    assert_eq!(
        common::style(&viewer, 100, 0),
        common::style(&source, 100, 0)
    );
    assert_eq!(viewer.text(), source.text());
    source.feed(b"\x1b]4;42;#bb99ff\x07\x1b]12;#fefeff\x07\x1b[?25l");
    sync(&mut encoder, &mut source, &mut viewer);
    assert!(viewer.damage().is_all());
    for input in [
        "\x1b[?1049h\x1b[>3u\x1b[Halt🔥\x1b[?1000;1006h",
        "\x1b[?2026h\x1b[Hheld",
        "\x1b[?2026l",
        "\x1b[?1049l",
    ] {
        source.feed(input.as_bytes());
        sync(&mut encoder, &mut source, &mut viewer);
        assert!(!viewer.synchronized_output());
    }
    assert_eq!(viewer.input_modes().kitty_flags, 31);
}

#[test]
fn absolute_lines_survive_scrolling_compaction_and_reattachment() {
    let (mut source, mut viewer, mut encoder) = (fresh(), fresh(), DisplayEncoder::default());
    source.resize(96, 4);
    source.set_scrollback_lines(20_000);
    for n in 0..6000 {
        source.feed(format!("output {n}\r\n").as_bytes());
    }
    while source.compact(512) {}
    sync(&mut encoder, &mut source, &mut viewer);
    assert_eq!(viewer.history_len(), DisplayEncoder::MAX_CELLS / 96 - 4);
    assert!(viewer.lines().start > source.lines().start);
    while viewer.compact(512) {}
    viewer.scroll_display(570);
    let line = viewer.viewport_line(0);
    let point = Point { line, col: 0 };
    viewer.select(point, SelectionMode::Line);
    let selected = viewer.selection_text();
    assert_eq!(selected.trim_end(), format!("output {line}"));
    let query = Query::new(&format!("output {line}"), Case::Sensitive).unwrap();
    let before = viewer.text();
    for _ in 0..20 {
        source.feed(b"next\r\n");
        let n = sync(&mut encoder, &mut source, &mut viewer);
        assert!(n < 128, "one-line scroll: {n} bytes");
        assert_eq!(viewer.viewport_line(0), line);
        assert_eq!(viewer.text(), before);
        assert_eq!(viewer.selection_text(), selected);
        assert_eq!(
            viewer
                .search(&query, None, Direction::Forward)
                .unwrap()
                .start,
            point
        );
    }
    let mut reattached = fresh();
    sync(&mut DisplayEncoder::default(), &mut source, &mut reattached);
    reattached.scroll_display(viewer.display_offset() as isize);
    assert_eq!(reattached.text(), before);
    source.clear_history();
    sync(&mut encoder, &mut source, &mut viewer);
    assert_eq!(viewer.history_len(), 0);
    assert_eq!(viewer.display_offset(), 0);
    assert!(viewer.selection().is_none());
}

#[test]
fn wraps_shell_marks_and_resize_follow_the_source() {
    let mut source = run(9, 4, "\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n\x1b]133;C\x07");
    let (mut viewer, mut encoder) = (fresh(), DisplayEncoder::default());
    viewer.set_word_separators(";");
    sync(&mut encoder, &mut source, &mut viewer);
    source.feed("abcdefgh界👩‍💻\r\n\x1b]133;D;23\x07prompt\r\n".as_bytes());
    sync(&mut encoder, &mut source, &mut viewer);
    assert_eq!(viewer.last_command(), source.last_command());
    let command = viewer.last_command().unwrap();
    assert_eq!(command.exit, Some(23));
    assert_eq!(
        viewer.prompt_line(None, Direction::Backward),
        command.prompt
    );
    let query = Query::new("gh界👩‍💻", Case::Sensitive).unwrap();
    assert_eq!(viewer.search_all(&query).len(), 1);
    assert_eq!(viewer.search_all(&query), source.search_all(&query));
    viewer.select(
        Point {
            line: command.output.start,
            col: 0,
        },
        SelectionMode::Line,
    );
    assert_eq!(viewer.selection_text().trim_end(), "abcdefgh界👩‍💻");
    for size in [(9, 6), (6, 3), (16, 5), (8, 2)] {
        source.resize(size.0, size.1);
        sync(&mut encoder, &mut source, &mut viewer);
        assert_eq!(viewer.selection().is_some(), size.0 == 9);
        assert_eq!(viewer.word_separators(), ";");
        assert_eq!(viewer.last_command(), source.last_command());
        assert_eq!(viewer.search_all(&query), source.search_all(&query));
    }
    source.resize(5, 1);
    source.resize(8, 2);
    sync(&mut encoder, &mut source, &mut viewer);
    assert_eq!(viewer.lines(), source.lines());
}

#[test]
fn wrapping_outside_horizontal_margins_and_starting_a_prompt_patch_both_rows() {
    let mut source = run(12, 2, "\x1b[?69h\x1b[2;6s\x1b[2;12HX\x1b[2;12H");
    let (mut viewer, mut encoder) = (fresh(), DisplayEncoder::default());
    sync(&mut encoder, &mut source, &mut viewer);
    source.feed("界".as_bytes());
    sync(&mut encoder, &mut source, &mut viewer);
    assert_eq!(cell(&viewer, 11, 1), cell(&source, 11, 1));

    source.feed(b"\x1bcabcdefghijklX\x1b[2;1H");
    sync(&mut encoder, &mut source, &mut viewer);
    assert!(viewer.viewport_row(0).wrapped());
    source.feed(b"\x1b]133;A\x07");
    sync(&mut encoder, &mut source, &mut viewer);
    assert!(!viewer.viewport_row(0).wrapped());
}

#[test]
fn boundary_excludes_effects_hidden_screens_and_uncommitted_output() {
    let mut source = Terminal::new(TerminalOptions {
        security: SecurityPolicy {
            allow_udk: true,
            ..Default::default()
        },
        ..Default::default()
    });
    source.feed(b"private-screen\x1b[?1049h\x1b[H\x1b]7;file://host/private-directory\x07");
    source.feed(b"\x1b]8;;https://private-link\x07public\x1b]8;;\x07");
    source.feed(b"\x1bP0;1|17/707269766174652d6b6579\x1b\\\x1b]52;c;cHJpdmF0ZS1jbGlw\x07");
    source.feed(b"\x1b]777;notify;private-title;private-body\x07\x1b[6n\x1b[?5522h");
    source.feed(b"\x1b]1337;File=name=cHJpdmF0ZQ==:cHJpdmF0ZS1maWxl\x07");
    source.feed(b"\x1b_Ga=t,f=24,s=1,v=1,i=99;AQID\x1b\\");
    source.feed("\x1b]2;unsafe\u{202e}name\x07\x1b[?2026hprivate-update".as_bytes());
    let mut viewer = fresh();
    let mut encoder = DisplayEncoder::default();
    let frame = encode(&mut encoder, &mut source);
    assert!(!frame.windows(7).any(|b| b == b"private"));
    assert!(!frame.windows(4).any(|b| b == b"\x1b[?2"));
    assert!(source.synchronized_output());
    assert!(source.take_output().is_some());
    assert!(source.drain_events().count() > 0);
    assert_eq!(source.cwd(), Some("/private-directory"));
    assert!(source.hyperlink(&cell(&source, 0, 0)).is_some());
    assert!(source.user_defined_key(Key::F(6), Mods::SHIFT).is_some());
    assert!(source.input_modes().paste_events);
    assert_eq!(source.image_count(), 1);

    viewer.apply_display(&frame).unwrap();
    assert_eq!(viewer.text(), "public");
    assert_eq!(viewer.title(), "");
    assert_eq!(viewer.cwd(), None);
    assert!(viewer.hyperlink(&cell(&viewer, 0, 0)).is_none());
    assert_eq!(viewer.user_defined_key(Key::F(6), Mods::SHIFT), None);
    assert!(!viewer.input_modes().paste_events);
    assert_eq!(viewer.image_count(), 0);
    assert_eq!(viewer.take_output(), None);
    assert!(viewer.drain_events().next().is_none());
    assert!(viewer.take_clipboard_write().is_none());
    assert!(viewer.pending_clipboard_mime_read().is_none());
    assert!(viewer.pending_clipboard_read().is_none());
    assert!(viewer.apply_display(&source.encode_snapshot()).is_err());
    source.feed(b"\x1b[?2026l\r\nhttps://example.test /tmp/file");
    viewer
        .apply_display(&encode(&mut encoder, &mut source))
        .unwrap();
    let at = Point {
        line: viewer.viewport_line(1),
        col: 3,
    };
    assert!(source.detect_at(at, Default::default()).is_some());
    assert!(viewer.detect_at(at, Default::default()).is_none());
    assert!(viewer.detect_viewport(Default::default()).is_empty());
}

fn placements(t: &Terminal) -> Vec<ImagePlacement> {
    let mut result = Vec::new();
    t.image_placements(&mut result);
    result
}

#[test]
fn kitty_projects_only_committed_pixels_and_reuses_them_across_scrolls() {
    let (mut source, mut viewer, mut encoder) = (term(60, 8), fresh(), DisplayEncoder::default());
    let red = "/wAA".repeat(512);
    source.feed(format!("\x1b_Ga=T,f=24,s=32,v=32,i=4,c=8,r=2,m=1;{red}\x1b\\").as_bytes());
    sync(&mut encoder, &mut source, &mut viewer);
    assert_eq!(viewer.image_count(), 0);
    source.feed(format!("\x1b_Gm=0;{red}\x1b\\\x1b_Ga=p,i=4,p=2,z=-1\x1b\\").as_bytes());
    let size = sync(&mut encoder, &mut source, &mut viewer);
    let shown = placements(&viewer);
    assert_eq!(shown, placements(&source));
    assert_eq!(shown.len(), 2);
    assert!(
        (4096..6000).contains(&size),
        "one bitmap, two placements: {size}"
    );
    let id = shown[0].image;
    assert_eq!(
        viewer.image(id).unwrap().rgba,
        [255, 0, 0, 255].repeat(1024)
    );
    source.feed(b"x");
    assert!(sync(&mut encoder, &mut source, &mut viewer) < 128);
    source.feed(b"\r\n\n\n\n\n\n\n\n\n");
    assert!(sync(&mut encoder, &mut source, &mut viewer) < 1024);
    assert!(placements(&viewer).is_empty());
    viewer.scroll_display(isize::MAX);
    assert_eq!(placements(&viewer), shown);
    let mut reattached = fresh();
    sync(&mut DisplayEncoder::default(), &mut source, &mut reattached);
    reattached.scroll_display(isize::MAX);
    assert_eq!(placements(&reattached), shown);
    source.feed(b"\x1b_Ga=d,d=I,i=4\x1b\\");
    assert!(source.image(id).is_none());
    sync(&mut encoder, &mut source, &mut viewer);
    assert!(placements(&viewer).is_empty());
    assert!(viewer.image(id).is_none());
}

#[test]
fn kitty_placeholders_follow_text_and_committed_frame_edits() {
    let (mut source, mut viewer, mut encoder) = (term(40, 5), fresh(), DisplayEncoder::default());
    source.feed(b"\x1b_Ga=T,U=1,f=24,s=1,v=1,i=2,c=1,r=1;/wAA\x1b\\");
    source.feed("\x1b[2;3H\x1b[38;5;2m\u{10eeee}\u{305}\u{305}".as_bytes());
    sync(&mut encoder, &mut source, &mut viewer);
    let id = placements(&viewer)[0].image;
    assert_eq!(placements(&viewer), placements(&source));
    let version = viewer.image(id).unwrap().version;
    let generation = viewer.images_generation();
    source.feed(b"\x1b[3;1Htype");
    assert!(sync(&mut encoder, &mut source, &mut viewer) < 128);
    assert_eq!(viewer.images_generation(), generation);
    source.feed(b"\x1b_Ga=f,i=2,r=1,s=1,v=1,f=24;AP8A\x1b\\");
    sync(&mut encoder, &mut source, &mut viewer);
    let green = viewer.image(id).unwrap();
    assert_ne!(green.version, version);
    assert_eq!(green.rgba, [0, 255, 0, 255]);
    assert_eq!(viewer.animate_images(100), None);
    source.feed(b"\x1b[2;3H ");
    sync(&mut encoder, &mut source, &mut viewer);
    assert!(placements(&viewer).is_empty());
    assert_eq!(viewer.image_count(), 0);
}

#[test]
fn refreshing_an_image_id_with_the_same_owner_version_invalidates_cached_pixels() {
    let mut viewer = fresh();
    let mut last = None;
    for (payload, rgba) in [
        ("/wAA", [255, 0, 0, 255]),
        ("AP8A", [0, 255, 0, 255]),
        ("AAD/", [0, 0, 255, 255]),
    ] {
        let mut source = run(
            20,
            5,
            &format!("\x1b_Ga=T,f=24,s=1,v=1,i=4;{payload}\x1b\\"),
        );
        let mut encoder = DisplayEncoder::default();
        let id = placements(&source)[0].image;
        assert_eq!(source.image(id).unwrap().version, 0);
        sync(&mut encoder, &mut source, &mut viewer);
        let version = viewer.image(id).unwrap().version;
        assert_ne!(last, Some((id, version)));
        last = Some((id, version));
        source.feed(b"\x1b_Ga=p,i=4,p=2\x1b\\");
        sync(&mut encoder, &mut source, &mut viewer);
        let image = viewer.image(id).unwrap();
        assert_eq!(image.rgba, rgba);
        assert_eq!(image.version, version, "moving an image needs no re-upload");
    }
}

#[test]
fn oversized_images_fall_back_to_text_and_oversized_screens_are_refused() {
    let mut source = run(80, 24, "text\x1b[?80h\x1bPq\"1;1;2304;1024#1@\x1b\\");
    let (mut viewer, mut encoder) = (fresh(), DisplayEncoder::default());
    let id = placements(&source)[0].image;
    assert!(source.image(id).unwrap().rgba.len() > 8 << 20);
    assert!(sync(&mut encoder, &mut source, &mut viewer) < 2048);
    assert_eq!(viewer.image_count(), 0);
    assert_eq!(viewer.text(), "text");
    source.resize(1024, 513);
    let mut out = vec![3];
    assert!(encoder.encode(&mut source, &mut out).is_err());
    assert_eq!(out, [3]);
    assert!(
        viewer
            .apply_display(&vec![0; DisplayEncoder::MAX_BYTES + 1])
            .is_err()
    );
}

#[test]
fn fragmented_output_matches_rows_and_scroll_regions() {
    let (mut source, mut viewer, mut encoder) = (term(37, 9), fresh(), DisplayEncoder::default());
    for bytes in [
        streams::ascii(8192, 23),
        streams::sgr_heavy(8192, 44),
        streams::unicode(8192, 56),
        streams::cursor_heavy(8192, 75, 37, 9),
    ] {
        for chunk in bytes.chunks(37) {
            source.feed(chunk);
            sync(&mut encoder, &mut source, &mut viewer);
            for y in 0..source.rows() {
                assert_eq!(
                    viewer.viewport_row(y).wrapped(),
                    source.viewport_row(y).wrapped()
                );
                assert_eq!(viewer.visual_row(y), source.visual_row(y));
            }
        }
    }
}

#[test]
fn recycled_owner_ids_and_many_new_definitions_do_not_change_existing_cells() {
    use std::fmt::Write;
    let (mut source, mut viewer, mut encoder) = (term(128, 2), fresh(), DisplayEncoder::default());
    source.feed("\x1b[3;32m👨‍👩‍👧\x1b[m\r\n".as_bytes());
    let mut burst = String::new();
    for i in 0..520 {
        burst.clear();
        burst.push('\r');
        for x in 0..128 {
            let n = i * 128 + x;
            let mark = |v: u32| char::from_u32(0x300 + v % 100).unwrap();
            write!(
                burst,
                "\x1b[38;2;{};{};{}me{}{}{}",
                n >> 16,
                n >> 8 & 255,
                n & 255,
                mark(n),
                mark(n / 100),
                mark(n / 10_000)
            )
            .unwrap();
        }
        source.feed(burst.as_bytes());
        sync(&mut encoder, &mut source, &mut viewer);
        for y in 0..2 {
            for x in 0..128 {
                assert_eq!(common::style(&source, x, y), common::style(&viewer, x, y));
            }
        }
    }
}

#[test]
fn a_full_cluster_table_falls_back_to_base_characters_without_expanding_the_grid() {
    use std::fmt::Write;
    let mut source = term(256, 64);
    let suffix = format!("{}\u{20dd}", "\u{301}".repeat(28));
    let mut row = String::new();
    for y in 0..64 {
        row.clear();
        for x in 0..256 {
            let n = y * 256 + x;
            let base = if n < 10_000 { 'A' } else { 'B' };
            let mark = |v: u32| char::from_u32(0x300 + v % 100).unwrap();
            write!(row, "{base}{}{}{suffix}", mark(n), mark(n / 100)).unwrap();
        }
        assert_eq!(row.len(), 256 * 64);
        source.feed(row.as_bytes());
    }
    assert_eq!(source.grapheme(&cell(&source, 255, 63)).unwrap().len(), 64);
    let frame = encode(&mut DisplayEncoder::default(), &mut source);
    assert!(frame.len() < 600 << 10);
    let mut viewer = fresh();
    viewer.apply_display(&frame).unwrap();
    assert_eq!(viewer.grapheme(&cell(&viewer, 255, 31)).unwrap().len(), 64);
    assert_eq!(cell(&viewer, 0, 32).char(), Some('A'));
    assert_eq!(cell(&viewer, 255, 63).char(), Some('B'));
}

#[test]
fn truncated_or_trailing_data_never_commits_a_partial_update() {
    let mut source = run(18, 3, "\x1b]2;old\x07before");
    let (mut viewer, mut encoder) = (fresh(), DisplayEncoder::default());
    let full = encode(&mut encoder, &mut source);
    for n in 0..full.len() {
        assert!(viewer.apply_display(&full[..n]).is_err(), "prefix {n}");
    }
    viewer.apply_display(&full).unwrap();
    viewer.clear_damage();
    let generation = viewer.content_generation();
    source.feed(
        "\x1b]2;new\x07\x1b[?2004h\x1b[31m❤️\x1b_Ga=T,f=24,s=2,v=1;/wAAAP8A\x1b\\".as_bytes(),
    );
    let mut patch = encode(&mut encoder, &mut source);
    for n in 0..patch.len() {
        assert!(viewer.apply_display(&patch[..n]).is_err(), "prefix {n}");
    }
    patch.push(0);
    assert!(viewer.apply_display(&patch).is_err());
    assert_eq!(viewer.title(), "old");
    assert_eq!(viewer.text(), "before");
    assert_eq!(viewer.image_count(), 0);
    assert_eq!(viewer.content_generation(), generation);
    assert!(viewer.damage().is_empty());
    assert!(!viewer.input_modes().bracketed_paste);
    patch.pop();
    viewer.apply_display(&patch).unwrap();
    assert_eq!(viewer.title(), "new");
    assert_eq!(viewer.text(), source.text());
    assert_eq!(viewer.image_count(), 1);
}

#[test]
fn invalid_rows_ids_modes_and_image_rectangles_are_refused() {
    let mut source = run(
        20,
        1,
        "\x1b]2;title\x07row-data\x1b[38;2;3;9;27mÉe\u{301}中",
    );
    source.feed(b"\x1b_Ga=T,f=24,i=76,s=1,v=1,C=1;/wAA\x1b\\");
    let full = encode(&mut DisplayEncoder::default(), &mut source);
    let find = |s: &[u8]| full.windows(s.len()).position(|v| v == s).unwrap();
    let text = find(b"row-data");
    let row = text - 12;
    let style = text + 8;
    let cluster = find("e\u{301}".as_bytes());
    let image = full.len() - 64 - 5 - 4;
    let mut viewer = fresh();
    viewer.apply_display(&full).unwrap();
    let before = viewer.content_generation();
    let mut reject = |index: usize, data: &[u8]| {
        let mut bad = full.clone();
        bad[index..index + data.len()].copy_from_slice(data);
        assert!(
            viewer.apply_display(&bad).is_err(),
            "offset {index}: {data:?}"
        );
    };
    reject(0, b"VT");
    reject(4, &[2]);
    reject(5, &[0, 0]);
    reject(10, &u64::MAX.to_le_bytes());
    reject(18, &u16::MAX.to_le_bytes());
    reject(20, &20u16.to_le_bytes());
    reject(22, &1u16.to_le_bytes());
    reject(24, &[3]);
    reject(25, &[2]);
    reject(40, &1007u16.to_le_bytes());
    reject(42, &1017u16.to_le_bytes());
    reject(44, &[3]);
    reject(45, &[32]);
    reject(find(b"title"), b"\x1b");
    reject(row, &[1]);
    reject(row + 2, &[21]);
    reject(row + 4, &0x8000u16.to_le_bytes());
    reject(row + 7, &[4]);
    reject(row + 8, &[42]);
    reject(text, b"\x07");
    reject(style, &[0x90]);
    reject(style + 1, &[2]);
    reject(style + 3, &[3]);
    reject(style + 9, &0x600u16.to_le_bytes());
    reject(style + 11, &0xd800u32.to_le_bytes());
    reject(cluster - 3, &1u16.to_le_bytes());
    reject(cluster, &[0xff]);
    reject(cluster, b"abc");
    reject(cluster + 3, &[0xc0]);
    reject(image - 2, &513u16.to_le_bytes());
    reject(image + 16, &i32::MIN.to_le_bytes());
    reject(image + 24, &[0, 0]);
    for n in [f32::NAN, f32::INFINITY, f32::MIN_POSITIVE, -1.0, 0.0] {
        reject(image + 40, &n.to_le_bytes());
        reject(image + 56, &n.to_le_bytes());
    }
    reject(image + 64, &[1]);
    reject(image + 65, &u16::MAX.to_le_bytes());
    assert_eq!(viewer.content_generation(), before);
    assert_eq!(viewer.text(), source.text());
    assert_eq!(placements(&viewer), placements(&source));
}

#[test]
fn replacement_cannot_leave_a_selection_outside_the_new_screen() {
    let mut source = run(20, 3, "line");
    let full = encode(&mut DisplayEncoder::default(), &mut source);
    let mut viewer = fresh();
    let mut distant = full.clone();
    distant[10..18].copy_from_slice(&(1u64 << 48).to_le_bytes());
    viewer.apply_display(&distant).unwrap();
    viewer.select(
        Point {
            line: viewer.viewport_line(0),
            col: 0,
        },
        SelectionMode::Word,
    );
    assert_eq!(viewer.selection_text(), "line");
    viewer.apply_display(&full).unwrap();
    assert!(viewer.selection().is_none());
}

#[test]
fn a_bad_second_pane_leaves_the_first_pane_and_its_base_untouched() {
    let (mut first, mut second) = (fresh(), fresh());
    let mut source = run(12, 2, "old");
    let mut encoder = DisplayEncoder::default();
    first
        .apply_display(&encode(&mut encoder, &mut source))
        .unwrap();
    first.clear_damage();
    let generation = first.content_generation();
    source.feed(
        "\x1b]2;new\x07\x1b[?1004h\x1b[31me\u{301}界\x1b_Ga=T,s=1,v=1,f=24;/wAA\x1b\\".as_bytes(),
    );
    let patch = encode(&mut encoder, &mut source);
    let mut full = encode(&mut DisplayEncoder::default(), &mut run(21, 5, "pane two"));
    full.push(1);
    for invalid in [&patch[..], &full[..]] {
        assert!(
            Terminal::apply_displays(&mut [(&mut first, &patch), (&mut second, invalid)]).is_err()
        );
        assert_eq!(first.text(), "old");
        assert_eq!(first.content_generation(), generation);
        assert!(first.damage().is_empty());
        assert_eq!(first.image_count(), 0);
        assert_eq!(first.title(), "");
        assert!(!first.input_modes().focus_events);
        assert_eq!(second.text(), "");
    }
    full.pop();
    Terminal::apply_displays(&mut [(&mut first, &patch), (&mut second, &full)]).unwrap();
    assert_eq!(first.text(), source.text());
    assert_eq!(first.image_count(), 1);
    assert_eq!(first.title(), "new");
    assert_eq!(second.text(), "pane two");
    assert_eq!((second.cols(), second.rows()), (21, 5));
}

#[test]
fn display_batches_bound_pane_count_and_combined_wire_bytes() {
    let small = encode(&mut DisplayEncoder::default(), &mut run(10, 1, "small"));
    let mut panes: Vec<_> = (0..17).map(|_| fresh()).collect();
    let mut updates: Vec<_> = panes.iter_mut().map(|p| (p, small.as_slice())).collect();
    assert!(Terminal::apply_displays(&mut updates).is_err());
    assert!(updates.iter().all(|(t, _)| t.text().is_empty()));
    Terminal::apply_displays(&mut updates[..16]).unwrap();
    assert!(updates[..16].iter().all(|(t, _)| t.text() == "small"));

    let mut source = run(40, 3, "big\x1b[?80h\x1bPq\"1;1;2048;1024#1@\x1b\\");
    let big = encode(&mut DisplayEncoder::default(), &mut source);
    assert!(big.len() > 8 << 20);
    let mut updates: Vec<_> = panes
        .iter_mut()
        .take(4)
        .map(|p| (p, big.as_slice()))
        .collect();
    assert!(Terminal::apply_displays(&mut updates).is_err());
    assert!(updates.iter().all(|(t, _)| t.text() == "small"));
}

#[test]
fn a_reset_cannot_retarget_a_selection_to_new_text_at_the_same_history_line() {
    let mut source = run(18, 3, "cafe\u{301}\r\none\r\ntwo\r\nthree");
    let (mut viewer, mut encoder) = (fresh(), DisplayEncoder::default());
    sync(&mut encoder, &mut source, &mut viewer);
    let at = Point { line: 0, col: 1 };
    viewer.select(at, SelectionMode::Word);
    assert_eq!(viewer.selection_text(), "cafe\u{301}");
    assert!(viewer.line_viewport_row(at.line).is_none());
    source.feed("\x1bccafe\u{302}\r\none\r\ntwo\r\nthree".as_bytes());
    sync(&mut encoder, &mut source, &mut viewer);
    assert!(viewer.selection().is_none());
    assert!(viewer.selection_text().is_empty());

    viewer.select(Point { line: 3, col: 1 }, SelectionMode::Word);
    viewer.scroll_display(1);
    source.feed(b"\rother");
    sync(&mut encoder, &mut source, &mut viewer);
    assert!(
        viewer.selection().is_none(),
        "offscreen patch changed selected text"
    );
}

#[test]
fn zero_width_scalars_cannot_be_standalone_display_cells() {
    let mut source = run(15, 2, "visibleÉ");
    let frame = encode(&mut DisplayEncoder::default(), &mut source);
    let start = frame.windows(8).position(|s| s == b"visible\x80").unwrap() + 8;
    for cp in [0x202eu32, 0xad, 0x301, 0x200d, 0xfe0f] {
        let mut bad = frame.clone();
        bad[start..start + 4].copy_from_slice(&cp.to_le_bytes());
        assert!(fresh().apply_display(&bad).is_err(), "U+{cp:04X}");
    }

    let mut source = run(
        24,
        2,
        "\x1b]66;w=1;\u{202e}\x07\x1b]66;w=2;\u{301}\x07e\u{301}👩‍💻",
    );
    assert_eq!(cell(&source, 0, 0).char(), Some('\u{202e}'));
    let mut viewer = fresh();
    viewer
        .apply_display(&encode(&mut DisplayEncoder::default(), &mut source))
        .unwrap();
    assert_eq!(viewer.text(), "��e\u{301}👩‍💻");
    assert_eq!(viewer.cursor(), source.cursor());
}

#[test]
fn compacting_each_display_commit_preserves_the_next_history_patch() {
    let (mut source, mut viewer, mut encoder) = (term(32, 6), fresh(), DisplayEncoder::default());
    source.set_scrollback_lines(1000);
    let query = Query::new("item", Case::Sensitive).unwrap();
    let mut n = 0;
    for count in [1600, 1, 670, 13, 900, 1100] {
        for _ in 0..count {
            source.feed(format!("\x1b[32mitem {n} ❤️\x1b[m\r\n").as_bytes());
            n += 1;
        }
        while source.compact(57) {}
        sync(&mut encoder, &mut source, &mut viewer);
        while viewer.compact(43) {}
        assert_eq!(viewer.lines(), source.lines());
        assert_eq!(viewer.search_all(&query), source.search_all(&query));
        for line in viewer.lines() {
            let old = source.line_row(line).unwrap();
            let new = viewer.line_row(line).unwrap();
            assert_eq!(old.cells().len(), new.cells().len());
            for (a, b) in old.cells().iter().zip(new.cells()) {
                assert_eq!(a.char(), b.char(), "line {line}");
                assert_eq!(source.grapheme(a), viewer.grapheme(b));
                assert_eq!(source.style(a.style()), viewer.style(b.style()));
            }
        }
    }
}

#[test]
fn many_relative_placements_share_one_virtual_parent_without_capping_local_rendering() {
    let mut source = run(
        1024,
        6,
        "\x1b_Ga=T,f=24,s=1,v=1,i=42,p=1,U=1,c=1,r=1,q=2;/wAA\x1b\\",
    );
    for p in 2..=1025 {
        source.feed(format!("\x1b_Ga=p,i=42,p={p},P=42,Q=1,H=2,V=1,z=1,q=2\x1b\\").as_bytes());
    }
    source.feed(b"\x1b[38;5;42m");
    source.feed("\u{10eeee}\u{305}\u{305} ".repeat(512).as_bytes());
    let (mut viewer, mut encoder) = (fresh(), DisplayEncoder::default());
    sync(&mut encoder, &mut source, &mut viewer);
    let all = placements(&source);
    assert_eq!(all.len(), 512 + 1024);
    let projected = placements(&viewer);
    assert_eq!(projected, all[all.len() - 512..]);
    assert!(projected.iter().all(|p| (p.x, p.y) == (2, 1)));
    source.feed(b"\x1b_Ga=p,i=42,p=2,P=42,Q=1,H=4,V=3,z=2,q=2\x1b\\");
    sync(&mut encoder, &mut source, &mut viewer);
    let all = placements(&source);
    assert_eq!(placements(&viewer), all[all.len() - 512..]);
    assert_eq!(all.last().unwrap().placement, 2);
}
