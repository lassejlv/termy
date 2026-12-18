//! JPEG decoding: baseline, extended and progressive Huffman-coded images with 1, 3 or 4
//! components, any sampling factors, restart intervals and EXIF orientation. Arithmetic-coded,
//! lossless and hierarchical JPEGs are refused. Bounded by a side limit and a byte budget
//! before any large allocation; truncated or corrupt data decodes to what it holds.

mod entropy;
mod pixels;

use entropy::{Bits, Huffman, Scan, ZIGZAG};
use pixels::Color;

#[derive(Debug)]
pub struct Jpeg {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct JpegError(pub &'static str);

struct Component {
    id: u8,
    h: usize,
    v: usize,
    quant: usize,
    /// Blocks per row and column, padded to whole MCUs.
    bw: usize,
    bh: usize,
    coefs: Vec<[i16; 64]>,
    dc: usize,
    ac: usize,
    pred: i32,
    /// Lowest bit already transmitted per coefficient, or -1 before its first scan.
    precision: [i8; 64],
}

struct Frame {
    visits_left: usize,
    width: usize,
    height: usize,
    progressive: bool,
    comps: Vec<Component>,
    hmax: usize,
    vmax: usize,
    mcux: usize,
    mcuy: usize,
}

#[derive(Default)]
struct State {
    quant: [Option<[u16; 64]>; 4],
    dc: [Option<Huffman>; 4],
    ac: [Option<Huffman>; 4],
    restart: usize,
    frame: Option<Frame>,
    adobe: Option<u8>,
    jfif: bool,
    orientation: u16,
}

fn u16_at(d: &[u8], i: usize) -> Result<usize, JpegError> {
    d.get(i..i + 2)
        .map(|b| u16::from_be_bytes([b[0], b[1]]) as usize)
        .ok_or(JpegError("truncated"))
}

pub fn decode(data: &[u8], max_side: u32, max_bytes: usize) -> Result<Jpeg, JpegError> {
    if !data.starts_with(&[0xff, 0xd8]) {
        return Err(JpegError("not a JPEG"));
    }
    let mut st = State::default();
    let mut at = 2;
    let mut scanned = false;
    loop {
        match segment(data, at, &mut st, max_side, max_bytes) {
            Ok(Some((next, scan))) => {
                at = next;
                scanned |= scan;
            }
            Ok(None) => break,
            // Damage after image data keeps what decoded, as libjpeg does.
            Err(_) if scanned => break,
            Err(e) => return Err(e),
        }
    }
    let frame = st.frame.as_ref().ok_or(JpegError("no frame"))?;
    if !scanned {
        return Err(JpegError("no scan"));
    }
    finish(frame, &st)
}

/// The marker segment at `at`: where the next one starts and whether it was a scan, or `None`
/// at the end of the image.
fn segment(
    data: &[u8],
    mut at: usize,
    st: &mut State,
    max_side: u32,
    max_bytes: usize,
) -> Result<Option<(usize, bool)>, JpegError> {
    while data.get(at) == Some(&0xff) && data.get(at + 1) == Some(&0xff) {
        at += 1;
    }
    let (Some(&0xff), Some(&marker)) = (data.get(at), data.get(at + 1)) else {
        return Ok(None);
    };
    at += 2;
    match marker {
        0xd9 => return Ok(None),
        0x01 | 0xd0..=0xd8 => return Ok(Some((at, false))),
        _ => {}
    }
    let len = u16_at(data, at)?;
    let seg = data
        .get(at + 2..at + len.max(2))
        .ok_or(JpegError("truncated"))?;
    let next = at + len.max(2);
    match marker {
        0xc0..=0xc2 if st.frame.is_some() => return Err(JpegError("duplicate frame")),
        0xc0..=0xc2 => st.frame = Some(frame(seg, marker == 0xc2, max_side, max_bytes)?),
        0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => {
            return Err(JpegError("unsupported JPEG process"));
        }
        0xc4 => huffman_tables(seg, st)?,
        0xdb => quant_tables(seg, st)?,
        0xdd => st.restart = u16_at(seg, 0)?,
        0xe0 => st.jfif |= seg.starts_with(b"JFIF\0"),
        0xe1 => st.orientation = exif_orientation(seg).unwrap_or(st.orientation),
        0xee if seg.starts_with(b"Adobe") && seg.len() >= 12 => st.adobe = Some(seg[11]),
        0xda => return Ok(Some((scan(data, next, seg, st)?, true))),
        _ => {}
    }
    Ok(Some((next, false)))
}

fn frame(
    seg: &[u8],
    progressive: bool,
    max_side: u32,
    max_bytes: usize,
) -> Result<Frame, JpegError> {
    if seg.len() < 6 || seg[0] != 8 {
        return Err(JpegError("only 8-bit JPEGs"));
    }
    let (height, width) = (u16_at(seg, 1)?, u16_at(seg, 3)?);
    let n = seg[5] as usize;
    if width == 0 || height == 0 || width > max_side as usize || height > max_side as usize {
        return Err(JpegError("bad size"));
    }
    if width * height * 4 > max_bytes {
        return Err(JpegError("too large"));
    }
    if !matches!(n, 1 | 3 | 4) || seg.len() < 6 + 3 * n {
        return Err(JpegError("bad components"));
    }
    let mut comps = Vec::new();
    for c in seg[6..6 + 3 * n].as_chunks::<3>().0 {
        let (h, v) = ((c[1] >> 4) as usize, (c[1] & 15) as usize);
        if !(1..=4).contains(&h) || !(1..=4).contains(&v) || c[2] > 3 {
            return Err(JpegError("bad sampling"));
        }
        comps.push(Component {
            id: c[0],
            h,
            v,
            quant: c[2] as usize,
            bw: 0,
            bh: 0,
            coefs: Vec::new(),
            dc: 0,
            ac: 0,
            pred: 0,
            precision: [-1; 64],
        });
    }
    let hmax = comps.iter().map(|c| c.h).max().unwrap_or(1);
    let vmax = comps.iter().map(|c| c.v).max().unwrap_or(1);
    let (mcux, mcuy) = (width.div_ceil(8 * hmax), height.div_ceil(8 * vmax));
    let blocks: usize = comps.iter().map(|c| mcux * c.h * mcuy * c.v).sum();
    // Coefficients take 128 bytes a block, about twice the pixels' RGBA for 4:4:4 images.
    if blocks * 128 > 2 * max_bytes + (1 << 20) {
        return Err(JpegError("too large"));
    }
    for c in &mut comps {
        (c.bw, c.bh) = (mcux * c.h, mcuy * c.v);
        c.coefs = vec![[0; 64]; c.bw * c.bh];
    }
    Ok(Frame {
        visits_left: blocks.saturating_mul(32).min(64 << 20),
        width,
        height,
        progressive,
        comps,
        hmax,
        vmax,
        mcux,
        mcuy,
    })
}

fn huffman_tables(mut seg: &[u8], st: &mut State) -> Result<(), JpegError> {
    while seg.len() >= 17 {
        let (class, id) = (seg[0] >> 4, (seg[0] & 15) as usize);
        let counts: [u8; 16] = seg[1..17].try_into().expect("16 bytes");
        let total: usize = counts.iter().map(|&c| c as usize).sum();
        let symbols = seg.get(17..17 + total).ok_or(JpegError("truncated"))?;
        let table = Some(Huffman::new(&counts, symbols)?);
        match (class, id) {
            (0, 0..=3) => st.dc[id] = table,
            (1, 0..=3) => st.ac[id] = table,
            _ => return Err(JpegError("bad Huffman table")),
        }
        seg = &seg[17 + total..];
    }
    Ok(())
}

fn quant_tables(mut seg: &[u8], st: &mut State) -> Result<(), JpegError> {
    while !seg.is_empty() {
        let (wide, id) = (seg[0] >> 4 != 0, (seg[0] & 15) as usize);
        let n = if wide { 128 } else { 64 };
        let values = seg.get(1..1 + n).ok_or(JpegError("truncated"))?;
        if id > 3 {
            return Err(JpegError("bad quantization table"));
        }
        let mut table = [0u16; 64];
        for (k, &z) in ZIGZAG.iter().enumerate() {
            table[z] = if wide {
                u16::from_be_bytes([values[2 * k], values[2 * k + 1]])
            } else {
                values[k] as u16
            };
        }
        st.quant[id] = Some(table);
        seg = &seg[1 + n..];
    }
    Ok(())
}

/// Orientation (tag 0x0112) from an APP1 Exif segment.
fn exif_orientation(seg: &[u8]) -> Option<u16> {
    let tiff = seg.strip_prefix(b"Exif\0\0")?;
    let le = match tiff.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let u16_at = |i: usize| {
        let b = tiff.get(i..i + 2)?;
        Some(if le {
            u16::from_le_bytes([b[0], b[1]])
        } else {
            u16::from_be_bytes([b[0], b[1]])
        })
    };
    let u32_at = |i: usize| {
        let b: [u8; 4] = tiff.get(i..i + 4)?.try_into().ok()?;
        Some(if le {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        })
    };
    let ifd = u32_at(4)? as usize;
    let count = u16_at(ifd)? as usize;
    (0..count.min(256))
        .map(|i| ifd + 2 + 12 * i)
        .find(|&e| u16_at(e) == Some(0x0112))
        .and_then(|e| u16_at(e + 8))
}

/// One scan whose header is `seg`, its entropy-coded data starting at `start`; returns where
/// the data ends.
fn scan(data: &[u8], start: usize, seg: &[u8], st: &mut State) -> Result<usize, JpegError> {
    let mut frame = st.frame.take().ok_or(JpegError("scan before frame"))?;
    let result = scan_frame(data, start, seg, &mut frame, st);
    st.frame = Some(frame);
    result
}

fn scan_frame(
    data: &[u8],
    start: usize,
    seg: &[u8],
    frame: &mut Frame,
    st: &State,
) -> Result<usize, JpegError> {
    let n = *seg.first().ok_or(JpegError("truncated"))? as usize;
    if n == 0 || n > 4 || seg.len() < 1 + 2 * n + 3 {
        return Err(JpegError("bad scan"));
    }
    let mut members = Vec::new();
    for c in seg[1..1 + 2 * n].as_chunks::<2>().0 {
        let index = frame
            .comps
            .iter()
            .position(|comp| comp.id == c[0])
            .ok_or(JpegError("bad scan component"))?;
        let comp = &mut frame.comps[index];
        (comp.dc, comp.ac) = ((c[1] >> 4) as usize & 3, (c[1] & 15) as usize & 3);
        comp.pred = 0;
        members.push(index);
    }
    let p = &seg[1 + 2 * n..];
    let mut sc = Scan {
        start: p[0] as usize,
        end: p[1] as usize,
        high: (p[2] >> 4) as u32,
        low: (p[2] & 15) as u32,
        eob_run: 0,
    };
    if !frame.progressive {
        (sc.start, sc.end) = (0, 63);
    } else if sc.end > 63
        || sc.start > sc.end
        || (sc.start == 0) != (sc.end == 0)
        || sc.low > 13
        || (sc.start > 0 && n != 1)
    {
        return Err(JpegError("bad progressive scan"));
    }
    for &m in &members {
        let comp = &mut frame.comps[m];
        let precision = &mut comp.precision[sc.start..=sc.end];
        let expected = if sc.high == 0 { -1 } else { sc.high as i8 };
        if precision.iter().any(|&v| v != expected) || (sc.high != 0 && sc.high != sc.low + 1) {
            return Err(JpegError("invalid scan progression"));
        }
        precision.fill(sc.low as i8);
        frame.visits_left = frame
            .visits_left
            .checked_sub(comp.coefs.len())
            .ok_or(JpegError("too many scan blocks"))?;
    }
    let mut bits = Bits::new(data, start);
    let single = members.len() == 1;
    let units = if single {
        let c = &frame.comps[members[0]];
        let w = (frame.width * c.h).div_ceil(frame.hmax).div_ceil(8);
        let h = (frame.height * c.v).div_ceil(frame.vmax).div_ceil(8);
        (w, h)
    } else {
        (frame.mcux, frame.mcuy)
    };
    let mut todo = st.restart;
    let progressive = frame.progressive;
    'mcus: for my in 0..units.1 {
        for mx in 0..units.0 {
            if st.restart != 0 {
                if todo == 0 {
                    bits.restart();
                    for &m in &members {
                        frame.comps[m].pred = 0;
                    }
                    sc.eob_run = 0;
                    todo = st.restart;
                }
                todo -= 1;
            }
            for &m in &members {
                let comp = &mut frame.comps[m];
                let (bh, bv) = if single { (1, 1) } else { (comp.h, comp.v) };
                for by in 0..bv {
                    for bx in 0..bh {
                        let (x, y) = (mx * bh + bx, my * bv + by);
                        let block = &mut comp.coefs[y * comp.bw + x];
                        let tables = (st.dc[comp.dc].as_ref(), st.ac[comp.ac].as_ref());
                        let decoded = decode_block(
                            &mut bits,
                            block,
                            tables,
                            &mut comp.pred,
                            &mut sc,
                            progressive,
                        );
                        // Corrupt data ends the scan; what decoded stays.
                        if decoded.is_err() || bits.exhausted {
                            break 'mcus;
                        }
                    }
                }
            }
        }
    }
    let mut end = bits.at;
    while end + 1 < data.len()
        && !(data[end] == 0xff && data[end + 1] != 0 && !(0xd0..=0xd7).contains(&data[end + 1]))
    {
        end += 1;
    }
    Ok(end)
}

fn decode_block(
    bits: &mut Bits,
    block: &mut [i16; 64],
    (dc, ac): (Option<&Huffman>, Option<&Huffman>),
    pred: &mut i32,
    sc: &mut Scan,
    progressive: bool,
) -> Result<(), JpegError> {
    let missing = JpegError("missing Huffman table");
    if !progressive {
        return entropy::sequential(
            bits,
            block,
            dc.ok_or(missing)?,
            ac.ok_or(JpegError("missing Huffman table"))?,
            pred,
        );
    }
    if sc.start == 0 {
        return entropy::dc_progressive(bits, block, dc, pred, sc);
    }
    let ac = ac.ok_or(missing)?;
    if sc.high == 0 {
        entropy::ac_first(bits, block, ac, sc)
    } else {
        entropy::ac_refine(bits, block, ac, sc)
    }
}

fn finish(frame: &Frame, st: &State) -> Result<Jpeg, JpegError> {
    let (width, height) = (frame.width, frame.height);
    let mut planes = Vec::new();
    for c in &frame.comps {
        let quant = st.quant[c.quant]
            .as_ref()
            .ok_or(JpegError("missing quantization table"))?;
        let stride = c.bw * 8;
        let mut plane = vec![0u8; stride * c.bh * 8];
        for (i, block) in c.coefs.iter().enumerate() {
            let (bx, by) = (i % c.bw, i / c.bw);
            pixels::idct_block(block, quant, &mut plane[by * 8 * stride + bx * 8..], stride);
        }
        let cw = (width * c.h).div_ceil(frame.hmax);
        let ch = (height * c.v).div_ceil(frame.vmax);
        let factor = (frame.hmax / c.h, frame.vmax / c.v);
        planes.push(pixels::upsample(
            &plane,
            (cw, ch, stride),
            factor,
            (width, height),
        ));
    }
    let ids: Vec<u8> = frame.comps.iter().map(|c| c.id).collect();
    let color = match (planes.len(), st.adobe) {
        (1, _) => Color::Gray,
        (3, Some(0)) => Color::Rgb,
        (3, None) if !st.jfif && ids == b"RGB" => Color::Rgb,
        (3, _) => Color::YCbCr,
        (_, Some(2)) => Color::Ycck,
        _ => Color::Cmyk,
    };
    let rgba = pixels::to_rgba(&planes, color, width * height);
    let (rgba, w, h) = pixels::orient(rgba, width, height, st.orientation);
    Ok(Jpeg {
        width: w as u32,
        height: h as u32,
        rgba,
    })
}
