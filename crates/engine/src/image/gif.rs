//! GIF decoding (87a and 89a): LZW, global and local color tables, interlacing, transparency
//! and every disposal method, composed into full RGBA frames with their delays. Bounded by a
//! side limit and a byte budget across all frames; frames past the budget are dropped.

/// A decoded GIF: composed frames of `width` x `height` RGBA, each with its delay in ms.
#[derive(Debug)]
pub struct Gif {
    pub width: u32,
    pub height: u32,
    pub frames: Vec<(Vec<u8>, u32)>,
    /// Times to play (0: forever): once without a NETSCAPE2.0 extension, else its repeat
    /// count plus the first play, as browsers do.
    pub loops: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub struct GifError(pub &'static str);

/// Browsers show frames that ask for 0-10 ms for 100 ms; so does this.
const MIN_DELAY_MS: u32 = 20;
const DEFAULT_DELAY_MS: u32 = 100;

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn bytes(&mut self, n: usize) -> Result<&'a [u8], GifError> {
        let out = self
            .data
            .get(self.at..self.at + n)
            .ok_or(GifError("truncated"))?;
        self.at += n;
        Ok(out)
    }

    fn u8(&mut self) -> Result<u8, GifError> {
        Ok(self.bytes(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, GifError> {
        let b = self.bytes(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    /// The data sub-blocks that follow, concatenated.
    fn sub_blocks(&mut self, out: &mut Vec<u8>, limit: usize) -> Result<(), GifError> {
        loop {
            let n = self.u8()? as usize;
            if n == 0 {
                return Ok(());
            }
            let block = self.bytes(n)?;
            let take = n.min(limit.saturating_sub(out.len()));
            if take > 0 {
                if out.len() + take > out.capacity() {
                    let capacity = (out.capacity() * 2).max(out.len() + take).min(limit);
                    out.reserve_exact(capacity - out.len());
                }
                out.extend_from_slice(&block[..take]);
            }
        }
    }
}

fn color_table(r: &mut Reader, flags: u8) -> Result<Vec<[u8; 3]>, GifError> {
    if flags & 0x80 == 0 {
        return Ok(Vec::new());
    }
    let n = 2usize << (flags & 7);
    Ok(r.bytes(n * 3)?.as_chunks::<3>().0.to_vec())
}

/// LZW-decodes `data` into at most `out.len()` color indices; returns how many were written.
fn lzw(data: &[u8], min_size: u8, out: &mut [u8]) -> Result<usize, GifError> {
    if !(1..=11).contains(&min_size) {
        return Err(GifError("bad LZW code size"));
    }
    let clear = 1u16 << min_size;
    let end = clear + 1;
    let mut prefix = [0u16; 4096];
    let mut suffix = [0u8; 4096];
    let mut first = [0u8; 4096];
    for i in 0..clear {
        suffix[i as usize] = i as u8;
        first[i as usize] = i as u8;
    }
    let mut stack = Vec::with_capacity(4096);
    let (mut size, mut next) = (min_size as u32 + 1, end + 1);
    let mut prev: Option<u16> = None;
    let (mut acc, mut bits, mut at, mut written) = (0u32, 0u32, 0usize, 0usize);
    while written < out.len() {
        while bits < size {
            let Some(&b) = data.get(at) else {
                return Ok(written);
            };
            acc |= (b as u32) << bits;
            bits += 8;
            at += 1;
        }
        let code = (acc & ((1 << size) - 1)) as u16;
        acc >>= size;
        bits -= size;
        if code == clear {
            size = min_size as u32 + 1;
            next = end + 1;
            prev = None;
            continue;
        }
        if code == end {
            break;
        }
        let Some(p) = prev else {
            if code >= clear {
                return Err(GifError("bad first LZW code"));
            }
            out[written] = code as u8;
            written += 1;
            prev = Some(code);
            continue;
        };
        let known = code < next;
        if !known && code != next {
            return Err(GifError("bad LZW code"));
        }
        let head = if known { code } else { p };
        stack.clear();
        if !known {
            stack.push(first[p as usize]);
        }
        let mut c = head;
        while c >= clear {
            stack.push(suffix[c as usize]);
            c = prefix[c as usize];
        }
        stack.push(c as u8);
        if next < 4096 {
            prefix[next as usize] = p;
            suffix[next as usize] = first[head as usize];
            first[next as usize] = first[p as usize];
            next += 1;
            if next == 1 << size && size < 12 {
                size += 1;
            }
        }
        for &v in stack.iter().rev() {
            if written == out.len() {
                break;
            }
            out[written] = v;
            written += 1;
        }
        prev = Some(code);
    }
    Ok(written)
}

/// Graphic control extension state for the next image.
#[derive(Clone, Copy, Default)]
struct Control {
    disposal: u8,
    transparent: Option<u8>,
    delay_ms: u32,
}

pub fn decode(data: &[u8], max_side: u32, max_bytes: usize) -> Result<Gif, GifError> {
    let mut r = Reader { data, at: 0 };
    let magic = r.bytes(6)?;
    if magic != b"GIF87a" && magic != b"GIF89a" {
        return Err(GifError("not a GIF"));
    }
    let (width, height) = (r.u16()? as u32, r.u16()? as u32);
    if width == 0 || height == 0 || width > max_side || height > max_side {
        return Err(GifError("bad size"));
    }
    let size = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or(GifError("too large"))?;
    if size > max_bytes {
        return Err(GifError("too large"));
    }
    let flags = r.u8()?;
    r.bytes(2)?;
    let global = color_table(&mut r, flags)?;
    let mut canvas = vec![0u8; size];
    let mut frames: Vec<(Vec<u8>, u32)> = Vec::new();
    let mut loops = 1;
    let mut control = Control::default();
    let mut indices = Vec::new();
    let mut lzw_data = Vec::new();
    loop {
        match r.u8() {
            Ok(0x21) => {
                let label = r.u8()?;
                let mut block = Vec::new();
                r.sub_blocks(&mut block, 64)?;
                match label {
                    0xf9 if block.len() >= 4 => {
                        let delay = u16::from_le_bytes([block[1], block[2]]) as u32 * 10;
                        control = Control {
                            disposal: (block[0] >> 2) & 7,
                            transparent: (block[0] & 1 != 0).then_some(block[3]),
                            delay_ms: if delay < MIN_DELAY_MS {
                                DEFAULT_DELAY_MS
                            } else {
                                delay
                            },
                        };
                    }
                    0xff if block.starts_with(b"NETSCAPE2.0") && block.len() >= 14 => {
                        let repeats = u16::from_le_bytes([block[12], block[13]]) as u32;
                        loops = if repeats == 0 { 0 } else { repeats + 1 };
                    }
                    _ => {}
                }
            }
            Ok(0x2c) => {
                let (left, top) = (r.u16()? as u32, r.u16()? as u32);
                let (w, h) = (r.u16()? as u32, r.u16()? as u32);
                if w == 0 || h == 0 || left + w > width || top + h > height {
                    return Err(GifError("bad frame rectangle"));
                }
                let pixels = w as usize * h as usize;
                let frame_cost = size.saturating_add(size_of::<super::store::Frame>());
                // Include the working canvas, disposal backup and index buffer.
                let scratch = size
                    .saturating_mul(1 + usize::from(control.disposal == 3))
                    .saturating_add(pixels.max(indices.capacity()));
                if frames.len() >= super::store::MAX_FRAMES
                    || frames.len() + 1 > max_bytes.saturating_sub(scratch) / frame_cost
                {
                    break;
                }
                let flags = r.u8()?;
                let local = color_table(&mut r, flags)?;
                let table = if local.is_empty() { &global } else { &local };
                let min_size = r.u8()?;
                lzw_data.clear();
                let available = max_bytes - scratch - (frames.len() + 1) * frame_cost;
                if lzw_data.capacity() > available {
                    lzw_data = Vec::new();
                }
                r.sub_blocks(&mut lzw_data, available.saturating_add(1))?;
                if lzw_data.len() > available {
                    break;
                }
                indices.clear();
                indices.reserve_exact(pixels);
                indices.resize(pixels, 0);
                let n = lzw(&lzw_data, min_size, &mut indices)?;
                indices[n..].fill(control.transparent.unwrap_or(0));
                let saved = (control.disposal == 3).then(|| canvas.clone());
                let rows = row_order(h, flags & 0x40 != 0);
                for (src_row, y) in rows.enumerate() {
                    let cy = top + y;
                    if cy >= height {
                        continue;
                    }
                    for x in 0..w {
                        let cx = left + x;
                        if cx >= width {
                            break;
                        }
                        let index = indices[src_row * w as usize + x as usize];
                        if Some(index) == control.transparent {
                            continue;
                        }
                        let [red, green, blue] =
                            table.get(index as usize).copied().unwrap_or([0; 3]);
                        let at = ((cy * width + cx) * 4) as usize;
                        canvas[at..at + 4].copy_from_slice(&[red, green, blue, 255]);
                    }
                }
                frames.reserve_exact(1);
                frames.push((canvas.clone(), control.delay_ms));
                match (control.disposal, saved) {
                    (2, _) => {
                        for y in top..(top + h).min(height) {
                            let row = (y * width) as usize;
                            let (x0, x1) =
                                (left.min(width) as usize, (left + w).min(width) as usize);
                            canvas[(row + x0) * 4..(row + x1) * 4].fill(0);
                        }
                    }
                    (3, Some(saved)) => canvas = saved,
                    _ => {}
                }
                control = Control::default();
            }
            Ok(0x3b) | Err(_) if !frames.is_empty() => break,
            Ok(0x3b) | Err(_) => return Err(GifError("no image")),
            Ok(_) => break,
        }
    }
    if frames.is_empty() {
        return Err(GifError("no image"));
    }
    Ok(Gif {
        width,
        height,
        frames,
        loops,
    })
}

/// Source rows in the order an image of `h` rows stores them.
fn row_order(h: u32, interlaced: bool) -> Box<dyn Iterator<Item = u32>> {
    if !interlaced {
        return Box::new(0..h);
    }
    Box::new(
        (0..h)
            .step_by(8)
            .chain((4..h).step_by(8))
            .chain((2..h).step_by(4))
            .chain((1..h).step_by(2)),
    )
}
