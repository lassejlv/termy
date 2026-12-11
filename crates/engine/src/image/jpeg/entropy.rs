//! Huffman-coded JPEG data: the bit reader (byte stuffing, markers, restarts), canonical
//! Huffman tables with a 9-bit fast path, and block decoding for sequential and progressive
//! scans (spectral selection and successive approximation, EOB runs).

use super::JpegError;

/// Zigzag position to natural (row-major) position.
pub const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

const FAST_BITS: u32 = 9;

#[derive(Clone)]
pub struct Huffman {
    /// For each 9-bit prefix: symbol | length << 8, or 0 when the code is longer.
    fast: Box<[u16; 1 << FAST_BITS]>,
    /// Per code length: the largest code (-1: none), and where its symbols start.
    max_code: [i32; 17],
    offset: [i32; 17],
    symbols: Vec<u8>,
}

impl Huffman {
    /// A table from DHT counts per length (1-16) and symbols in code order.
    pub fn new(counts: &[u8; 16], symbols: &[u8]) -> Result<Huffman, JpegError> {
        let total: usize = counts.iter().map(|&c| c as usize).sum();
        if total > 256 || symbols.len() < total {
            return Err(JpegError("bad Huffman table"));
        }
        let mut table = Huffman {
            fast: Box::new([0; 1 << FAST_BITS]),
            max_code: [-1; 17],
            offset: [0; 17],
            symbols: symbols[..total].to_vec(),
        };
        let (mut code, mut index) = (0i32, 0usize);
        for len in 1..=16u32 {
            let n = counts[len as usize - 1] as i32;
            table.offset[len as usize] = index as i32 - code;
            if n > 0 {
                for _ in 0..n {
                    if len <= FAST_BITS {
                        let shift = FAST_BITS - len;
                        let first = (code << shift) as usize;
                        let entry = table.symbols[index] as u16 | (len as u16) << 8;
                        for slot in table
                            .fast
                            .get_mut(first..first + (1 << shift))
                            .into_iter()
                            .flatten()
                        {
                            *slot = entry;
                        }
                    }
                    code += 1;
                    index += 1;
                }
                table.max_code[len as usize] = code - 1;
            }
            if code > 1 << len {
                return Err(JpegError("bad Huffman table"));
            }
            code <<= 1;
        }
        Ok(table)
    }
}

/// Entropy-coded bits, most significant first; a marker or the end yields zero bits.
pub struct Bits<'a> {
    data: &'a [u8],
    pub at: usize,
    acc: u64,
    count: u32,
    pub exhausted: bool,
}

impl<'a> Bits<'a> {
    pub fn new(data: &'a [u8], at: usize) -> Self {
        Bits {
            data,
            at,
            acc: 0,
            count: 0,
            exhausted: false,
        }
    }

    fn fill(&mut self) {
        while self.count <= 56 {
            let Some(&byte) = self.data.get(self.at) else {
                break;
            };
            if byte == 0xff {
                if self.data.get(self.at + 1) != Some(&0) {
                    break;
                }
                self.at += 1;
            }
            self.at += 1;
            self.acc |= (byte as u64) << (56 - self.count);
            self.count += 8;
        }
    }

    fn peek(&mut self, n: u32) -> u32 {
        if self.count < n {
            self.fill();
        }
        (self.acc >> (64 - n)) as u32
    }

    fn skip(&mut self, n: u32) {
        self.acc <<= n;
        // Huffman lookahead may peek through padding, but consuming it ends the scan.
        self.exhausted |= self.count < n;
        self.count = self.count.saturating_sub(n);
    }

    pub fn bits(&mut self, n: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        let v = self.peek(n);
        self.skip(n);
        v
    }

    pub fn bit(&mut self) -> bool {
        self.bits(1) != 0
    }

    pub fn decode(&mut self, h: &Huffman) -> Result<u8, JpegError> {
        let entry = h.fast[self.peek(FAST_BITS) as usize];
        if entry != 0 {
            self.skip((entry >> 8) as u32);
            return Ok(entry as u8);
        }
        for len in FAST_BITS + 1..=16 {
            let code = self.peek(len) as i32;
            if code <= h.max_code[len as usize] {
                self.skip(len);
                let index = (h.offset[len as usize] + code) as usize;
                return h.symbols.get(index).copied().ok_or(JpegError("bad code"));
            }
        }
        Err(JpegError("bad Huffman code"))
    }

    /// `n` bits as a signed value (JPEG's EXTEND).
    pub fn signed(&mut self, n: u32) -> i32 {
        if n == 0 || n > 16 {
            return 0;
        }
        let v = self.bits(n) as i32;
        if v < 1 << (n - 1) {
            v - (1 << n) + 1
        } else {
            v
        }
    }

    /// Drops buffered bits and steps over the restart marker the data is at, if any.
    pub fn restart(&mut self) {
        self.acc = 0;
        self.count = 0;
        while self.at + 1 < self.data.len() {
            if self.data[self.at] == 0xff && (0xd0..=0xd7).contains(&self.data[self.at + 1]) {
                self.at += 2;
                return;
            }
            if self.data[self.at] == 0xff
                && self.data[self.at + 1] != 0
                && self.data[self.at + 1] != 0xff
            {
                return;
            }
            self.at += 1;
        }
    }
}

/// What one scan decodes, with its state across blocks.
pub struct Scan {
    pub start: usize,
    pub end: usize,
    pub high: u32,
    pub low: u32,
    pub eob_run: u32,
}

fn put(block: &mut [i16; 64], k: usize, v: i32) {
    block[ZIGZAG[k]] = v.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
}

/// A whole block of a sequential scan; `pred` is the component's DC predictor.
pub fn sequential(
    bits: &mut Bits,
    block: &mut [i16; 64],
    dc: &Huffman,
    ac: &Huffman,
    pred: &mut i32,
) -> Result<(), JpegError> {
    let t = bits.decode(dc)? as u32;
    *pred = pred.wrapping_add(bits.signed(t));
    put(block, 0, *pred);
    let mut k = 1;
    while k < 64 {
        let rs = bits.decode(ac)?;
        let (r, s) = ((rs >> 4) as usize, (rs & 15) as u32);
        if s == 0 {
            if r != 15 {
                break;
            }
            k += 16;
            continue;
        }
        k += r;
        if k > 63 {
            break;
        }
        let v = bits.signed(s);
        put(block, k, v);
        k += 1;
    }
    Ok(())
}

/// The DC coefficient of a progressive scan: first pass or refinement.
pub fn dc_progressive(
    bits: &mut Bits,
    block: &mut [i16; 64],
    dc: Option<&Huffman>,
    pred: &mut i32,
    scan: &Scan,
) -> Result<(), JpegError> {
    if scan.high == 0 {
        let dc = dc.ok_or(JpegError("missing Huffman table"))?;
        let t = bits.decode(dc)? as u32;
        *pred = pred.wrapping_add(bits.signed(t));
        put(block, 0, pred.wrapping_shl(scan.low));
    } else if bits.bit() {
        block[0] |= (1i32 << scan.low) as i16;
    }
    Ok(())
}

/// AC coefficients of a progressive scan's first pass.
pub fn ac_first(
    bits: &mut Bits,
    block: &mut [i16; 64],
    ac: &Huffman,
    scan: &mut Scan,
) -> Result<(), JpegError> {
    if scan.eob_run > 0 {
        scan.eob_run -= 1;
        return Ok(());
    }
    let mut k = scan.start;
    while k <= scan.end {
        let rs = bits.decode(ac)?;
        let (r, s) = ((rs >> 4) as u32, (rs & 15) as u32);
        if s == 0 {
            if r < 15 {
                scan.eob_run = (1 << r) - 1 + bits.bits(r);
                break;
            }
            k += 16;
            continue;
        }
        k += r as usize;
        if k > 63 {
            break;
        }
        put(block, k, bits.signed(s).wrapping_shl(scan.low));
        k += 1;
    }
    Ok(())
}

/// AC coefficients of a progressive refinement pass (libjpeg's decode_mcu_AC_refine).
pub fn ac_refine(
    bits: &mut Bits,
    block: &mut [i16; 64],
    ac: &Huffman,
    scan: &mut Scan,
) -> Result<(), JpegError> {
    let p1 = 1i32 << scan.low;
    let m1 = -p1;
    let mut k = scan.start;
    let refine = |bits: &mut Bits, coef: &mut i16| {
        if bits.bit() && (*coef as i32) & p1 == 0 {
            let v = *coef as i32 + if *coef >= 0 { p1 } else { m1 };
            *coef = v.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        }
    };
    if scan.eob_run == 0 {
        while k <= scan.end {
            let rs = bits.decode(ac)?;
            let mut r = (rs >> 4) as i32;
            let s = rs & 15;
            let mut value = 0;
            if s != 0 {
                value = if bits.bit() { p1 } else { m1 };
            } else if r != 15 {
                scan.eob_run = (1u32 << r) + bits.bits(r as u32);
                break;
            }
            while k <= scan.end {
                let coef = &mut block[ZIGZAG[k]];
                if *coef != 0 {
                    refine(bits, coef);
                } else {
                    r -= 1;
                    if r < 0 {
                        break;
                    }
                }
                k += 1;
            }
            if value != 0 && k <= scan.end {
                block[ZIGZAG[k]] = value as i16;
            }
            k += 1;
        }
    }
    if scan.eob_run > 0 {
        while k <= scan.end {
            let coef = &mut block[ZIGZAG[k]];
            if *coef != 0 {
                refine(bits, coef);
            }
            k += 1;
        }
        scan.eob_run -= 1;
    }
    Ok(())
}
