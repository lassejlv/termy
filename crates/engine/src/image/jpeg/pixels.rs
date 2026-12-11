//! From coefficients to RGBA: dequantization and the inverse DCT (stb_image's integer version
//! of libjpeg's), libjpeg's "fancy" chroma upsampling for 2x factors, color conversion
//! (grayscale, YCbCr, RGB, Adobe CMYK and YCCK) and EXIF orientation.

/// The integer 1-D IDCT, with constants scaled by 4096.
#[inline]
fn idct_1d(s: [i64; 8]) -> ([i64; 4], [i64; 4]) {
    let f = |x: f64| (x * 4096.0 + 0.5) as i64;
    let (p2, p3) = (s[2], s[6]);
    let p1 = (p2 + p3) * f(0.541_196_1);
    let t2 = p1 + p3 * f(-1.847_759_065);
    let t3 = p1 + p2 * f(0.765_366_865);
    let (t0, t1) = ((s[0] + s[4]) * 4096, (s[0] - s[4]) * 4096);
    let x = [t0 + t3, t1 + t2, t1 - t2, t0 - t3];
    let (mut t0, mut t1, mut t2, mut t3) = (s[7], s[5], s[3], s[1]);
    let (mut p3, mut p4) = (t0 + t2, t1 + t3);
    let (mut p1, mut p2) = (t0 + t3, t1 + t2);
    let p5 = (p3 + p4) * f(1.175_875_602);
    t0 *= f(0.298_631_336);
    t1 *= f(2.053_119_869);
    t2 *= f(3.072_711_026);
    t3 *= f(1.501_321_110);
    p1 = p5 + p1 * f(-0.899_976_223);
    p2 = p5 + p2 * f(-2.562_915_447);
    p3 *= f(-1.961_570_560);
    p4 *= f(-0.390_180_644);
    t3 += p1 + p4;
    t2 += p2 + p3;
    t1 += p2 + p4;
    t0 += p1 + p3;
    (x, [t0, t1, t2, t3])
}

/// Dequantizes and inverse-transforms one block into 8x8 samples at `out` (row stride `stride`).
pub fn idct_block(coefs: &[i16; 64], quant: &[u16; 64], out: &mut [u8], stride: usize) {
    let mut v = [0i64; 64];
    for i in 0..8 {
        let c = |r: usize| coefs[r * 8 + i] as i64 * quant[r * 8 + i] as i64;
        if (1..8).all(|r| coefs[r * 8 + i] == 0) {
            let dc = c(0) * 4;
            for r in 0..8 {
                v[r * 8 + i] = dc;
            }
            continue;
        }
        let (x, t) = idct_1d([c(0), c(1), c(2), c(3), c(4), c(5), c(6), c(7)]);
        let x = x.map(|x| x + 512);
        v[i] = (x[0] + t[3]) >> 10;
        v[56 + i] = (x[0] - t[3]) >> 10;
        v[8 + i] = (x[1] + t[2]) >> 10;
        v[48 + i] = (x[1] - t[2]) >> 10;
        v[16 + i] = (x[2] + t[1]) >> 10;
        v[40 + i] = (x[2] - t[1]) >> 10;
        v[24 + i] = (x[3] + t[0]) >> 10;
        v[32 + i] = (x[3] - t[0]) >> 10;
    }
    let clamp = |x: i64| (x >> 17).clamp(0, 255) as u8;
    for r in 0..8 {
        let row: [i64; 8] = v[r * 8..r * 8 + 8].try_into().expect("8 values");
        let (x, t) = idct_1d(row);
        let x = x.map(|x| x + 65536 + (128 << 17));
        let o = &mut out[r * stride..r * stride + 8];
        o[0] = clamp(x[0] + t[3]);
        o[7] = clamp(x[0] - t[3]);
        o[1] = clamp(x[1] + t[2]);
        o[6] = clamp(x[1] - t[2]);
        o[2] = clamp(x[2] + t[1]);
        o[5] = clamp(x[2] - t[1]);
        o[3] = clamp(x[3] + t[0]);
        o[4] = clamp(x[3] - t[0]);
    }
}

/// A component plane of `w` x `h` samples (row stride `stride`) brought to `width` x
/// `height`, upsampled by `sx` x `sy`: libjpeg's triangle filter for 2x, replication else.
pub fn upsample(
    plane: &[u8],
    (w, h, stride): (usize, usize, usize),
    (sx, sy): (usize, usize),
    (width, height): (usize, usize),
) -> Vec<u8> {
    let mut out = vec![0u8; width * height];
    let at = |x: usize, y: usize| plane[y.min(h - 1) * stride + x.min(w - 1)] as u32;
    for y in 0..height {
        let row = &mut out[y * width..(y + 1) * width];
        match (sx, sy) {
            (1, 1) => {
                for (x, o) in row.iter_mut().enumerate() {
                    *o = at(x, y) as u8;
                }
            }
            (2, 1) | (2, 2) | (1, 2) => {
                // libjpeg's triangle filter, with its alternating rounding biases: 3/4 the
                // nearest sample, 1/4 the next one away, first down the rows, then across.
                let (cy, far, odd_row) = if sy == 2 {
                    let cy = y / 2;
                    if y % 2 == 0 {
                        (cy, cy.saturating_sub(1), false)
                    } else {
                        (cy, (cy + 1).min(h - 1), true)
                    }
                } else {
                    (y, y, false)
                };
                let col = |x: usize| 3 * at(x, cy) + at(x, far);
                if sx == 1 {
                    let bias = if odd_row { 2 } else { 1 };
                    for (x, o) in row.iter_mut().enumerate() {
                        *o = ((col(x) + bias) >> 2) as u8;
                    }
                    continue;
                }
                // Across: rows of samples (h2v1) or of column sums (h2v2).
                let (shift, even_bias, odd_bias) = if sy == 2 { (4, 8, 7) } else { (2, 1, 2) };
                let sample = |n: usize| if sy == 2 { col(n) } else { at(n, cy) };
                for (x, o) in row.iter_mut().enumerate() {
                    let cx = x / 2;
                    let c = sample(cx);
                    let (side, bias) = if x % 2 == 0 {
                        (if cx == 0 { c } else { sample(cx - 1) }, even_bias)
                    } else {
                        (if cx + 1 >= w { c } else { sample(cx + 1) }, odd_bias)
                    };
                    *o = ((3 * c + side + bias) >> shift) as u8;
                }
            }
            _ => {
                for (x, o) in row.iter_mut().enumerate() {
                    *o = at(x / sx, y / sy) as u8;
                }
            }
        }
    }
    out
}

/// How the planes' samples become RGB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
    Gray,
    YCbCr,
    Rgb,
    /// Adobe CMYK (stored inverted).
    Cmyk,
    /// Adobe YCCK.
    Ycck,
}

fn ycc(y: i32, cb: i32, cr: i32) -> [u8; 3] {
    let (cb, cr) = (cb - 128, cr - 128);
    let r = y + ((91_881 * cr + 32_768) >> 16);
    let g = y + ((-22_554 * cb - 46_802 * cr + 32_768) >> 16);
    let b = y + ((116_130 * cb + 32_768) >> 16);
    [r, g, b].map(|v| v.clamp(0, 255) as u8)
}

/// Interleaves full-size planes into RGBA.
pub fn to_rgba(planes: &[Vec<u8>], color: Color, len: usize) -> Vec<u8> {
    (0..len)
        .flat_map(|i| {
            let s = |c: usize| planes[c][i] as i32;
            let [r, g, b] = match color {
                Color::Gray => [s(0) as u8; 3],
                Color::Rgb => [s(0) as u8, s(1) as u8, s(2) as u8],
                Color::YCbCr => ycc(s(0), s(1), s(2)),
                Color::Cmyk => [0, 1, 2].map(|c| (s(c) * s(3) / 255) as u8),
                Color::Ycck => ycc(s(0), s(1), s(2)).map(|v| ((255 - v as i32) * s(3) / 255) as u8),
            };
            [r, g, b, 255]
        })
        .collect()
}

/// Applies EXIF orientation `o` (1-8) to `w` x `h` RGBA; returns the new size.
pub fn orient(rgba: Vec<u8>, w: usize, h: usize, o: u16) -> (Vec<u8>, usize, usize) {
    if !(2..=8).contains(&o) {
        return (rgba, w, h);
    }
    let (ow, oh) = if o >= 5 { (h, w) } else { (w, h) };
    let mut out = vec![0u8; rgba.len()];
    for y in 0..oh {
        for x in 0..ow {
            let (sx, sy) = match o {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (y, h - 1 - x),
                7 => (w - 1 - y, h - 1 - x),
                _ => (w - 1 - y, x),
            };
            let (d, s) = ((y * ow + x) * 4, (sy * w + sx) * 4);
            out[d..d + 4].copy_from_slice(&rgba[s..s + 4]);
        }
    }
    (out, ow, oh)
}
