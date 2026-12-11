//! Arbitrary input never panics and keeps the screen model consistent.

mod common;

#[test]
fn full_margin_scroll_unicode_colors_and_large_screen_repeat() {
    let mut t = common::term(256, 256);
    t.feed(b"a\x1b[3b");
    assert_eq!(t.cursor().x, 4);
    t.feed("\x1b]4;1;#éa\x07\x1b]1337;SetColors=fg=éa\x07".as_bytes());
    t.feed(b"\x1b[?69h\x1b[2;4s\x1b[256S");
    assert_eq!(common::cell(&t, 0, 0).char(), Some('a'));
    assert!(common::cell(&t, 1, 0).is_empty());
}

#[test]
fn growing_pulls_from_history_above_u16_max() {
    let mut t = termy_engine::Terminal::new(termy_engine::TerminalOptions {
        cols: 10,
        rows: 5,
        scrollback_lines: 65536,
        ..Default::default()
    });
    t.feed(&b"a\r\n".repeat(65540));
    assert_eq!(t.history_len(), 65536);
    t.resize(10, 10);
    assert_eq!(t.history_len(), 65531);
    assert_eq!(t.cursor().y, 9);
}

#[path = "common/streams.rs"]
mod streams;

use common::*;
use streams::Rng;
use termy_engine::{CellFlags, Terminal};

fn check_invariants(t: &Terminal) {
    let c = t.cursor();
    assert!(
        c.x < t.cols() && c.y < t.rows(),
        "cursor {c:?} outside {}x{}",
        t.cols(),
        t.rows()
    );
    assert!(t.display_offset() <= t.history_len());
    if t.display_offset() == 0 && t.viewport_row(c.y).line_size().is_double() {
        assert!(
            c.x < (t.cols() / 2).max(1),
            "cursor {c:?} past a double row's half"
        );
    }
    for y in 0..t.rows() {
        let row = t.viewport_row(y);
        assert_eq!(row.cols(), t.cols());
        let cells = row.cells();
        assert!(cells.len() <= t.cols() as usize);
        for (x, cell) in cells.iter().enumerate() {
            let flags = cell.flags();
            if flags.contains(CellFlags::WIDE) {
                let next = row.cell(x as u16 + 1);
                assert!(
                    next.flags().contains(CellFlags::WIDE_SPACER),
                    "wide cell without spacer at {x},{y}"
                );
            }
            if flags.contains(CellFlags::WIDE_SPACER) {
                assert!(
                    x > 0 && cells[x - 1].flags().contains(CellFlags::WIDE),
                    "orphan spacer at {x},{y}"
                );
            }
            if flags.contains(CellFlags::GRAPHEME) {
                assert!(t.grapheme(cell).is_some_and(|g| !g.is_empty()));
            }
            let _ = t.style(cell.style());
            let _ = t.hyperlink(cell);
        }
    }
    let _ = t.text();
    let mut placements = Vec::new();
    t.image_placements(&mut placements);
    assert!(placements.windows(2).all(|w| w[0].z <= w[1].z));
    for p in &placements {
        let img = t.image(p.image).expect("a placement shows a stored image");
        assert_eq!(img.rgba.len(), img.width as usize * img.height as usize * 4);
    }
}

/// Bytes drawn mostly from control-sequence building blocks.
fn noise(rng: &mut Rng, len: usize) -> Vec<u8> {
    const PIECES: &[&[u8]] = &[
        b"\x1b[",
        b"\x1b]",
        b"\x1bP",
        b"\x1b",
        b"\x1b(0",
        b"\x1b#8",
        b"\x1b#6",
        b"\x1b#3",
        b"\x1b#5",
        b"\x1b[?40h",
        b"\x1b[?3h",
        b"\x1b[?3l",
        b"\x1b[8;5;7t",
        b"\x1b[132$|",
        b"\x1b7",
        b"\x1b8",
        b"\x1bM",
        b"\x1bD",
        b"\x1bc",
        b";",
        b":",
        b"?",
        b">",
        b"$",
        b" ",
        b"\"",
        b"!",
        b"0",
        b"1",
        b"2",
        b"4",
        b"7",
        b"9",
        b"38",
        b"48",
        b"69",
        b"1049",
        b"2004",
        b"m",
        b"H",
        b"J",
        b"K",
        b"L",
        b"M",
        b"P",
        b"@",
        b"X",
        b"r",
        b"s",
        b"h",
        b"l",
        b"q",
        b"u",
        b"t",
        b"b",
        b"\x07",
        b"\x08",
        b"\t",
        b"\r",
        b"\n",
        b"\x0e",
        b"\x0f",
        b"\x18",
        b"\x1b\\",
        "中".as_bytes(),
        "e\u{301}".as_bytes(),
        "👨‍👩‍👧".as_bytes(),
        "❤\u{fe0f}".as_bytes(),
        "\u{1f1e9}".as_bytes(),
        b"\xff",
        b"\xe4\xb8",
        b"abc",
        b"xyz ",
        b"8;;http://x",
        b"52;c;aGk=",
        b"4;1;?",
        b"\x1b[?2l",
        b"\x1bY",
        b"\x1b<",
        b"\x1b_G",
        b"a=T,f=24,s=2,v=2,i=1;",
        b"a=T,f=24,s=2,v=2,c=3,r=2,U=1,i=2;",
        b"a=p,i=1,p=2,P=1,Q=0,H=1,V=-1,z=-1",
        b"a=d,d=A",
        b"a=f,i=1,f=24,s=2,v=2,z=40;",
        b"a=a,i=1,s=3,v=1",
        b"m=1;",
        b"/wAAAP8AAAD/AAAA",
        b"\x1bPq",
        b"\x1bP0;1q",
        b"#1;2;100;0;0#1!20~-",
        b"\"1;1;30;30",
        "\u{10EEEE}\u{305}\u{30D}".as_bytes(),
        b"\x1b[38;5;2m",
        b"\x1b[?80h",
        b"\x1b]1337;File=inline=1;width=3:",
        b"\x1b]1337;MultipartFile=inline=1",
        b"\x1b]1337;FilePart=R0lGODlh",
        b"\x1b]1337;FileEnd",
        b"\x1b]66;w=2;",
        b"\x1b]66;w=1;",
        b"\x1b]66;s=2:w=5;",
        b"\x1b]66;w=2:c=1;",
        b"\x1b[?45h",
        b"\x1b[?1045h",
        b"\x1b9",
        b"\x1b6",
        b"\x1bP1$t3;9;1;@;@;H;0;0;@;BBBB",
        b"\x1b[1'z",
        b"\x1b[2$w",
        b"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+P+/HgAFhAJ/wlseKgAAAABJRU5ErkJggg==",
    ];
    let mut out = Vec::with_capacity(len + 16);
    while out.len() < len {
        if rng.below(8) == 0 {
            out.push(rng.next() as u8);
        } else {
            out.extend_from_slice(PIECES[rng.below(PIECES.len() as u64) as usize]);
        }
    }
    out
}

/// Rounds of random input; raise with `TERMY_FUZZ_ROUNDS` for longer local runs.
fn rounds() -> u64 {
    std::env::var("TERMY_FUZZ_ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(300)
}

#[test]
fn random_input_keeps_invariants() {
    let mut rng = Rng(0x2545_f491_4f6c_dd1d ^ rounds());
    for _ in 0..rounds() {
        let cols = 1 + rng.below(30) as u16;
        let rows = 1 + rng.below(12) as u16;
        let mut t = term(cols, rows);
        for _ in 0..8 {
            let len = rng.below(600) as usize;
            let input = noise(&mut rng, len);
            t.feed(&input);
            check_invariants(&t);
            match rng.below(8) {
                0 => t.resize(1 + rng.below(30) as u16, 1 + rng.below(12) as u16),
                1 => t.scroll_display(rng.below(20) as isize - 10),
                2 => t.set_cell_pixel_size(1 + rng.below(20) as u16, 1 + rng.below(40) as u16),
                3 => {
                    let _ = t.animate_images(rng.below(100_000));
                }
                4 => t.set_utf8(rng.below(4) != 0),
                _ => {}
            }
            check_invariants(&t);
            let _ = t.take_output();
            let _ = t.drain_events().count();
        }
    }
}

#[test]
fn eight_bit_controls_split_anywhere() {
    // Without UTF-8, C1 bytes act as ESC sequences wherever a feed splits them.
    let mut rng = Rng(0x7f4a_7c15_9e37_79b9);
    for _ in 0..rounds() / 4 {
        let (cols, rows) = (2 + rng.below(20) as u16, 1 + rng.below(6) as u16);
        let len = rng.below(300) as usize;
        let mut input = noise(&mut rng, len);
        for b in input.iter_mut() {
            if rng.below(8) == 0 {
                *b = 0x80 + rng.below(0x80) as u8;
            }
        }
        let options = termy_engine::TerminalOptions {
            cols,
            rows,
            utf8: false,
            ..Default::default()
        };
        let mut whole = Terminal::new(options.clone());
        whole.feed(&input);
        let mut split = Terminal::new(options);
        let mut rest = &input[..];
        while !rest.is_empty() {
            let n = (1 + rng.below(8) as usize).min(rest.len());
            split.feed(&rest[..n]);
            rest = &rest[n..];
        }
        check_invariants(&whole);
        assert_eq!(grid(&whole), grid(&split), "{input:?}");
        assert_eq!(pos(&whole), pos(&split), "{input:?}");
        assert_eq!(whole.take_output(), split.take_output(), "{input:?}");
    }
}

#[test]
fn uniform_random_bytes_never_panic() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut t = term(40, 10);
    for _ in 0..200 {
        let input: Vec<u8> = (0..rng.below(4096)).map(|_| rng.next() as u8).collect();
        t.feed(&input);
        check_invariants(&t);
    }
}

#[test]
fn realistic_streams_replay_cleanly() {
    let streams = [
        streams::ascii(200_000, 1),
        streams::sgr_heavy(200_000, 2),
        streams::unicode(200_000, 3),
        streams::cursor_heavy(200_000, 4, 80, 24),
    ];
    for stream in &streams {
        let mut t = term(80, 24);
        for chunk in stream.chunks(4093) {
            t.feed(chunk);
        }
        check_invariants(&t);
        for (cols, rows) in [(33, 10), (120, 40), (7, 3), (80, 24)] {
            t.resize(cols, rows);
            check_invariants(&t);
        }
        t.scroll_display(50);
        check_invariants(&t);
    }
}

#[test]
fn reflow_round_trip_preserves_text() {
    let stream = streams::unicode(20_000, 7);
    let mut t = Terminal::new(termy_engine::TerminalOptions {
        cols: 50,
        rows: 10,
        scrollback_lines: 10_000,
        ..Default::default()
    });
    t.feed(&stream);
    let before = full_text(&mut t);
    for cols in [13, 7, 31, 80, 50] {
        t.resize(cols, 10);
        check_invariants(&t);
    }
    assert_eq!(full_text(&mut t), before);
    assert!(t.history_len() > 0);
}

/// All history plus the screen with soft wraps joined.
fn full_text(t: &mut Terminal) -> String {
    let n = t.history_len();
    t.scroll_display(n as isize);
    let mut out = String::new();
    let mut y = 0;
    loop {
        let row = t.viewport_row(y);
        for cell in row.cells() {
            if cell
                .flags()
                .intersects(CellFlags::WIDE_SPACER.union(CellFlags::WRAP_SPACER))
            {
                continue;
            }
            match t.grapheme(cell) {
                Some(g) => out.push_str(g),
                None => out.push(cell.char().unwrap_or(' ')),
            }
        }
        if !row.wrapped() {
            let trimmed = out.trim_end_matches(' ').len();
            out.truncate(trimmed);
            out.push('\n');
        }
        if y + 1 < t.rows() {
            y += 1;
        } else if t.display_offset() > 0 {
            t.scroll_display(-1);
        } else {
            break;
        }
    }
    out.trim_end_matches('\n').to_owned()
}

#[test]
fn bulk_and_bytewise_feeding_agree() {
    // Whole feeds take the batched UTF-8 and ASCII paths; byte-at-a-time feeds
    // decode one character at a time. Both must build the same screen.
    const PIECES: &[&str] = &[
        "a",
        "bc ",
        "中",
        "文字",
        "e\u{301}",
        "\u{301}",
        "\u{200d}",
        "\u{1f468}",
        "\u{1f469}",
        "\u{fe0f}",
        "\u{fe0e}",
        "\u{2764}",
        "\u{1f1e9}",
        "\u{1f1f0}",
        "\u{1f3fd}",
        "\u{261d}",
        "\u{1100}\u{1161}",
        "\u{1100}",
        "\u{ac00}",
        "\u{11a8}",
        "\u{d4e}",
        "\u{600}",
        "\u{915}",
        "\u{94d}",
        "\u{93f}",
        "\u{200c}",
        "\u{e33}",
        "\u{ad}",
        "ｆ",
        "\u{200b}",
        "\u{85}",
        "\r\n",
        "\x1b[3G",
        "\x1b[1;31m",
        "\x1b[m",
        "\x1b[4h",
        "\x1b[4l",
        "\x1b(0",
        "\x1b(B",
        "\x1b[?7l",
        "\x1b[?7h",
        "\x1b#6",
        "\x1b#5",
        "\x1b[2M",
        "\t",
        "\x08",
    ];
    let mut rng = Rng(0x51_7cc1_b727_220a);
    for _ in 0..rounds() {
        let cols = 2 + rng.below(12) as u16;
        let rows = 1 + rng.below(4) as u16;
        let input: String = (0..rng.below(60))
            .map(|_| PIECES[rng.below(PIECES.len() as u64) as usize])
            .collect();
        let mut whole = term(cols, rows);
        whole.feed(input.as_bytes());
        let mut bytewise = term(cols, rows);
        for b in input.bytes() {
            bytewise.feed(&[b]);
        }
        assert_eq!(grid(&whole), grid(&bytewise), "{input:?} at {cols}x{rows}");
        assert_eq!(pos(&whole), pos(&bytewise), "{input:?} at {cols}x{rows}");
        for y in 0..rows {
            for x in 0..cols {
                assert_eq!(
                    cell(&whole, x, y).flags(),
                    cell(&bytewise, x, y).flags(),
                    "{input:?} cell {x},{y}"
                );
            }
        }
    }
}

#[test]
fn repeated_clusters_match_bytewise_feeding() {
    // Repeats come from the cluster memo once seen; feeding in random chunks
    // also cuts clusters at feed boundaries.
    const PIECES: &[&str] = &[
        "e\u{301}",
        "e\u{301}\u{302}",
        "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}",
        "\u{1f468}\u{200d}\u{1f469}",
        "\u{1f468}\u{200d}a",
        "\u{1f1e9}\u{1f1f0}",
        "\u{1f1e9}\u{1f1f0}\u{1f1f8}",
        "\u{2764}\u{fe0f}",
        "\u{231a}\u{fe0e}",
        "a\u{fe0f}",
        "\u{261d}\u{1f3fd}",
        "1\u{fe0f}\u{20e3}",
        "\u{1100}\u{1161}\u{11a8}",
        "\u{1100}\u{1100}\u{ac00}",
        "\u{915}\u{94d}\u{937}",
        "\u{915}\u{94d}\u{200d}\u{937}\u{94d}\u{92e}\u{93f}",
        "\u{915}\u{94d}",
        "\u{915}\u{94d}\u{93c}\u{937}",
        "\u{d4e}\u{d15}",
        "\u{d4e}",
        "x\u{600}1",
        "\u{e19}\u{e49}\u{e33}",
        "a\u{200b}\u{93f}",
        "中",
        "x",
        " ",
        "\r\n",
    ];
    let mut rng = Rng(0x2f6e_2b1a_9c4d_0e37);
    for _ in 0..rounds() / 100 + 1 {
        let cols = 3 + rng.below(12) as u16;
        let input: String = (0..400)
            .map(|_| PIECES[rng.below(PIECES.len() as u64) as usize])
            .collect();
        let mut chunked = term(cols, 3);
        let mut rest = input.as_bytes();
        while !rest.is_empty() {
            let n = (1 + rng.below(40) as usize).min(rest.len());
            chunked.feed(&rest[..n]);
            rest = &rest[n..];
        }
        let mut bytewise = term(cols, 3);
        for b in input.bytes() {
            bytewise.feed(&[b]);
        }
        assert_eq!(
            full_text(&mut chunked),
            full_text(&mut bytewise),
            "{input:?} at {cols}"
        );
        assert_eq!(pos(&chunked), pos(&bytewise), "{input:?} at {cols}");
        for y in 0..3 {
            for x in 0..cols {
                assert_eq!(
                    cell(&chunked, x, y).flags(),
                    cell(&bytewise, x, y).flags(),
                    "{input:?} cell {x},{y} at {cols}"
                );
            }
        }
    }
}

#[test]
fn crafted_hyperlinks_do_not_collide() {
    // In each group of four 8-byte words, byte 7 is '!' in all four or 'a' in
    // all four. Those strings have one FxHash for every multiplier, so with it
    // each new link compared against all the others.
    let crafted = |v: usize| {
        let mut uri = Vec::new();
        for group in 0..12 {
            for word in 0..4u8 {
                let mut bytes = *b"x/abcde!";
                bytes[1] = b'0' + word;
                if v >> group & 1 == 1 {
                    bytes[7] = b'a';
                }
                uri.extend_from_slice(&bytes);
            }
        }
        uri
    };
    let plain = |v: usize| {
        let mut uri = crafted(0);
        let n = uri.len();
        uri[n - 16..].copy_from_slice(format!("{v:016}").as_bytes());
        uri
    };
    let time = |uri: &dyn Fn(usize) -> Vec<u8>| {
        let mut input = Vec::new();
        for v in 0..4000 {
            input.extend_from_slice(b"\x1b]8;;");
            input.extend_from_slice(&uri(v));
            input.extend_from_slice(b"\x1b\\X");
        }
        let mut t = Terminal::new(termy_engine::TerminalOptions {
            cols: 200,
            rows: 50,
            scrollback_lines: 1000,
            ..Default::default()
        });
        let start = std::time::Instant::now();
        t.feed(&input);
        assert!(t.hyperlink(&cell(&t, 0, 0)).is_some());
        start.elapsed()
    };
    // Best of three, so a busy machine doesn't decide it.
    let best = |uri: &dyn Fn(usize) -> Vec<u8>| (0..3).map(|_| time(uri)).min().unwrap();
    let (plain, crafted) = (best(&plain), best(&crafted));
    assert!(
        crafted < plain * 5,
        "crafted links {crafted:?}, plain links {plain:?}"
    );
}
