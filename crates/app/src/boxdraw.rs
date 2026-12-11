//! Box drawing (U+2500..U+257F) and block elements (U+2580..U+259F) drawn as vector shapes that
//! fill the whole cell, so lines join across rows whatever the line height. Font glyphs for
//! these stop at the font's ascent and descent and leave gaps between rows.

use rune::Color;
use rune::shape::Shape;

/// Whether `c` is drawn here rather than by the font.
pub fn covers(c: char) -> bool {
    arms(c).is_some() || block(c).is_some() || matches!(c, '╭' | '╮' | '╯' | '╰')
}

/// Adds `c` in a cell at `x` of a row `w` x `h` points to `shape`. `stroke` is a light line.
pub fn draw(mut shape: Shape, c: char, x: f32, w: f32, h: f32, stroke: f32, color: Color) -> Shape {
    if let Some([x0, y0, x1, y1, alpha]) = block(c) {
        return shape.rect(
            [x + x0 * w, y0 * h, (x1 - x0) * w, (y1 - y0) * h],
            color.alpha(color.a * alpha),
        );
    }
    let (cx, cy) = (x + (w / 2.0).floor(), (h / 2.0).floor());
    // A line of thickness `t` through the centre starts `floor(t / 2)` before it.
    let lo = |center: f32, t: f32| center - (t / 2.0).floor();
    if let Some((dx, dy)) = rounded(c) {
        let t = stroke;
        let (lx, ly) = (lo(cx, t) + t / 2.0, lo(cy, t) + t / 2.0);
        let r = (w.min(h) / 2.0).floor().max(1.0);
        let center = [lx + dx * r, ly + dy * r];
        let arc: Vec<[f32; 2]> = (0..=12)
            .map(|i| {
                let a = i as f32 / 12.0 * std::f32::consts::FRAC_PI_2;
                [center[0] - dx * r * a.sin(), center[1] - dy * r * a.cos()]
            })
            .collect();
        let span = |a: f32, b: f32| (a.min(b), (a - b).abs());
        let (hx, hw) = span(lx + dx * r, if dx > 0.0 { x + w } else { x });
        let (vy, vh) = span(ly + dy * r, if dy > 0.0 { h } else { 0.0 });
        return shape
            .stroke(arc, t, color)
            .rect([hx, ly - t / 2.0, hw, t], color)
            .rect([lx - t / 2.0, vy, t, vh], color);
    }
    let Some([up, right, down, left]) = arms(c) else {
        return shape;
    };
    let heavy = (stroke * 2.0).max(stroke + 1.0);
    let width = |k: u8| if k == 2 { heavy } else { stroke };
    // The lines an arm of kind `k` draws across an axis centred on `c`: (start, thickness).
    let lines = |k: u8, c: f32| -> [(f32, f32); 2] {
        match k {
            0 => [(f32::NAN, 0.0); 2],
            3 => [
                (lo(c, stroke) - stroke, stroke),
                (lo(c, stroke) + stroke, stroke),
            ],
            _ => [(lo(c, width(k)), width(k)); 2],
        }
    };
    // Where a line of an arm, `off` from the axis, meets the arms across it: the near line of
    // the crossing arm on its own side, else the far line of the one on the other side, else
    // the centre. `first` arms (left, up) end there; the others start there.
    let reach = |first: bool, off: f32, same: u8, other: u8, c: f32, t: f32| -> f32 {
        let (low, high) = (
            |k| lines(k, c)[0].0,
            |k: u8| lines(k, c)[1].0 + lines(k, c)[1].1,
        );
        let near_first = |k: u8| lines(k, c)[0].0 + lines(k, c)[0].1;
        let near_second = |k: u8| lines(k, c)[1].0;
        match (off == 0.0, same, other) {
            (true, 0, 0) | (false, 0, 0) => {
                if first {
                    lo(c, t) + t
                } else {
                    lo(c, t)
                }
            }
            (true, a, b) => {
                let ks = [a, b].into_iter().filter(|&k| k != 0);
                if first {
                    ks.map(high).fold(f32::MIN, f32::max)
                } else {
                    ks.map(low).fold(f32::MAX, f32::min)
                }
            }
            (false, 0, k) => {
                if first {
                    high(k)
                } else {
                    low(k)
                }
            }
            (false, k, _) => {
                if first {
                    near_first(k)
                } else {
                    near_second(k)
                }
            }
        }
    };
    for (k, horizontal, first) in [
        (left, true, true),
        (right, true, false),
        (up, false, true),
        (down, false, false),
    ] {
        if k == 0 {
            continue;
        }
        let t = width(k);
        let offsets: &[f32] = if k == 3 { &[-stroke, stroke] } else { &[0.0] };
        for &off in offsets {
            // The crossing arms on this line's side and across from it.
            let (a, b) = if horizontal {
                (up, down)
            } else {
                (left, right)
            };
            let (same, other) = if off < 0.0 {
                (a, b)
            } else if off > 0.0 {
                (b, a)
            } else {
                (a, b)
            };
            if horizontal {
                let at = reach(first, off, same, other, cx, t);
                let (s, e) = if first { (x, at) } else { (at, x + w) };
                shape = shape.rect([s, lo(cy, t) + off, e - s, t], color);
            } else {
                let at = reach(first, off, same, other, cy, t);
                let (s, e) = if first { (0.0, at) } else { (at, h) };
                shape = shape.rect([lo(cx, t) + off, s, t, e - s], color);
            }
        }
    }
    shape
}

/// Arms (up, right, down, left) of a line-drawing character: 1 light, 2 heavy, 3 double.
fn arms(c: char) -> Option<[u8; 4]> {
    let a = match c {
        '─' => [0, 1, 0, 1],
        '━' => [0, 2, 0, 2],
        '│' => [1, 0, 1, 0],
        '┃' => [2, 0, 2, 0],
        '┄' | '┈' | '╌' => [0, 1, 0, 1],
        '┅' | '┉' | '╍' => [0, 2, 0, 2],
        '┆' | '┊' | '╎' => [1, 0, 1, 0],
        '┇' | '┋' | '╏' => [2, 0, 2, 0],
        '┌' => [0, 1, 1, 0],
        '┍' => [0, 2, 1, 0],
        '┎' => [0, 1, 2, 0],
        '┏' => [0, 2, 2, 0],
        '┐' => [0, 0, 1, 1],
        '┑' => [0, 0, 1, 2],
        '┒' => [0, 0, 2, 1],
        '┓' => [0, 0, 2, 2],
        '└' => [1, 1, 0, 0],
        '┕' => [1, 2, 0, 0],
        '┖' => [2, 1, 0, 0],
        '┗' => [2, 2, 0, 0],
        '┘' => [1, 0, 0, 1],
        '┙' => [1, 0, 0, 2],
        '┚' => [2, 0, 0, 1],
        '┛' => [2, 0, 0, 2],
        '├' => [1, 1, 1, 0],
        '┝' => [1, 2, 1, 0],
        '┠' => [2, 1, 2, 0],
        '┣' => [2, 2, 2, 0],
        '┤' => [1, 0, 1, 1],
        '┥' => [1, 0, 1, 2],
        '┨' => [2, 0, 2, 1],
        '┫' => [2, 0, 2, 2],
        '┬' => [0, 1, 1, 1],
        '┯' => [0, 2, 1, 2],
        '┰' => [0, 1, 2, 1],
        '┳' => [0, 2, 2, 2],
        '┴' => [1, 1, 0, 1],
        '┷' => [1, 2, 0, 2],
        '┸' => [2, 1, 0, 1],
        '┻' => [2, 2, 0, 2],
        '┼' => [1, 1, 1, 1],
        '┿' => [1, 2, 1, 2],
        '╂' => [2, 1, 2, 1],
        '╋' => [2, 2, 2, 2],
        '═' => [0, 3, 0, 3],
        '║' => [3, 0, 3, 0],
        '╔' => [0, 3, 3, 0],
        '╗' => [0, 0, 3, 3],
        '╚' => [3, 3, 0, 0],
        '╝' => [3, 0, 0, 3],
        '╠' => [3, 3, 3, 0],
        '╣' => [3, 0, 3, 3],
        '╦' => [0, 3, 3, 3],
        '╩' => [3, 3, 0, 3],
        '╬' => [3, 3, 3, 3],
        '╒' => [0, 3, 1, 0],
        '╓' => [0, 1, 3, 0],
        '╕' => [0, 0, 1, 3],
        '╖' => [0, 0, 3, 1],
        '╘' => [1, 3, 0, 0],
        '╙' => [3, 1, 0, 0],
        '╛' => [1, 0, 0, 3],
        '╜' => [3, 0, 0, 1],
        '╞' => [1, 3, 1, 0],
        '╟' => [3, 1, 3, 0],
        '╡' => [1, 0, 1, 3],
        '╢' => [3, 0, 3, 1],
        '╤' => [0, 3, 1, 3],
        '╥' => [0, 1, 3, 1],
        '╧' => [1, 3, 0, 3],
        '╨' => [3, 1, 0, 1],
        '╪' => [1, 3, 1, 3],
        '╫' => [3, 1, 3, 1],
        '╴' => [0, 0, 0, 1],
        '╵' => [1, 0, 0, 0],
        '╶' => [0, 1, 0, 0],
        '╷' => [0, 0, 1, 0],
        '╸' => [0, 0, 0, 2],
        '╹' => [2, 0, 0, 0],
        '╺' => [0, 2, 0, 0],
        '╻' => [0, 0, 2, 0],
        '╼' => [0, 2, 0, 1],
        '╽' => [1, 0, 2, 0],
        '╾' => [0, 1, 0, 2],
        '╿' => [2, 0, 1, 0],
        _ => return None,
    };
    Some(a)
}

/// The arc's direction from the cell centre: (+1 right / -1 left, +1 down / -1 up).
fn rounded(c: char) -> Option<(f32, f32)> {
    match c {
        '╭' => Some((1.0, 1.0)),
        '╮' => Some((-1.0, 1.0)),
        '╯' => Some((-1.0, -1.0)),
        '╰' => Some((1.0, -1.0)),
        _ => None,
    }
}

/// A block element as a rectangle in cell fractions `[x0, y0, x1, y1]` and its coverage.
fn block(c: char) -> Option<[f32; 5]> {
    let e = |n: u32| n as f32 / 8.0;
    let b = match c {
        '▀' => [0.0, 0.0, 1.0, 0.5, 1.0],
        '▁'..='▇' => [0.0, 1.0 - e(c as u32 - 0x2580), 1.0, 1.0, 1.0],
        '█' => [0.0, 0.0, 1.0, 1.0, 1.0],
        '▉'..='▏' => [0.0, 0.0, e(0x2590 - c as u32), 1.0, 1.0],
        '▐' => [0.5, 0.0, 1.0, 1.0, 1.0],
        '░' => [0.0, 0.0, 1.0, 1.0, 0.25],
        '▒' => [0.0, 0.0, 1.0, 1.0, 0.5],
        '▓' => [0.0, 0.0, 1.0, 1.0, 0.75],
        '▔' => [0.0, 0.0, 1.0, e(1), 1.0],
        '▕' => [e(7), 0.0, 1.0, 1.0, 1.0],
        _ => return None,
    };
    Some(b)
}
