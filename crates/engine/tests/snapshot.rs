//! After a checkpoint the same continuation must produce identical state.
use termy_engine::{SnapshotError, Terminal, TerminalOptions};

fn terminal() -> Terminal {
    Terminal::new(TerminalOptions {
        cols: 12,
        rows: 4,
        ..Default::default()
    })
}

#[test]
fn resume_at_every_byte() {
    for input in [
        "abc❤️X\x1b[38:2::1:2:3m色\x1b[0m\x1b[6n",
        "\x1b]8;id=a;https://example.test\x1b\\link\x1b]8;;\x07\x1b[?1049hALT\x1b[?1049l",
        "\x1b[?2026s\x1b[?2026hHELLO\x1b[?2026rEND",
        "𐀀\x1b_Ga=T,f=24,s=2,v=1,i=1,m=1;/wAA\x1b\\\x1b_Gm=0;AP8A\x1b\\X",
        "\x1bPq#1;2;100;0;0!8~\x1b\\\x1b[2;3H\x1b7XY\x1b8Z",
        "\x1b]2;title\x07\x1b[>7u\x1b[?47hX\x1b[?47lY",
    ] {
        for offset in 0..=input.len() {
            let (prefix, suffix) = input.as_bytes().split_at(offset);
            let mut t = terminal();
            t.feed(prefix);
            drop(t.take_output());
            t.drain_events().for_each(drop);
            let mut restored = Terminal::decode_snapshot(&t.encode_snapshot()).unwrap();
            assert!(restored.damage().is_all());
            t.feed(suffix);
            restored.feed(suffix);
            assert_eq!(t.take_output(), restored.take_output());
            assert!(t.drain_events().eq(restored.drain_events()));
            assert_eq!(t.text(), restored.text(), "{input:?} at {offset}");
            assert!(
                t.encode_snapshot() == restored.encode_snapshot(),
                "{input:?} at {offset}"
            );
        }
    }
}

#[test]
fn packed_history_and_inactive_screen() {
    let mut t = terminal();
    for _ in 0..700 {
        t.feed("a界❤️\x1b[31mred\x1b[m\r\n".as_bytes());
    }
    while t.compact(100) {}
    t.feed(b"\x1b[?1049h\x1b]2;alt\x07test");
    let bytes = t.encode_snapshot();
    let mut copy = Terminal::decode_snapshot(&bytes).unwrap();
    assert!(copy.encode_snapshot() == bytes);
    for term in [&mut t, &mut copy] {
        term.resize(10, 6);
        term.feed(b"\x1b[?1049lmore");
        term.scroll_display(600);
    }
    assert_eq!(t.text(), copy.text());
    assert!(t.encode_snapshot() == copy.encode_snapshot());
}

#[test]
fn damaged_or_future_snapshots_are_rejected() {
    let mut data = terminal().encode_snapshot();
    for n in [0, 1, 7, 12, 16, data.len() - 1] {
        assert!(Terminal::decode_snapshot(&data[..n]).is_err());
    }
    data[8] += 1;
    assert_eq!(
        Terminal::decode_snapshot(&data).unwrap_err(),
        SnapshotError::Version
    );
    data[8] -= 1;
    data[24] ^= 1;
    assert_eq!(
        Terminal::decode_snapshot(&data).unwrap_err(),
        SnapshotError::Corrupt
    );
}

#[test]
fn no_completed_or_cancelled_string_payloads_in_snapshots() {
    for end in ["\x07", "\x18", "\x1b\\"] {
        let mut t = terminal();
        t.feed(format!("\x1b]52;c;c2VjcmV0{end}").as_bytes());
        assert!(!t.encode_snapshot().windows(8).any(|s| s == b"c2VjcmV0"));
    }
}

#[test]
fn parked_cursor_and_explicit_save_survive_checkpoint_and_reflow() {
    for mode in [47, 1047] {
        let mut t = terminal();
        // DECSC at column two, then park the live cursor after the sixth letter.
        t.feed(format!("ab\x1b7cdef\x1b[?{mode}h\x1b[Halt").as_bytes());
        let mut restored = Terminal::decode_snapshot(&t.encode_snapshot()).unwrap();
        restored.resize(4, 4);
        restored.feed(format!("\x1b[?{mode}lX").as_bytes());
        assert_eq!(restored.text(), "abcd\nefX", "mode {mode}, parked cursor");

        restored.feed(b"\x1b8Y");
        assert_eq!(restored.text(), "abYd\nefX", "mode {mode}, explicit save");
    }
}
