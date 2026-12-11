use termy_engine::{ClipboardPolicy, ClipboardRead, SnapshotError, Terminal, TerminalOptions};

fn term() -> Terminal {
    let mut t = Terminal::new(TerminalOptions {
        cols: 30,
        rows: 8,
        scrollback_lines: 1200,
        ..Default::default()
    });
    t.set_cell_pixel_size(10, 20);
    t
}

fn compare(a: &mut Terminal, b: &mut Terminal) {
    assert_eq!(a.take_output(), b.take_output());
    assert_eq!(
        a.drain_events().collect::<Vec<_>>(),
        b.drain_events().collect::<Vec<_>>()
    );
    assert_eq!(a.text(), b.text());
    assert_eq!(a.cursor(), b.cursor());
    assert_eq!(a.input_modes(), b.input_modes());
    assert_eq!(a.palette(), b.palette());
    assert_eq!(a.lines(), b.lines());
    assert_eq!(a.display_offset(), b.display_offset());
    let (mut pa, mut pb) = (Vec::new(), Vec::new());
    a.image_placements(&mut pa);
    b.image_placements(&mut pb);
    assert_eq!(pa, pb);
    for p in pa {
        assert_eq!(
            a.image(p.image).unwrap().rgba,
            b.image(p.image).unwrap().rgba
        );
    }
    let left = a.snapshot().unwrap();
    let right = b.snapshot().unwrap();
    if left != right {
        let at = left
            .iter()
            .zip(&right)
            .enumerate()
            .skip(24)
            .find(|(_, (a, b))| a != b);
        panic!(
            "state differs at {at:?}; lengths {}, {}",
            left.len(),
            right.len()
        );
    }
}

fn checkpoint(t: &mut Terminal) -> Terminal {
    t.take_output();
    t.drain_events().for_each(drop);
    let bytes = t.snapshot().unwrap();
    let mut b = Terminal::from_snapshot(&bytes).unwrap();
    assert!(b.damage().is_all());
    compare(t, &mut b);
    b
}

#[test]
fn every_stream_split() {
    let bytes = concat!(
        "\x1b]2;one\x07\x1b[22t\x1b]2;two\x07\x1b]7;file://host/tmp\x07",
        "\x1b]4;2;#112233\x1b\\\x1b[1;2;4,|\x1bP$q1,|\x1b\\\x1b[1;38:2::9:8:7m\x1b[#{",
        "\x1b]8;id=tag;https://example.org\x1b\\🧑‍🚀e\u{301}中\x1b]8;;\x07",
        "\x1b[>3u\x1b[>5u\x1b[?1006h\x1b[?1002h\x1b[?2004h",
        "\x1b[2;6r\x1b[3g\x1bH\x1b(0q\x1b7\x1b[?1049h\x1b[>9u",
        "\x1b[?2026hxy\x1b[1;32mred\x1b[?2026l\x1bP$qm\x1b\\",
        "\x1bP+q544e\x1b\\\x1b[?1049l\x1b8\tq\x1b[#}\x1b[<u\x1b[23t\x1b[6n"
    )
    .as_bytes();
    for i in 0..=bytes.len() {
        let mut t = term();
        t.feed(&bytes[..i]);
        let mut b = checkpoint(&mut t);
        for rest in bytes[i..].chunks(7) {
            t.feed(rest);
            b.feed(rest);
        }
        compare(&mut t, &mut b);
    }
}

#[test]
fn cold_history_and_both_screens_survive_reflow_and_eviction() {
    let mut t = term();
    for n in 0..1600 {
        t.feed(format!("\x1b]133;A\x07{n} \x1b[3{}m∑ 👩‍💻\x1b]133;D;0\x07\r\n", n % 8).as_bytes());
    }
    t.compact(usize::MAX);
    t.scroll_display(1150);
    let mut b = checkpoint(&mut t);
    for a in [&mut t, &mut b] {
        a.scroll_display(-2000);
        a.feed(b"\x1b[?1049halternate");
    }
    compare(&mut t, &mut b);
    let mut b = checkpoint(&mut t);
    for a in [&mut t, &mut b] {
        a.resize(12, 12);
        a.feed(b"\x1b[?1049lmore\r\n");
        a.feed(&b"test\r\n".repeat(1000));
    }
    compare(&mut t, &mut b);
}

#[test]
fn hidden_columns_selection_and_wrap_pending() {
    use termy_engine::{Point, SelectionMode};
    let mut a = term();
    a.feed(b"123456789012345678901234567890\x1b#6");
    a.select(Point { line: 0, col: 2 }, SelectionMode::Block);
    a.select_to(Point { line: 0, col: 4 });
    let mut b = checkpoint(&mut a);
    assert_eq!(b.selection_text(), "345");
    for t in [&mut a, &mut b] {
        t.feed(b"\x1b#5");
    }
    assert_eq!(b.text(), "123456789012345678901234567890");
    compare(&mut a, &mut b);
    a.feed(b"\r123456789012345678901234567890");
    let mut b = checkpoint(&mut a);
    for t in [&mut a, &mut b] {
        t.feed(b"X");
    }
    assert_eq!(b.cursor().y, 1);
    compare(&mut a, &mut b);
}

#[test]
fn host_limits_and_privileged_inflight_transfers() {
    use termy_engine::{Key, Mods};
    let mut source = term();
    source.set_regis_reports(true);
    let mut security = source.security_policy();
    security.allow_udk = true;
    source.set_security_policy(security);
    source.feed(b"\x1bP0;0|17/41");
    let bytes = source.snapshot().unwrap();
    let mut allowed = term();
    allowed.set_security_policy(security);
    allowed.restore(&bytes).unwrap();
    let mut denied = Terminal::from_snapshot(&bytes).unwrap();
    for t in [&mut allowed, &mut denied] {
        t.feed(b"42\x1b\\\x1bP0pR(P)\x1b\\");
        assert!(t.take_output().is_none());
    }
    assert_eq!(
        allowed.user_defined_key(Key::F(6), Mods::SHIFT),
        Some(&b"AB"[..])
    );
    assert_eq!(denied.user_defined_key(Key::F(6), Mods::SHIFT), None);

    let mut restricted = Terminal::new(TerminalOptions {
        link_budget: 0,
        image_memory_limit: 0,
        ..Default::default()
    });
    let mut a = term();
    a.feed(b"\x1b]8;;https://example.org\x1b\\hello");
    assert_eq!(
        restricted.restore(&a.snapshot().unwrap()),
        Err(SnapshotError::Limit)
    );
    let mut image = term();
    image.feed(b"\x1b_Ga=T,i=9,f=32,s=1,v=1;AAD//w==\x1b\\");
    assert_eq!(
        restricted.restore(&image.snapshot().unwrap()),
        Err(SnapshotError::Limit)
    );
    assert_eq!(restricted.image_count(), 0);
}

#[test]
fn unfinished_clipboard_write_respects_target_permissions() {
    let mut source = term();
    source.feed(
        b"\x1b]5522;type=write:id=q;\x1b\\\x1b]5522;type=wdata:mime=dGV4dC9wbGFpbg==;aG\x1b\\",
    );
    let bytes = source.snapshot().unwrap();
    let mut allowed = Terminal::from_snapshot(&bytes).unwrap();
    let mut denied = term();
    denied.set_clipboard_policy(ClipboardPolicy {
        read: ClipboardRead::Deny,
        write: false,
    });
    denied.restore(&bytes).unwrap();
    for t in [&mut allowed, &mut denied] {
        assert!(t.drain_events().next().is_none());
        t.feed(b"\x1b]5522;type=wdata:mime=dGV4dC9wbGFpbg==;k=\x1b\\\x1b]5522;type=wdata\x1b\\");
    }
    assert_eq!(allowed.take_clipboard_write().unwrap().items[0].1, b"hi");
    assert!(denied.take_clipboard_write().is_none());
    source.feed(b"\x1b]52;c;cHJpdmF0ZQ==\x07");
    assert!(
        !source
            .snapshot()
            .unwrap()
            .windows(12)
            .any(|s| s == b"cHJpdmF0ZQ==")
    );
}

#[test]
fn keyboard_stacks_and_held_partial_string() {
    let mut source = term();
    source.feed(b"\x1b[>255u\x1b[>2u\x1b[?1049h\x1b[>7u\x1b[?2026h\x1b]2;new");
    let mut restored = checkpoint(&mut source);
    assert_eq!(restored.title(), "");
    assert!(restored.sync_deadline().is_some());
    for t in [&mut source, &mut restored] {
        t.feed(b" title\x07\x1b[?2026l");
        assert_eq!(t.title(), "new title");
        assert_eq!(t.input_modes().kitty_flags, 7);
        t.feed(b"\x1b[?1049l\x1b[<u");
        assert_eq!(t.input_modes().kitty_flags, 255);
    }
    compare(&mut source, &mut restored);
}

#[test]
fn randomized_interruptions() {
    let mut t = term();
    let mut x = 73u32;
    let mut rand = || {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        x
    };
    for _ in 0..250 {
        let bytes: Vec<_> = (0..1 + rand() % 72).map(|_| rand() as u8).collect();
        let i = rand() as usize % bytes.len();
        t.feed(&bytes[..i]);
        let mut b = checkpoint(&mut t);
        t.feed(&bytes[i..]);
        b.feed(&bytes[i..]);
        compare(&mut t, &mut b);
    }
}

#[test]
fn graphics_in_flight() {
    let mut t = term();
    for part in [
        "\x1b_Ga=T,i=7,p=1,f=32,s=1,v=1,m=1;/wAA\x1b\\",
        "\x1b_Gm=0;/w==\x1b\\",
        "\x1b_Ga=f,i=7,f=32,s=1,v=1,m=1;AP8A\x1b\\",
        "\x1b_Ga=f,i=7,m=0;/w==\x1b\\\x1b_Ga=a,i=7,s=3\x1b\\",
        "\x1b_Ga=T,i=9,f=32,s=1,v=1,P=7,Q=1;AAD//w==\x1b\\",
        "\x1bPq#2;2;100;0;0!1",
        "3~-#3~~\x1b\\",
        "\x1bP0pS(E)W(I2)P[100,100]V[200,",
        "100][+0,+50];P[10,10]\x1b\\",
    ] {
        let mut b = checkpoint(&mut t);
        t.feed(part.as_bytes());
        b.feed(part.as_bytes());
        compare(&mut t, &mut b);
    }
    let mut b = checkpoint(&mut t);
    assert!(t.image_count() >= 4);
    for now in [0, 100, 400] {
        assert_eq!(t.animate_images(now), b.animate_images(now));
        compare(&mut t, &mut b);
    }
}

#[test]
fn iterm_multipart_image() {
    let mut t = term();
    t.feed(b"\x1b]1337;MultipartFile=inline=1\x07");
    const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    for part in include_bytes!("data/images/iterm.png").chunks(60) {
        let mut b = checkpoint(&mut t);
        let mut packet = Vec::from(&b"\x1b]1337;FilePart="[..]);
        for word in part.chunks(3) {
            let bits =
                word.iter().fold(0u32, |n, c| n << 8 | u32::from(*c)) << (8 * (3 - word.len()));
            for i in 0..4 {
                packet.push(if i <= word.len() {
                    ABC[(bits >> (18 - 6 * i) & 63) as usize]
                } else {
                    b'='
                });
            }
        }
        packet.push(7);
        t.feed(&packet);
        b.feed(&packet);
        compare(&mut t, &mut b);
    }
    let mut b = checkpoint(&mut t);
    t.feed(b"\x1b]1337;FileEnd\x07");
    b.feed(b"\x1b]1337;FileEnd\x07");
    compare(&mut t, &mut b);
    assert_eq!(t.image_count(), 1);
}

#[test]
fn transactional_errors_and_host_policy() {
    let mut t = term();
    t.feed(b"original");
    let before = t.snapshot().unwrap();
    let mut source = term();
    let mut policy = source.security_policy();
    policy.allow_udk = true;
    policy.allow_log_file = true;
    source.set_security_policy(policy);
    source.feed(b"\x1b]2;saved\x07\x07\x1b[6n\x1b[?46h\x1bP0;0|17/4142\x1b\\");
    let bytes = source.snapshot().unwrap();
    for i in 0..bytes.len() {
        assert!(t.restore(&bytes[..i]).is_err());
    }
    for (i, error) in [
        (0, SnapshotError::Magic),
        (8, SnapshotError::Version),
        (16, SnapshotError::Invalid),
        (100, SnapshotError::Invalid),
    ] {
        let mut corrupt = bytes.clone();
        corrupt[i] ^= 1;
        assert_eq!(t.restore(&corrupt), Err(error));
    }
    let mut corrupt = bytes.clone();
    corrupt[12..16].fill(0xff);
    assert_eq!(t.restore(&corrupt), Err(SnapshotError::Limit));
    assert_eq!(before, t.snapshot().unwrap());
    let clipboard = ClipboardPolicy {
        read: ClipboardRead::Deny,
        write: false,
    };
    t.set_clipboard_policy(clipboard);
    t.restore(&bytes).unwrap();
    assert_eq!(t.clipboard_policy(), clipboard);
    assert!(!t.security_policy().allow_udk);
    assert!(!t.security_policy().allow_log_file);
    assert!(t.take_output().is_none());
    assert!(t.drain_events().next().is_none());
    assert_eq!(t.title(), "saved");
}

#[test]
#[ignore = "measurement, run in release"]
fn cost() {
    let mut t = Terminal::new(TerminalOptions {
        cols: 200,
        rows: 50,
        ..Default::default()
    });
    t.feed(&[&[b'x'; 200][..], b"\r\n"].concat().repeat(10_050));
    t.compact(usize::MAX);
    let start = std::time::Instant::now();
    let bytes = t.snapshot().unwrap();
    let elapsed = start.elapsed();
    let start = std::time::Instant::now();
    let other = Terminal::from_snapshot(&bytes).unwrap();
    println!(
        "200x50 + {}: {} bytes, encode {elapsed:?}, decode {:?}",
        other.history_len(),
        bytes.len(),
        start.elapsed()
    );
}
