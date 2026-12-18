//! PNG decoding to RGBA8: every color type and bit depth, palettes, tRNS transparency, Adam7
//! interlacing and gAMA correction, with chunk CRCs checked. The size is bounded from the header
//! before any pixel data is inflated, and inflation stops at the size the header implies.

use super::inflate::{self, InflateError};

/// Why a PNG didn't decode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PngError {
    /// Not a PNG signature.
    Signature,
    /// A chunk runs past the end, comes out of order, or is an unknown critical chunk.
    Chunk,
    /// A chunk's CRC doesn't match.
    Crc,
    /// IHDR is malformed or holds an unsupported combination.
    Header,
    /// An indexed image without a usable palette.
    Palette,
    /// The image is larger than allowed.
    TooLarge,
    /// The compressed pixel data is broken or short.
    Data(InflateError),
    /// A filter type outside 0-4.
    Filter,
}

/// A decoded image: `width * height` RGBA pixels, row-major, not premultiplied.
#[derive(Debug)]
pub struct Png {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

const SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];

struct Header {
    width: u32,
    height: u32,
    depth: u8,
    color: u8,
    interlaced: bool,
}

impl Header {
    fn channels(&self) -> usize {
        match self.color {
            0 | 3 => 1,
            4 => 2,
            2 => 3,
            _ => 4,
        }
    }

    fn bits_per_pixel(&self) -> usize {
        self.channels() * self.depth as usize
    }

    fn row_bytes(&self, width: u32) -> usize {
        (width as usize * self.bits_per_pixel()).div_ceil(8)
    }
}

/// Adam7 passes as (x0, y0, dx, dy).
const PASSES: [(u32, u32, u32, u32); 7] = [
    (0, 0, 8, 8),
    (4, 0, 8, 8),
    (0, 4, 4, 8),
    (2, 0, 4, 4),
    (0, 2, 2, 4),
    (1, 0, 2, 2),
    (0, 1, 1, 2),
];

fn pass_size(h: &Header, (x0, y0, dx, dy): (u32, u32, u32, u32)) -> (u32, u32) {
    let w = if h.width > x0 {
        (h.width - x0).div_ceil(dx)
    } else {
        0
    };
    let hh = if h.height > y0 {
        (h.height - y0).div_ceil(dy)
    } else {
        0
    };
    if w == 0 || hh == 0 { (0, 0) } else { (w, hh) }
}

/// Decodes `data` into RGBA if neither side passes `max_side` and the pixels fit in `max_bytes`.
pub fn decode(data: &[u8], max_side: u32, max_bytes: usize) -> Result<Png, PngError> {
    let rest = data.strip_prefix(&SIGNATURE).ok_or(PngError::Signature)?;
    let mut header: Option<Header> = None;
    let mut palette: &[u8] = &[];
    let mut trns: &[u8] = &[];
    let mut idat: Vec<&[u8]> = Vec::new();
    let mut gamma = None;
    let mut srgb = false;
    let mut pos = 0;
    loop {
        let len = rest.get(pos..pos + 4).ok_or(PngError::Chunk)?;
        let len = u32::from_be_bytes(len.try_into().expect("4 bytes")) as usize;
        let end = pos
            .checked_add(12 + len)
            .filter(|&e| e <= rest.len())
            .ok_or(PngError::Chunk)?;
        let kind = &rest[pos + 4..pos + 8];
        let body = &rest[pos + 8..pos + 8 + len];
        let crc = u32::from_be_bytes(rest[end - 4..end].try_into().expect("4 bytes"));
        if crc32(&rest[pos + 4..pos + 8 + len]) != crc {
            return Err(PngError::Crc);
        }
        pos = end;
        if header.is_none() && kind != b"IHDR" {
            return Err(PngError::Chunk);
        }
        match kind {
            b"IHDR" if header.is_none() => header = Some(parse_header(body, max_side, max_bytes)?),
            b"PLTE" => palette = body,
            b"tRNS" => trns = body,
            b"IDAT" => idat.push(body),
            b"gAMA" if body.len() == 4 => {
                gamma = Some(u32::from_be_bytes(body.try_into().expect("4 bytes")))
            }
            b"sRGB" => srgb = true,
            b"IEND" => break,
            _ if kind[0] & 0x20 == 0 => return Err(PngError::Chunk),
            _ => {}
        }
    }
    let h = header.ok_or(PngError::Chunk)?;
    if h.color == 3
        && (palette.is_empty() || !palette.len().is_multiple_of(3) || palette.len() > 768)
    {
        return Err(PngError::Palette);
    }
    let expected = if h.interlaced {
        PASSES
            .iter()
            .map(|&p| match pass_size(&h, p) {
                (0, _) => 0,
                (w, rows) => rows as usize * (1 + h.row_bytes(w)),
            })
            .sum()
    } else {
        h.height as usize * (1 + h.row_bytes(h.width))
    };
    let compressed = if idat.len() == 1 {
        idat[0].to_vec()
    } else {
        idat.concat()
    };
    let mut raw = match inflate::zlib(&compressed, expected) {
        Ok(raw) => raw,
        Err(e) => return Err(PngError::Data(e)),
    };
    if raw.len() < expected {
        return Err(PngError::Data(InflateError::Truncated));
    }
    let mut out = vec![0u8; h.width as usize * h.height as usize * 4];
    let convert = Convert::new(&h, palette, trns, gamma.filter(|_| !srgb));
    if h.interlaced {
        let mut offset = 0;
        for pass in PASSES {
            let (w, rows) = pass_size(&h, pass);
            if w == 0 {
                continue;
            }
            let len = rows as usize * (1 + h.row_bytes(w));
            let data = &mut raw[offset..offset + len];
            offset += len;
            unfilter(data, h.row_bytes(w), bytes_per_pixel(&h))?;
            let stride = 1 + h.row_bytes(w);
            for (r, row) in data.chunks_exact(stride).enumerate() {
                let y = pass.1 + r as u32 * pass.3;
                for i in 0..w {
                    let x = pass.0 + i * pass.2;
                    let at = (y as usize * h.width as usize + x as usize) * 4;
                    out[at..at + 4].copy_from_slice(&convert.pixel(&row[1..], i as usize));
                }
            }
        }
    } else {
        let stride = 1 + h.row_bytes(h.width);
        let data = &mut raw[..expected];
        unfilter(data, h.row_bytes(h.width), bytes_per_pixel(&h))?;
        let width = h.width as usize;
        for (row, dst) in data
            .chunks_exact(stride)
            .zip(out.chunks_exact_mut(width * 4))
        {
            convert.row(&row[1..], dst);
        }
    }
    Ok(Png {
        width: h.width,
        height: h.height,
        rgba: out,
    })
}

fn parse_header(body: &[u8], max_side: u32, max_bytes: usize) -> Result<Header, PngError> {
    let [
        w0,
        w1,
        w2,
        w3,
        h0,
        h1,
        h2,
        h3,
        depth,
        color,
        compression,
        filter,
        interlace,
    ] = *body
    else {
        return Err(PngError::Header);
    };
    let h = Header {
        width: u32::from_be_bytes([w0, w1, w2, w3]),
        height: u32::from_be_bytes([h0, h1, h2, h3]),
        depth,
        color,
        interlaced: interlace == 1,
    };
    let depth_ok = match color {
        0 => matches!(depth, 1 | 2 | 4 | 8 | 16),
        3 => matches!(depth, 1 | 2 | 4 | 8),
        2 | 4 | 6 => matches!(depth, 8 | 16),
        _ => false,
    };
    if !depth_ok
        || compression != 0
        || filter != 0
        || interlace > 1
        || h.width == 0
        || h.height == 0
    {
        return Err(PngError::Header);
    }
    if h.width > max_side
        || h.height > max_side
        || (h.width as u64 * h.height as u64 * 4) > max_bytes as u64
    {
        return Err(PngError::TooLarge);
    }
    Ok(h)
}

fn bytes_per_pixel(h: &Header) -> usize {
    h.bits_per_pixel().div_ceil(8)
}

/// Reverses the per-row filters in place; `data` is rows of a filter byte and `row_bytes`.
fn unfilter(data: &mut [u8], row_bytes: usize, bpp: usize) -> Result<(), PngError> {
    let stride = row_bytes + 1;
    let rows = data.len() / stride;
    for r in 0..rows {
        let (before, rest) = data.split_at_mut(r * stride);
        let prev = if r == 0 {
            None
        } else {
            Some(&before[before.len() - row_bytes..])
        };
        let (filter, row) = rest[..stride].split_first_mut().expect("stride > 0");
        match (*filter, prev) {
            (0, _) => {}
            (1, _) => {
                for i in bpp..row_bytes {
                    row[i] = row[i].wrapping_add(row[i - bpp]);
                }
            }
            (2, None) => {}
            (2, Some(up)) => {
                for (a, &b) in row.iter_mut().zip(up) {
                    *a = a.wrapping_add(b);
                }
            }
            (3, up) => {
                for i in 0..row_bytes {
                    let left = if i >= bpp { row[i - bpp] as u16 } else { 0 };
                    let above = up.map_or(0, |u| u[i] as u16);
                    row[i] = row[i].wrapping_add(((left + above) / 2) as u8);
                }
            }
            (4, up) => {
                for i in 0..row_bytes {
                    let left = if i >= bpp { row[i - bpp] } else { 0 };
                    let above = up.map_or(0, |u| u[i]);
                    let corner = if i >= bpp {
                        up.map_or(0, |u| u[i - bpp])
                    } else {
                        0
                    };
                    row[i] = row[i].wrapping_add(paeth(left, above, corner));
                }
            }
            _ => return Err(PngError::Filter),
        }
    }
    Ok(())
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = a as i16 + b as i16 - c as i16;
    let (pa, pb, pc) = (
        (p - a as i16).abs(),
        (p - b as i16).abs(),
        (p - c as i16).abs(),
    );
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

/// Turns unfiltered scanline samples into RGBA.
struct Convert<'a> {
    depth: u8,
    color: u8,
    palette: [[u8; 4]; 256],
    /// The transparent gray or RGB sample (tRNS), at full sample precision.
    key: Option<[u16; 3]>,
    gamma: Option<Box<[u8; 256]>>,
    _trns: std::marker::PhantomData<&'a [u8]>,
}

impl Convert<'_> {
    fn new<'a>(h: &Header, palette: &[u8], trns: &[u8], gamma: Option<u32>) -> Convert<'a> {
        let mut table = [[0, 0, 0, 255]; 256];
        for (i, rgb) in palette.as_chunks::<3>().0.iter().enumerate().take(256) {
            table[i] = [rgb[0], rgb[1], rgb[2], 255];
        }
        let sample = |i: usize| trns.get(i..i + 2).map(|s| u16::from_be_bytes([s[0], s[1]]));
        let key = match h.color {
            3 => {
                for (i, &a) in trns.iter().enumerate().take(256) {
                    table[i][3] = a;
                }
                None
            }
            0 => sample(0).map(|g| [g, g, g]),
            2 => match (sample(0), sample(2), sample(4)) {
                (Some(r), Some(g), Some(b)) => Some([r, g, b]),
                _ => None,
            },
            _ => None,
        };
        let gamma = gamma
            .map(|g| g as f64 / 100_000.0)
            .filter(|g| *g > 0.0 && (g - 1.0 / 2.2).abs() > 0.0001);
        let gamma = gamma.map(|g| {
            let exponent = 1.0 / (g * 2.2);
            let mut lut = Box::new([0u8; 256]);
            for (i, v) in lut.iter_mut().enumerate() {
                *v = ((i as f64 / 255.0).powf(exponent) * 255.0).round() as u8;
            }
            lut
        });
        Convert {
            depth: h.depth,
            color: h.color,
            palette: table,
            key,
            gamma,
            _trns: std::marker::PhantomData,
        }
    }

    fn row(&self, row: &[u8], dst: &mut [u8]) {
        match (self.color, self.depth, self.key, &self.gamma) {
            (6, 8, _, None) => dst.copy_from_slice(&row[..dst.len()]),
            (2, 8, None, None) => {
                for (px, rgb) in dst
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(row.as_chunks::<3>().0)
                {
                    px.copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
                }
            }
            _ => {
                for (x, px) in dst.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    px.copy_from_slice(&self.pixel(row, x));
                }
            }
        }
    }

    /// The RGBA value of pixel `x` of an unfiltered scanline.
    fn pixel(&self, row: &[u8], x: usize) -> [u8; 4] {
        let d = self.depth as usize;
        let channels = match self.color {
            0 | 3 => 1,
            4 => 2,
            2 => 3,
            _ => 4,
        };
        let raw = |c: usize| -> u16 {
            let i = x * channels + c;
            match d {
                16 => u16::from_be_bytes([row[2 * i], row[2 * i + 1]]),
                8 => row[i] as u16,
                _ => {
                    let bit = i * d;
                    ((row[bit / 8] >> (8 - d - bit % 8)) & ((1 << d) - 1) as u8) as u16
                }
            }
        };
        let scale = |v: u16| -> u8 {
            match d {
                16 => (v >> 8) as u8,
                8 => v as u8,
                _ => (v as u32 * 255 / ((1u32 << d) - 1)) as u8,
            }
        };
        let mut px = match self.color {
            3 => return self.palette[raw(0) as usize],
            0 => {
                let g = raw(0);
                let a = if self.key.is_some_and(|k| k[0] == g) {
                    0
                } else {
                    255
                };
                [scale(g), scale(g), scale(g), a]
            }
            4 => {
                let g = scale(raw(0));
                [g, g, g, scale(raw(1))]
            }
            2 => {
                let rgb = [raw(0), raw(1), raw(2)];
                let a = if self.key == Some(rgb) { 0 } else { 255 };
                [scale(rgb[0]), scale(rgb[1]), scale(rgb[2]), a]
            }
            _ => [scale(raw(0)), scale(raw(1)), scale(raw(2)), scale(raw(3))],
        };
        if let Some(lut) = &self.gamma {
            for c in &mut px[..3] {
                *c = lut[*c as usize];
            }
        }
        px
    }
}

/// CRC-32 (IEEE) as PNG chunks use it.
pub(crate) fn crc32(data: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0u32; 256];
        let mut i = 0;
        while i < 256 {
            let mut c = i as u32;
            let mut k = 0;
            while k < 8 {
                c = if c & 1 != 0 {
                    0xEDB8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
                k += 1;
            }
            table[i] = c;
            i += 1;
        }
        table
    };
    !data.iter().fold(!0u32, |c, &b| {
        TABLE[((c ^ b as u32) & 0xff) as usize] ^ (c >> 8)
    })
}
