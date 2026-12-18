//! test_unicode_placeholders, test_unicode_placeholders_3rd_combining_char,
//! test_unicode_placeholders_multiple_placements and test_unicode_placeholders_scroll.

use super::*;

/// The placeholder with row and column diacritics (and a third for the id's high byte).
fn cell(marks: &[char]) -> String {
    std::iter::once('\u{10EEEE}')
        .chain(marks.iter().copied())
        .collect()
}

const D: [char; 9] = [
    '\u{305}', '\u{30D}', '\u{30E}', '\u{310}', '\u{312}', '\u{33D}', '\u{33E}', '\u{33F}',
    '\u{59C}',
];

fn virt(c: u32, r: u32) -> Put {
    Put {
        c,
        r,
        unicode: 1,
        ..Put::default()
    }
}

fn srcs(t: &Terminal) -> Vec<[f32; 4]> {
    layers(t).iter().map(|l| src(t, l)).collect()
}

fn assert_srcs(t: &Terminal, expect: &[[f32; 4]]) {
    let got = srcs(t);
    assert_eq!(got.len(), expect.len(), "{got:?}");
    for (g, e) in got.into_iter().zip(expect) {
        assert_near(g, *e);
    }
}

#[test]
fn unicode_placeholders() {
    let mut t = screen(10, 5, 10, 20);
    put_image(&mut t, 42, 20, 20, virt(4, 2));
    put_image(&mut t, (42 << 16) + (43 << 8) + 44, 10, 20, virt(4, 2));
    assert!(
        layers(&t).is_empty(),
        "virtual placements draw nothing themselves"
    );
    let row = |marks: &[&[char]]| marks.iter().map(|m| cell(m)).collect::<String>();
    // Two contiguous cells make one 2x1 layer; then two separate ones.
    t.feed(b"\x1b[38;5;42m");
    t.feed(row(&[&[D[0], D[0]], &[D[0], D[1]], &[D[0], D[0]], &[D[0], D[2]]]).as_bytes());
    assert_srcs(
        &t,
        &[
            [0.0, 0.0, 0.5, 0.5],
            [0.0, 0.0, 0.25, 0.5],
            [0.5, 0.0, 0.75, 0.5],
        ],
    );
    t.feed(b"\x1b[2K");
    assert!(layers(&t).is_empty());
    // 24-bit colors carry the id.
    t.feed(format!("\r\x1b[38;2;0;0;42m{}", cell(&[D[0], D[0]])).as_bytes());
    t.feed(
        format!(
            "\x1b[38;2;42;43;44m{}",
            row(&[&[D[0], D[1]], &[D[0], D[2]]])
        )
        .as_bytes(),
    );
    // The second image is fit to height and centered in its 4x2 box, so a row spans it all.
    assert_srcs(&t, &[[0.0, 0.0, 0.25, 0.5], [0.0, 0.0, 1.0, 0.5]]);
    t.feed(b"\x1b[2K\r");
    // Implicit columns and rows continue the cell to the left.
    t.feed(b"\x1b[38;5;42m");
    t.feed(row(&[&[D[0], D[0]], &[D[0]], &[], &[D[0]]]).as_bytes());
    t.feed(row(&[&[D[1]], &[], &[], &[D[1], D[3]]]).as_bytes());
    assert_srcs(&t, &[[0.0, 0.0, 1.0, 0.5], [0.0, 0.5, 1.0, 1.0]]);
    t.feed(b"\x1bc");
    assert!(layers(&t).is_empty());
}

#[test]
fn third_diacritic_is_the_high_byte() {
    let mut t = screen(10, 5, 10, 20);
    put_image(&mut t, 42, 20, 20, virt(4, 2));
    put_image(&mut t, (42 << 24) + 43, 20, 10, virt(4, 1));
    // Id 43 alone names no image.
    let four = |first: &[char]| [cell(first), cell(&[]), cell(&[]), cell(&[])].concat();
    t.feed(format!("\x1b[38;2;0;0;43m{}", four(&[D[0]])).as_bytes());
    assert!(layers(&t).is_empty());
    t.feed(b"\x1b[2K\r");
    t.feed(
        format!(
            "\x1b[38;2;0;0;42m{}{}",
            cell(&[D[0], D[0], D[0]]),
            cell(&[D[0], D[1], D[0]])
        )
        .as_bytes(),
    );
    t.feed(
        format!(
            "\x1b[38;2;0;0;43m{}{}",
            cell(&[D[0], D[0], D[8]]),
            cell(&[D[0], D[1], D[8]])
        )
        .as_bytes(),
    );
    t.feed(format!("{}{}", cell(&[D[0]]), cell(&[])).as_bytes());
    assert_srcs(&t, &[[0.0, 0.0, 0.5, 0.5], [0.0, 0.0, 1.0, 1.0]]);
    t.feed(b"\x1b[2K\r");
    // An 8-bit color with a third diacritic gives 16 bits of id.
    t.feed(format!("\x1b[38;5;42m{}{}", cell(&[D[0], D[0], D[0]]), cell(&[])).as_bytes());
    t.feed(
        format!(
            "\x1b[38;5;43m{}{}{}{}",
            cell(&[D[0], D[0], D[8]]),
            cell(&[]),
            cell(&[D[0]]),
            cell(&[])
        )
        .as_bytes(),
    );
    assert_srcs(&t, &[[0.0, 0.0, 0.5, 0.5], [0.0, 0.0, 1.0, 1.0]]);
}

#[test]
fn erasure_ends_the_placeholder_run_even_for_a_black_foreground() {
    let mut t = screen(10, 5, 10, 20);
    put_image(&mut t, 1 << 24, 40, 20, virt(4, 1));
    let first = cell(&[D[0], D[0], D[1]]);
    t.feed(format!("\x1b[38:2:0:0:0m{first}{}", cell(&[]).repeat(3)).as_bytes());
    assert_srcs(&t, &[[0., 0., 1., 1.]]);
    t.feed(b"\x1b[1;3H\x1b[2X");
    assert_srcs(&t, &[[0., 0., 0.5, 1.]]);
}

#[test]
fn underline_color_names_the_placement() {
    let mut t = screen(10, 5, 10, 20);
    let one = Put { p: 1, ..virt(1, 1) };
    put_image(&mut t, 42, 20, 20, one);
    put_ref(
        &mut t,
        42,
        Put {
            p: 22,
            ..virt(2, 1)
        },
    );
    put_ref(
        &mut t,
        42,
        Put {
            p: 44,
            ..virt(4, 2)
        },
    );
    assert!(layers(&t).is_empty());
    let c = cell(&[D[0]]);
    t.feed(
        format!("\x1b[38;5;42m\x1b[58;5;1m{c}\x1b[58;5;22m{c}{c}\x1b[58;5;44m{c}{c}{c}{c}")
            .as_bytes(),
    );
    assert_srcs(
        &t,
        &[
            [0.0, 0.0, 1.0, 1.5],
            [0.0, 0.0, 1.0, 1.0],
            [0.0, 0.0, 1.0, 0.5],
        ],
    );
}

#[test]
fn placeholders_scroll_with_their_lines() {
    let mut t = screen(10, 8, 5, 10);
    put_image(&mut t, 42, 5, 80, virt(1, 8));
    t.feed(b"\x1b[38;5;42m");
    for (row, mark) in D[..8].iter().enumerate() {
        t.feed(format!("\x1b[{};1H{}", row + 1, cell(&[*mark])).as_bytes());
    }
    let rows = |t: &Terminal| -> Vec<(f32, i32)> {
        let mut out: Vec<_> = layers(t)
            .iter()
            .map(|l| (src(t, l)[1] * 8.0, l.y))
            .collect();
        out.sort_by(|a, b| a.partial_cmp(b).unwrap());
        out
    };
    let expect = |pairs: &[(u8, i32)]| -> Vec<(f32, i32)> {
        pairs.iter().map(|&(s, y)| (s as f32, y)).collect()
    };
    assert_eq!(
        rows(&t),
        expect(&[
            (0, 0),
            (1, 1),
            (2, 2),
            (3, 3),
            (4, 4),
            (5, 5),
            (6, 6),
            (7, 7)
        ])
    );
    // Index twice at the bottom of a 3..6 region: lines 3 and 4 leave it.
    t.feed(b"\x1b[3;6r\x1b[6;1H\x1bD\x1bD");
    assert_eq!(
        rows(&t),
        expect(&[(0, 0), (1, 1), (4, 2), (5, 3), (6, 6), (7, 7)])
    );
    // Reverse index three times at its top: line 6 leaves it.
    t.feed(b"\x1b[3;1H\x1bM\x1bM\x1bM");
    assert_eq!(rows(&t), expect(&[(0, 0), (1, 1), (4, 5), (6, 6), (7, 7)]));
}
