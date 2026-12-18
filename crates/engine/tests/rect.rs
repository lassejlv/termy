//! Rectangular areas and column editing (VT420): DECCRA, DECFRA, DECERA, DECSERA, DECCARA,
//! DECRARA, DECSACE, DECRQCRA, DECIC, DECDC, DECBI, DECFI.

mod common;

use common::*;
use termy_engine::{Attrs, Terminal};

fn screen() -> Terminal {
    let mut t = term(8, 4);
    t.feed(b"abcdefgh\r\nijklmnop\r\nqrstuvwx\r\nyz012345");
    t
}

#[test]
fn copy_fill_and_erase() {
    let mut t = screen();
    t.feed(b"\x1b[1;1;2;3;1;3;5;1$v");
    assert_eq!(grid(&t), ["abcdefgh", "ijklmnop", "qrstabcx", "yz01ijk5"]);
    t.feed(b"\x1b[42;2;2;3;3$x");
    assert_eq!(grid(&t)[1..3], ["i**lmnop", "q**tabcx"]);
    t.feed(b"\x1b[1;7;4;8$z");
    assert_eq!(grid(&t), ["abcdef..", "i**lmn..", "q**tab..", "yz01ij.."]);
    // DECSERA keeps protected cells.
    t.feed(b"\x1b[4;1H\x1b[1\"qYZ\x1b[0\"q\x1b[4;1;4;4${");
    assert_eq!(grid(&t)[3], "YZ..ij..");
    // Origin mode: coordinates from the margins, clipped to them.
    let mut t = screen();
    t.feed(b"\x1b[2;3r\x1b[?6h\x1b[35;1;1;9;9$x");
    assert_eq!(grid(&t), ["abcdefgh", "########", "########", "yz012345"]);
    // A fill with a rendition, and characters that aren't allowed.
    t.feed(b"\x1b[?6l\x1b[1m\x1b[65;1;1;1;1$x\x1b[0m\x1b[7;1;2;1;2$x");
    assert_eq!(grid(&t)[0], "Abcdefgh");
    assert!(t.style(cell(&t, 0, 0).style()).attrs.contains(Attrs::BOLD));
}

#[test]
fn attributes_by_stream_or_rectangle() {
    let mut t = screen();
    let bold = |t: &Terminal, x, y| t.style(cell(t, x, y).style()).attrs.contains(Attrs::BOLD);
    // Stream (the default): from 1;7 to 2;2 wraps through the line ends.
    t.feed(b"\x1b[1;7;2;2;1$r");
    assert!(bold(&t, 6, 0) && bold(&t, 7, 0) && bold(&t, 0, 1) && bold(&t, 1, 1));
    assert!(!bold(&t, 5, 0) && !bold(&t, 2, 1));
    t.feed(b"\x1b[1;1;4;8;22$r\x1b[2*x\x1b[2;2;3;3;1;7$r");
    assert!(bold(&t, 1, 1) && bold(&t, 2, 2) && !bold(&t, 3, 1) && !bold(&t, 0, 2));
    assert!(
        t.style(cell(&t, 2, 2).style())
            .attrs
            .contains(Attrs::INVERSE)
    );
    // DECRARA flips.
    t.feed(b"\x1b[2;2;2;3;1$t");
    assert!(!bold(&t, 1, 1) && !bold(&t, 2, 1) && bold(&t, 1, 2));
    // In rectangle mode, empty cells become spaces with the attribute.
    t.feed(b"\x1b[2J\x1b[1;1;1;2;7$r");
    assert_eq!(cell(&t, 0, 0).char(), Some(' '));
    assert!(
        t.style(cell(&t, 0, 0).style())
            .attrs
            .contains(Attrs::INVERSE)
    );
}

#[test]
fn checksums() {
    let mut t = term(4, 2);
    t.feed(b"AB\x1b[1;1;1;1;1;2*y");
    // -(0x41 + 0x42) & 0xffff
    assert_eq!(reply(&mut t), "\x1bP1!~FF7D\x1b\\");
    t.feed(b"\x1b[1m\x1b[1;1HA\x1b[7;1;1;1;1;1*y");
    assert_eq!(reply(&mut t), "\x1bP7!~FF3F\x1b\\", "bold adds 0x80");
    t.feed(b"\x1b[1#y\x1b[2;1;2;1;2;1*y");
    assert_eq!(
        reply(&mut t),
        "\x1bP2!~0020\x1b\\",
        "XTCHECKSUM 1: not negated; an empty cell is a space"
    );
    t.feed(b"\x1b[9#y\x1b[3;1;2;1;2;1*y");
    assert_eq!(
        reply(&mut t),
        "\x1bP3!~0000\x1b\\",
        "bit 3: empty cells don't count"
    );
}

#[test]
fn columns() {
    let mut t = screen();
    t.feed(b"\x1b[1;3H\x1b[2'}");
    assert_eq!(grid(&t), ["ab..cdef", "ij..klmn", "qr..stuv", "yz..0123"]);
    t.feed(b"\x1b[3'~");
    assert_eq!(grid(&t), ["abdef...", "ijlmn...", "qrtuv...", "yz123..."]);
    // Inside left and right margins and the scroll region only.
    let mut t = screen();
    t.feed(b"\x1b[2;3r\x1b[?69h\x1b[2;6s\x1b[2;2H\x1b6");
    assert_eq!(
        grid(&t),
        ["abcdefgh", "i.jklmop", "q.rstuwx", "yz012345"],
        "DECBI at the left margin"
    );
    t.feed(b"\x1b[2;6H\x1b9");
    assert_eq!(
        grid(&t),
        ["abcdefgh", "ijklm.op", "qrstu.wx", "yz012345"],
        "DECFI at the right margin"
    );
    t.feed(b"\x1b[2;4H\x1b9");
    assert_eq!(pos(&t), (4, 1), "elsewhere they move the cursor");
}
