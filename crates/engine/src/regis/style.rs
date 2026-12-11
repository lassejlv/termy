//! Write controls and colors: W(...) options, color specs (index, letter, HLS, RGB) and
//! VT340's color map.

use super::lexer::Item;
use super::raster::{Mode, Write};

/// VT340's color map, in percent.
pub(super) const VT340_COLORS: [(u8, u8, u8); 16] = [
    (0, 0, 0),
    (20, 20, 80),
    (80, 13, 13),
    (20, 80, 20),
    (80, 20, 80),
    (20, 80, 80),
    (80, 80, 20),
    (53, 53, 53),
    (26, 26, 26),
    (33, 33, 60),
    (60, 26, 26),
    (33, 60, 33),
    (60, 33, 60),
    (33, 60, 60),
    (60, 60, 33),
    (80, 80, 80),
];

/// W(...) options: I color, V R E C modes, N negate, P pattern, M multiplier.
pub(super) fn write_options(w: &mut Write, items: &[Item], colors: &[(u8, u8, u8); 16]) {
    const PATTERNS: [u8; 10] = [0x00, 0xff, 0xf0, 0xe4, 0xaa, 0xea, 0x88, 0x84, 0xc8, 0xfa];
    let mut it = items.iter().peekable();
    while let Some(item) = it.next() {
        match item {
            Item::Letter(b'I') => {
                if let Some(next) = it.next()
                    && let Some(c) = color_index(next, colors)
                {
                    w.color = c;
                }
            }
            Item::Letter(b'V') => w.mode = Mode::Overlay,
            Item::Letter(b'R') => w.mode = Mode::Replace,
            Item::Letter(b'E') => w.mode = Mode::Erase,
            Item::Letter(b'C') => w.mode = Mode::Complement,
            Item::Letter(b'N') => {
                if let Some(Item::Number(n)) = it.peek() {
                    w.negate = *n != 0;
                    it.next();
                }
            }
            Item::Letter(b'P') => match it.peek() {
                Some(Item::Number(n)) => {
                    let n = *n;
                    it.next();
                    w.pattern = if (0..10).contains(&n) {
                        PATTERNS[n as usize]
                    } else {
                        // Binary digits written as a number: P11110000.
                        binary(&n.to_string().into_bytes())
                    };
                }
                Some(Item::Str(bits)) => {
                    w.pattern = binary(bits);
                    it.next();
                }
                Some(Item::Group(g)) => {
                    if let [Item::Letter(b'M'), Item::Number(m)] = g.as_slice() {
                        w.multiplier = (*m).clamp(1, 16) as u16;
                    }
                    it.next();
                }
                _ => {}
            },
            Item::Letter(b'M') => {
                if let Some(Item::Number(m)) = it.peek() {
                    w.multiplier = (*m).clamp(1, 16) as u16;
                    it.next();
                }
            }
            _ => {}
        }
    }
}

/// Up to eight 0/1 digits, repeated to fill eight bits.
fn binary(bits: &[u8]) -> u8 {
    let bits: Vec<bool> = bits
        .iter()
        .filter_map(|b| match b {
            b'0' => Some(false),
            b'1' => Some(true),
            _ => None,
        })
        .take(8)
        .collect();
    if bits.is_empty() {
        return 0xff;
    }
    (0..8).fold(0u8, |acc, i| acc << 1 | bits[i % bits.len()] as u8)
}

/// A color: an index (I3), or a spec group I(R), I(H120L50S100), I(R50G20B10), mapped to the
/// nearest color map entry as a VT340 does.
pub(super) fn color_index(item: &Item, colors: &[(u8, u8, u8); 16]) -> Option<u8> {
    match item {
        Item::Number(n) => Some((*n).rem_euclid(16) as u8),
        Item::Group(spec) => {
            let (r, g, b) = color_spec(spec)?;
            let dist = |&(cr, cg, cb): &(u8, u8, u8)| {
                let d = |a: u8, b: u8| (a as i32 - b as i32).pow(2);
                d(cr, r) + d(cg, g) + d(cb, b)
            };
            (0..16u8).min_by_key(|&i| dist(&colors[i as usize]))
        }
        _ => None,
    }
}

/// A color spec in percent: a letter (D R G B C Y M W), H L S (DEC hue: 0 blue, 120 red,
/// 240 green), or R G B.
pub(super) fn color_spec(spec: &[Item]) -> Option<(u8, u8, u8)> {
    let mut values = [None::<i32>; 6];
    let mut it = spec.iter().peekable();
    let mut letter_only = None;
    while let Some(item) = it.next() {
        if let Item::Letter(l) = item {
            let slot = match l {
                b'H' => Some(0),
                b'L' => Some(1),
                b'S' => Some(2),
                b'R' => Some(3),
                b'G' => Some(4),
                b'B' => Some(5),
                _ => None,
            };
            match (slot, it.peek()) {
                (Some(s), Some(Item::Number(n))) => {
                    values[s] = Some(*n);
                    it.next();
                }
                _ => letter_only = Some(*l),
            }
        }
    }
    if let (Some(h), l, s) = (values[0], values[1].unwrap_or(50), values[2].unwrap_or(100)) {
        return Some(hls(
            (h.rem_euclid(360)) as f64,
            l.clamp(0, 100) as f64 / 100.0,
            s.clamp(0, 100) as f64 / 100.0,
        ));
    }
    if values[3..].iter().any(Option::is_some) {
        let c = |v: Option<i32>| v.unwrap_or(0).clamp(0, 100) as u8;
        return Some((c(values[3]), c(values[4]), c(values[5])));
    }
    Some(match letter_only? {
        b'D' => (0, 0, 0),
        b'R' => (100, 0, 0),
        b'G' => (0, 100, 0),
        b'B' => (0, 0, 100),
        b'C' => (0, 100, 100),
        b'Y' => (100, 100, 0),
        b'M' => (100, 0, 100),
        b'W' => (100, 100, 100),
        _ => return None,
    })
}

/// DEC HLS (hue 0 is blue) to RGB in percent.
fn hls(h: f64, l: f64, s: f64) -> (u8, u8, u8) {
    // DEC hue 0 is blue; the usual 0 is red, 120 degrees around.
    let h = (h + 240.0) % 360.0;
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r, g, b) = match h as u32 / 60 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let p = |v: f64| ((v + m) * 100.0).round().clamp(0.0, 100.0) as u8;
    (p(r), p(g), p(b))
}

pub(super) fn pct(v: u8) -> u8 {
    (v as u32 * 255 / 100) as u8
}
