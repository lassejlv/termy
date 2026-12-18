//! 8-bit C1 controls when UTF-8 is off, and S7C1T / S8C1T / DECSCL replies.

mod common;

use common::*;
use termy_engine::{Event, Terminal, TerminalOptions};

fn eight_bit(cols: u16, rows: u16) -> Terminal {
    Terminal::new(TerminalOptions {
        cols,
        rows,
        utf8: false,
        ..Default::default()
    })
}

fn output(t: &mut Terminal) -> Vec<u8> {
    t.take_output().unwrap_or_default()
}

#[test]
fn c1_controls_without_utf8() {
    let mut t = eight_bit(10, 4);
    // CSI, IND, NEL, Latin-1 text, OSC ... ST.
    t.feed(b"\x9b2;3Hab\x84c\x85\xe9\xe0\x9d2;caf\xe9\x9c");
    assert_eq!(grid(&t)[1], "..ab......");
    assert_eq!(grid(&t)[2], "....c.....");
    assert_eq!(grid(&t)[3], "\u{e9}\u{e0}........");
    assert_eq!(t.title(), "caf\u{e9}", "Latin-1 in strings too");
    // RI, DCS ... ST (DECRQSS of the cursor style).
    t.feed(b"\x8d\x90$q q\x9c");
    assert_eq!(pos(&t), (2, 2));
    assert_eq!(reply(&mut t), "\x1bP1$r2 q\x1b\\");
    // CAN inside a CSI still cancels; an unused C1 like SS2 doesn't print.
    t.feed(b"\x9b2\x18x\x8ey");
    assert_eq!(grid(&t)[2], "..xyc.....");
}

#[test]
fn split_anywhere_is_the_same() {
    let input: &[u8] = b"\x9b1;31mred\x9b0m \x9d0;t\xedtle\x9c\x90+q544e\x9c\x84\xb5 \x9b?25l\x9bc";
    let mut whole = eight_bit(20, 5);
    whole.feed(input);
    let mut bytes = eight_bit(20, 5);
    for b in input {
        bytes.feed(std::slice::from_ref(b));
    }
    assert_eq!(grid(&whole), grid(&bytes));
    assert_eq!(whole.title(), bytes.title());
    assert_eq!(output(&mut whole), output(&mut bytes));
    assert_eq!(whole.cursor(), bytes.cursor());
}

#[test]
fn utf8_mode_ignores_raw_c1() {
    let mut t = term(10, 2);
    t.feed(b"\x9b2Ja");
    assert_eq!(
        grid(&t)[0],
        "\u{fffd}2Ja......",
        "0x9b is a stray continuation byte"
    );
    t.set_utf8(false);
    t.feed(b"\x9b2J");
    assert_eq!(grid(&t)[0], "..........");
    t.set_utf8(true);
    t.feed("\u{e9}".as_bytes());
    assert_eq!(cell(&t, 4, 0).char(), Some('\u{e9}'));
}

#[test]
fn s8c1t_replies() {
    let mut t = eight_bit(10, 2);
    t.feed(b"\x1b G\x1b[c\x1b[6n\x1b]11;?\x07\x1bP$qm\x1b\\");
    assert_eq!(
        output(&mut t),
        b"\x9b?62;4;22c\x9b1;1R\x9d11;rgb:0000/0000/0000\x07\x901$r0m\x9c"
    );
    t.feed(b"\x1b F\x1b[5n");
    assert_eq!(output(&mut t), b"\x1b[0n");
    // In UTF-8, the C1 introducers are UTF-8 encoded, as xterm sends them.
    let mut t = term(10, 2);
    t.feed(b"\x1b G\x1b[5n");
    assert_eq!(output(&mut t), "\u{9b}0n".as_bytes());
    t.feed(b"\x1bc\x1b[5n");
    assert_eq!(output(&mut t), b"\x1b[0n", "RIS is back to 7-bit");
}

#[test]
fn decscl_selects_the_controls() {
    let mut t = eight_bit(10, 2);
    t.feed(b"\x1b[62;2\"p\x1b[5n");
    assert_eq!(output(&mut t), b"\x9b0n");
    t.feed(b"\x1b[63;1\"p\x1b[5n");
    assert_eq!(output(&mut t), b"\x1b[0n");
    t.feed(b"\x1b[64\"p\x1b[5n\x1b[61;0\"p\x1b[5n");
    assert_eq!(
        output(&mut t),
        b"\x9b0n\x1b[0n",
        "Pc 0 is 8-bit; VT100 level is 7-bit"
    );
    t.feed(b"\x1b[4h\x1b[62;1\"p");
    t.feed(b"\x1b[4$p");
    assert_eq!(output(&mut t), b"\x1b[4;2$y", "DECSCL soft-resets");
    assert!(t.drain_events().all(|e| !matches!(e, Event::Bell)));
}
