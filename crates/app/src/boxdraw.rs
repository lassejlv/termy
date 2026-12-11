//! Box drawing (U+2500..U+257F, the diagonals ╱ ╲ ╳ corner to corner), block elements
//! (U+2580..U+259F), braille (U+2800..U+28FF, in runs of three cells or more: see
//! `screen::row`),
//! sextants and eighth blocks (Symbols for Legacy Computing) and the powerline separators
//! (U+E0B0..U+E0BF) drawn as vector shapes that fill the whole cell, so lines, graphs and
//! status bars join across rows and columns whatever the line height. Font glyphs for these
//! stop at the font's ascent and descent and leave gaps between rows, and most fonts lack the
//! sextants.
//!
//! Also the media symbols ⏴⏵⏶⏷⏸⏹⏺, ⧉ and ⎿, which TUIs such as Claude Code use as status
//! marks in the text colour: the only font most Linux systems have for the media symbols is the
//! colour emoji font, which ignores the colour and is twice too wide, and CJK fonts draw ⎿ an em
//! wide, so it shrinks to a speck in one cell.

use rune::Color;
use rune::shape::Shape;

/// Whether `c` is drawn here rather than by the font.
pub fn covers(c: char) -> bool {
    arms(c).is_some()
        || block(c).is_some()
        || matches!(c, '╭' | '╮' | '╯' | '╰' | '╱' | '╲' | '╳')
        || cells(c).is_some()
        || powerline(c).is_some()
        || pictograph(c).is_some()
}

/// Adds `c` in a cell at `x` of a row `w` x `h` points to `shape`. `stroke` is a light line.
pub fn draw(mut shape: Shape, c: char, x: f32, w: f32, h: f32, stroke: f32, color: Color) -> Shape {
    if let Some([x0, y0, x1, y1, alpha]) = block(c) {
        return shape.rect(
            [x + x0 * w, y0 * h, (x1 - x0) * w, (y1 - y0) * h],
            color.alpha(color.a * alpha),
        );
    }
    if let Some((cols, rows, mask, dots)) = cells(c) {
        return draw_cells(shape, (cols, rows, mask, dots), x, w, h, color);
    }
    if let Some(glyph) = powerline(c) {
        let at = |[px, py]: [f32; 2]| [x + px * w, py * h];
        return match glyph {
            Glyph::Fill(points) => {
                shape.fill(points.iter().copied().map(at).collect::<Vec<_>>(), color)
            }
            Glyph::Line(points) => shape.stroke(
                points.iter().copied().map(at).collect::<Vec<_>>(),
                stroke,
                color,
            ),
            Glyph::Half { right, fill } => {
                // Half an ellipse from the top to the bottom of the flat edge, through the middle
                // of the other edge.
                let arc: Vec<[f32; 2]> = (0..=16)
                    .map(|i| {
                        let a = i as f32 / 16.0 * std::f32::consts::PI;
                        let dx = a.sin();
                        at([if right { dx } else { 1.0 - dx }, 0.5 - 0.5 * a.cos()])
                    })
                    .collect();
                if fill {
                    shape.fill(arc, color)
                } else {
                    shape.stroke(arc, stroke, color)
                }
            }
        };
    }
    if let Some(p) = pictograph(c) {
        return draw_pictograph(shape, p, x, w, h, stroke, color);
    }
    if let Some((n, vertical, heavy)) = dashes(c) {
        let t = if heavy {
            (stroke * 2.0).max(stroke + 1.0)
        } else {
            stroke
        };
        let (len, across) = if vertical {
            (h, x + (w / 2.0).floor())
        } else {
            (w, (h / 2.0).floor())
        };
        // Dashes of whole points from whole points of the cell, so every dash of a cell snaps to
        // the same length however the cell sits on the pixel grid.
        let slot = len / f32::from(n);
        let dash = (slot / 2.0).round().max(1.0);
        for i in 0..n {
            let start = (f32::from(i) * slot + (slot - dash) / 2.0).round();
            let rect = if vertical {
                [across - (t / 2.0).floor(), start, t, dash]
            } else {
                [x + start, across - (t / 2.0).floor(), dash, t]
            };
            shape = shape.rect(rect, color);
        }
        return shape;
    }
    if matches!(c, '╱' | '╲' | '╳') {
        // Corner to corner, so diagonals in neighbouring cells meet at their corners.
        if c != '╲' {
            shape = shape.stroke(vec![[x, h], [x + w, 0.0]], stroke, color);
        }
        if c != '╱' {
            shape = shape.stroke(vec![[x, 0.0], [x + w, h]], stroke, color);
        }
        return shape;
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

/// Dashed lines: how many dashes a cell holds, whether the line is vertical, whether heavy.
fn dashes(c: char) -> Option<(u8, bool, bool)> {
    Some(match c {
        '╌' => (2, false, false),
        '╍' => (2, false, true),
        '╎' => (2, true, false),
        '╏' => (2, true, true),
        '┄' => (3, false, false),
        '┅' => (3, false, true),
        '┆' => (3, true, false),
        '┇' => (3, true, true),
        '┈' => (4, false, false),
        '┉' => (4, false, true),
        '┊' => (4, true, false),
        '┋' => (4, true, true),
        _ => return None,
    })
}

/// A character made of a grid of filled parts: (columns, rows, which parts, row-major from the
/// top left, and whether they are braille dots rather than whole parts). Quadrants are 2x2,
/// sextants 2x3, braille 2x4.
fn cells(c: char) -> Option<(u8, u8, u8, bool)> {
    let code = c as u32;
    match code {
        0x2596..=0x259F => {
            // ▖▗▘▙▚▛▜▝▞▟ as bits upper left 1, upper right 2, lower left 4, lower right 8.
            const QUADRANTS: [u8; 10] = [4, 8, 1, 13, 9, 7, 11, 2, 6, 14];
            Some((2, 2, QUADRANTS[(code - 0x2596) as usize], false))
        }
        0x1FB00..=0x1FB3B => {
            // The 60 sextants are the 2x3 patterns in order, without the empty, left half,
            // right half and full ones (which are space, ▌, ▐ and █).
            let mut mask = code - 0x1FB00 + 1;
            if mask >= 21 {
                mask += 1;
            }
            if mask >= 42 {
                mask += 1;
            }
            Some((2, 3, mask as u8, false))
        }
        0x2801..=0x28FF => {
            // Dots 1-2-3 down the left, 4-5-6 down the right, 7 and 8 at the bottom.
            let bits = (code - 0x2800) as u8;
            let mut mask = 0u8;
            for (bit, part) in [
                (0, 0),
                (1, 2),
                (2, 4),
                (3, 1),
                (4, 3),
                (5, 5),
                (6, 6),
                (7, 7),
            ] {
                if bits & 1 << bit != 0 {
                    mask |= 1 << part;
                }
            }
            Some((2, 4, mask, true))
        }
        _ => None,
    }
}

fn draw_cells(
    mut shape: Shape,
    (cols, rows, mask, dots): (u8, u8, u8, bool),
    x: f32,
    w: f32,
    h: f32,
    color: Color,
) -> Shape {
    // Parts are unrounded: the renderer snaps every edge to the pixel grid, so parts and
    // neighbouring cells share their edges exactly (rounding inside the cell left a pixel seam
    // between cells a fractional advance wide). Dots sit on whole points, so the dots of every
    // cell space alike.
    let edge = |len: f32, n: u8, i: u8| {
        let at = len * f32::from(i) / f32::from(n);
        if dots { at.round() } else { at }
    };
    let dot = (w / 4.0).min(h / 8.0).round().max(1.0);
    for part in 0..cols * rows {
        if mask & 1 << part == 0 {
            continue;
        }
        let (col, row) = (part % cols, part / cols);
        let (x0, x1) = (edge(w, cols, col), edge(w, cols, col + 1));
        let (y0, y1) = (edge(h, rows, row), edge(h, rows, row + 1));
        let rect = if dots {
            let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
            [
                x + (cx - dot / 2.0).round(),
                (cy - dot / 2.0).round(),
                dot,
                dot,
            ]
        } else {
            [x + x0, y0, x1 - x0, y1 - y0]
        };
        shape = shape.rect(rect, color);
    }
    shape
}

/// A powerline separator as a polygon in cell fractions, filled or stroked, or a half ellipse
/// bulging right or left.
enum Glyph {
    Fill(&'static [[f32; 2]]),
    Line(&'static [[f32; 2]]),
    Half { right: bool, fill: bool },
}

fn powerline(c: char) -> Option<Glyph> {
    Some(match c {
        '\u{E0B0}' => Glyph::Fill(&[[0.0, 0.0], [1.0, 0.5], [0.0, 1.0]]),
        '\u{E0B1}' => Glyph::Line(&[[0.0, 0.0], [1.0, 0.5], [0.0, 1.0]]),
        '\u{E0B2}' => Glyph::Fill(&[[1.0, 0.0], [0.0, 0.5], [1.0, 1.0]]),
        '\u{E0B3}' => Glyph::Line(&[[1.0, 0.0], [0.0, 0.5], [1.0, 1.0]]),
        '\u{E0B4}' => Glyph::Half {
            right: true,
            fill: true,
        },
        '\u{E0B5}' => Glyph::Half {
            right: true,
            fill: false,
        },
        '\u{E0B6}' => Glyph::Half {
            right: false,
            fill: true,
        },
        '\u{E0B7}' => Glyph::Half {
            right: false,
            fill: false,
        },
        '\u{E0B8}' => Glyph::Fill(&[[0.0, 0.0], [1.0, 1.0], [0.0, 1.0]]),
        '\u{E0BA}' => Glyph::Fill(&[[1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]),
        '\u{E0BC}' => Glyph::Fill(&[[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]),
        '\u{E0BE}' => Glyph::Fill(&[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]]),
        '\u{E0B9}' => Glyph::Line(&[[0.0, 0.0], [1.0, 1.0]]),
        '\u{E0BB}' => Glyph::Line(&[[1.0, 0.0], [0.0, 1.0]]),
        '\u{E0BD}' => Glyph::Line(&[[1.0, 0.0], [0.0, 1.0]]),
        '\u{E0BF}' => Glyph::Line(&[[0.0, 0.0], [1.0, 1.0]]),
        _ => return None,
    })
}

/// A media symbol or ⧉, drawn in a square centred in the cell, or ⎿.
#[derive(Clone, Copy)]
enum Pictograph {
    /// ⏴⏵⏶⏷: a filled triangle pointing along `(dx, dy)`.
    Triangle(f32, f32),
    Pause,
    Stop,
    Record,
    JoinedSquares,
    /// ⎿: a light line down from the cap height to the baseline, then on to the right edge.
    Corner,
}

fn pictograph(c: char) -> Option<Pictograph> {
    Some(match c {
        '\u{23F4}' => Pictograph::Triangle(-1.0, 0.0),
        '\u{23F5}' => Pictograph::Triangle(1.0, 0.0),
        '\u{23F6}' => Pictograph::Triangle(0.0, -1.0),
        '\u{23F7}' => Pictograph::Triangle(0.0, 1.0),
        '\u{23F8}' => Pictograph::Pause,
        '\u{23F9}' => Pictograph::Stop,
        '\u{23FA}' => Pictograph::Record,
        '\u{29C9}' => Pictograph::JoinedSquares,
        '\u{23BF}' => Pictograph::Corner,
        _ => return None,
    })
}

/// Draws `p` in a cell at `x` of a row `w` x `h` points.
fn draw_pictograph(
    shape: Shape,
    p: Pictograph,
    x: f32,
    w: f32,
    h: f32,
    stroke: f32,
    color: Color,
) -> Shape {
    let (cx, cy, d) = (x + w / 2.0, h / 2.0, w.min(h) * 0.85);
    let r = d / 2.0;
    match p {
        Pictograph::Corner => {
            // A monospace font's cap height and baseline sit about 0.75 and 0.6 advances from
            // the middle of a cell whatever the line height.
            let vx = x + (w * 0.25).floor();
            let top = (cy - 0.75 * w).max(0.0);
            let base = (cy + 0.6 * w).min(h - stroke);
            shape
                .rect([vx, top, stroke, base + stroke - top], color)
                .rect([vx, base, x + w - vx, stroke], color)
        }
        Pictograph::Triangle(dx, dy) => {
            // Tip at 0.45 of the square past the centre, base 0.4 before it.
            let (tip, back) = (0.45 * d, 0.4 * d);
            let at = |along: f32, across: f32| {
                [cx + dx * along - dy * across, cy + dy * along + dx * across]
            };
            shape.fill(vec![at(-back, -r), at(tip, 0.0), at(-back, r)], color)
        }
        Pictograph::Pause => {
            let bar = 0.3 * d;
            shape
                .rect([cx - 0.4 * d, cy - r, bar, d], color)
                .rect([cx + 0.1 * d, cy - r, bar, d], color)
        }
        Pictograph::Stop => {
            let s = 0.85 * d;
            shape.rect([cx - s / 2.0, cy - s / 2.0, s, s], color)
        }
        Pictograph::Record => shape.rounded_rect([cx - r, cy - r, d, d], r, color),
        Pictograph::JoinedSquares => {
            let s = 0.7 * d;
            let square = |shape: Shape, x: f32, y: f32| {
                shape
                    .rect([x, y, s, stroke], color)
                    .rect([x, y + s - stroke, s, stroke], color)
                    .rect([x, y, stroke, s], color)
                    .rect([x + s - stroke, y, stroke, s], color)
            };
            let (x0, y0) = (cx - r, cy - r);
            square(square(shape, x0, y0), x0 + d - s, y0 + d - s)
        }
    }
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
        // Symbols for Legacy Computing: vertical and horizontal one-eighth bars, and the upper
        // blocks between the eighths ▔ and ▀ leave out.
        '\u{1FB70}'..='\u{1FB75}' => {
            let i = e(c as u32 - 0x1FB6F);
            [i, 0.0, i + e(1), 1.0, 1.0]
        }
        '\u{1FB76}'..='\u{1FB7B}' => {
            let i = e(c as u32 - 0x1FB75);
            [0.0, i, 1.0, i + e(1), 1.0]
        }
        '\u{1FB82}' => [0.0, 0.0, 1.0, e(2), 1.0],
        '\u{1FB83}' => [0.0, 0.0, 1.0, e(3), 1.0],
        '\u{1FB84}' => [0.0, 0.0, 1.0, e(5), 1.0],
        '\u{1FB85}' => [0.0, 0.0, 1.0, e(6), 1.0],
        '\u{1FB86}' => [0.0, 0.0, 1.0, e(7), 1.0],
        _ => return None,
    };
    Some(b)
}

#[cfg(test)]
mod tests {
    use rune::shape::Op;

    use super::*;

    fn rects(shape: &Shape) -> Vec<[f32; 4]> {
        shape
            .ops
            .iter()
            .filter_map(|op| match op {
                Op::Rect { rect, .. } => Some(*rect),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn quadrants_end_where_the_next_cell_starts_on_a_fractional_advance() {
        let w = 8.4;
        let shape = draw(Shape::new(), '▛', w, w, 22.0, 1.0, Color::WHITE);
        let right = rects(&shape)
            .iter()
            .map(|r| r[0] + r[2])
            .fold(f32::MIN, f32::max);
        assert_eq!(right, 2.0 * w);
    }

    #[test]
    fn diagonals_run_corner_to_corner() {
        let strokes = |c| {
            draw(Shape::new(), c, 8.4, 8.4, 19.5, 1.0, Color::WHITE)
                .ops
                .into_iter()
                .filter_map(|op| match op {
                    Op::Stroke { points, .. } => Some(points),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert!(covers('╱') && covers('╲') && covers('╳'));
        assert_eq!(strokes('╱'), [vec![[8.4, 19.5], [16.8, 0.0]]]);
        assert_eq!(strokes('╲'), [vec![[8.4, 0.0], [16.8, 19.5]]]);
        assert_eq!(strokes('╳').len(), 2);
    }

    #[test]
    fn dashes_are_whole_points_long_on_a_fractional_advance() {
        for c in ['┄', '┈', '╌', '┅'] {
            let shape = draw(Shape::new(), c, 12.6, 8.4, 22.0, 1.0, Color::WHITE);
            let rects = rects(&shape);
            assert!(rects.len() >= 2, "{c}");
            for r in &rects {
                assert_eq!(r[2], r[2].round(), "{c} {r:?}");
                assert!((r[0] - 12.6).fract().abs() < 1e-4, "{c} {r:?}");
            }
        }
    }

    #[test]
    fn agent_status_marks_and_powerline_caps_are_drawn_here() {
        for c in [
            '⏴', '⏵', '⏶', '⏷', '⏸', '⏹', '⏺', '⧉', '⎿', '\u{E0B4}', '\u{E0B5}', '\u{E0B6}',
            '\u{E0B7}',
        ] {
            assert!(covers(c), "{c}");
            let shape = draw(Shape::new(), c, 0.0, 8.4, 22.0, 1.0, Color::WHITE);
            assert!(!shape.ops.is_empty(), "{c}");
        }
    }

    #[test]
    fn the_record_mark_is_a_dot_in_the_text_colour_inside_its_cell() {
        let green = crate::colors::color(termy_engine::Rgb {
            r: 95,
            g: 215,
            b: 95,
        });
        let shape = draw(Shape::new(), '⏺', 8.4, 8.4, 22.0, 1.0, green);
        let [Op::Rect { rect, radii, color }] = shape.ops.as_slice() else {
            panic!("{:?}", shape.ops);
        };
        assert_eq!(*color, green);
        assert!(rect[0] >= 8.4 && rect[0] + rect[2] <= 16.8, "{rect:?}");
        assert_eq!(radii[0], rect[2] / 2.0);
    }
}
