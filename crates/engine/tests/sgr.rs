mod common;

use common::*;
use termy_engine::{Attrs, CellFlags, Color, Style, Underline};

fn sgr(params: &str) -> Style {
    let t = run(4, 1, &format!("\x1b[{params}mx"));
    style(&t, 0, 0)
}

#[test]
fn basic_attributes() {
    let s = sgr("1;2;3;5;7;8;9;53");
    for flag in [
        Attrs::BOLD,
        Attrs::FAINT,
        Attrs::ITALIC,
        Attrs::BLINK,
        Attrs::INVERSE,
        Attrs::INVISIBLE,
        Attrs::STRIKE,
        Attrs::OVERLINE,
    ] {
        assert!(s.attrs.contains(flag), "{flag:?}");
    }
    let s = sgr("1;2;3;5;7;8;9;53;22;23;25;27;28;29;55");
    assert_eq!(s, Style::default());
    assert_eq!(sgr("1;0"), Style::default());
    assert_eq!(sgr(""), Style::default());
}

#[test]
fn underline_styles() {
    assert_eq!(sgr("4").attrs.underline(), Underline::Single);
    assert_eq!(sgr("21").attrs.underline(), Underline::Double);
    assert_eq!(sgr("4:2").attrs.underline(), Underline::Double);
    assert_eq!(sgr("4:3").attrs.underline(), Underline::Curly);
    assert_eq!(sgr("4:4").attrs.underline(), Underline::Dotted);
    assert_eq!(sgr("4:5").attrs.underline(), Underline::Dashed);
    assert_eq!(sgr("4:3;4:0").attrs.underline(), Underline::None);
    assert_eq!(sgr("4;24").attrs.underline(), Underline::None);
}

#[test]
fn ansi_and_bright_colors() {
    let s = sgr("31;42");
    assert_eq!((s.fg, s.bg), (Color::Indexed(1), Color::Indexed(2)));
    let s = sgr("97;100");
    assert_eq!((s.fg, s.bg), (Color::Indexed(15), Color::Indexed(8)));
    let s = sgr("31;42;39;49");
    assert_eq!((s.fg, s.bg), (Color::Default, Color::Default));
}

#[test]
fn extended_colors_semicolon_and_colon_forms() {
    assert_eq!(sgr("38;5;196").fg, Color::Indexed(196));
    assert_eq!(sgr("48;2;1;2;3").bg, Color::Rgb(1, 2, 3));
    assert_eq!(sgr("38:5:20").fg, Color::Indexed(20));
    assert_eq!(sgr("38:2::10:20:30").fg, Color::Rgb(10, 20, 30));
    assert_eq!(sgr("38:2:0:10:20:30").fg, Color::Rgb(10, 20, 30));
    assert_eq!(sgr("38:2:10:20:30").fg, Color::Rgb(10, 20, 30));
    assert_eq!(sgr("58:2::1:2:3").underline_color, Color::Rgb(1, 2, 3));
    assert_eq!(sgr("58;5;9;59").underline_color, Color::Default);
    let s = sgr("38;5;100;1;48;2;5;6;7;4");
    assert_eq!(s.fg, Color::Indexed(100));
    assert_eq!(s.bg, Color::Rgb(5, 6, 7));
    assert!(s.attrs.contains(Attrs::BOLD));
    assert_eq!(s.attrs.underline(), Underline::Single);
}

#[test]
fn invalid_extended_colors_are_ignored() {
    assert_eq!(sgr("38;5;300").fg, Color::Default);
    assert_eq!(sgr("38;2;1;2").fg, Color::Default);
    assert_eq!(sgr("38;9;1").fg, Color::Default);
    assert_eq!(sgr("31;38:2:1").fg, Color::Indexed(1));
}

#[test]
fn identical_styles_share_an_id() {
    let t = run(10, 1, "\x1b[1;31ma\x1b[0mb\x1b[31;1mc\x1b[0m");
    assert_eq!(cell(&t, 0, 0).style(), cell(&t, 2, 0).style());
    assert_ne!(cell(&t, 0, 0).style(), cell(&t, 1, 0).style());
    assert_eq!(cell(&t, 1, 0).style(), termy_engine::StyleId::DEFAULT);
}

#[test]
fn unused_styles_are_collected() {
    let mut t = term(4, 2);
    for i in 0..200_000u32 {
        let (r, g, b) = (i as u8, (i >> 8) as u8, (i >> 16) as u8);
        t.feed(format!("\x1b[38;2;{r};{g};{b}mx\r").as_bytes());
    }
    t.feed(b"\x1b[1mY");
    let s = style(&t, 0, 0);
    assert!(
        s.attrs.contains(Attrs::BOLD),
        "new styles still get ids after 200k distinct ones"
    );
    assert_eq!(
        s.fg,
        Color::Rgb(
            (199_999u32 & 0xff) as u8,
            (199_999u32 >> 8) as u8,
            (199_999u32 >> 16) as u8
        )
    );
}

#[test]
fn graphemes_are_collected_too() {
    let mut t = term(4, 2);
    for i in 0..50_000u32 {
        let c = char::from_u32(0x4e00 + i % 20_000).unwrap();
        t.feed(format!("\r{c}\u{301}").as_bytes());
    }
    let c = cell(&t, 0, 0);
    assert!(c.flags().contains(CellFlags::GRAPHEME));
    let expected = format!(
        "{}\u{301}",
        char::from_u32(0x4e00 + 49_999 % 20_000).unwrap()
    );
    assert_eq!(t.grapheme(&c), Some(expected.as_str()));
}

#[test]
fn protected_and_hyperlink_flags() {
    let t = run(
        10,
        1,
        "\x1b[1\"qa\x1b[0\"q\x1b]8;;http://x\x07b\x1b]8;;\x07c",
    );
    assert!(cell(&t, 0, 0).flags().contains(CellFlags::PROTECTED));
    assert!(cell(&t, 1, 0).flags().contains(CellFlags::HYPERLINK));
    assert_eq!(
        t.hyperlink(&cell(&t, 1, 0)).map(|l| l.uri()),
        Some("http://x")
    );
    assert!(t.hyperlink(&cell(&t, 2, 0)).is_none());
}

#[test]
fn repeated_sgr_sequences_give_the_same_styles() {
    // The second pass is served from the SGR result cache; it must match the first.
    let pool = [
        "0",
        "1",
        "22",
        "31",
        "1;32",
        "38;5;208",
        "48;2;1;2;3",
        "4:3;58:2::9:8:7",
        "7",
        "39;49",
        "",
        "3;9",
        "27",
        "90",
    ];
    let mut seq = String::new();
    let mut state = 0x2545_f491_4f6c_dd1du64;
    for _ in 0..60 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        seq.push_str(&format!(
            "\x1b[{}mx",
            pool[(state % pool.len() as u64) as usize]
        ));
    }
    let mut t = term(60, 3);
    t.feed(seq.as_bytes());
    t.feed(b"\r\n\x1b[0m");
    t.feed(seq.as_bytes());
    for x in 0..60 {
        assert_eq!(style(&t, x, 0), style(&t, x, 1), "column {x}");
    }
}
