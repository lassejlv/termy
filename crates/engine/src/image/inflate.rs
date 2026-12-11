//! DEFLATE (RFC 1951) inside a zlib wrapper (RFC 1950), decoded with a hard output limit so a small
//! hostile stream can't expand without bound. Huffman codes decode through a 10-bit lookup table
//! with a canonical slow path for longer codes.

/// Why a zlib stream didn't decode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InflateError {
    /// The input ended inside the stream.
    Truncated,
    /// A malformed header, block or code.
    Invalid,
    /// The output would pass the limit.
    TooLarge,
    /// The Adler-32 checksum doesn't match.
    Checksum,
}

/// Decompresses a zlib stream into at most `limit` bytes.
pub fn zlib(data: &[u8], limit: usize) -> Result<Vec<u8>, InflateError> {
    let [cmf, flg, ..] = *data else {
        return Err(InflateError::Truncated);
    };
    let header = u16::from(cmf) << 8 | u16::from(flg);
    if cmf & 0x0f != 8 || cmf >> 4 > 7 || header % 31 != 0 || flg & 0x20 != 0 {
        return Err(InflateError::Invalid);
    }
    let mut inflater = Inflater {
        bits: BitReader::new(&data[2..]),
        out: Vec::with_capacity(limit.min(data.len().saturating_mul(4)).min(1 << 24)),
        limit,
    };
    inflater.run()?;
    let end = 2 + inflater.bits.byte_pos();
    let check = data.get(end..end + 4).ok_or(InflateError::Truncated)?;
    if adler32(&inflater.out) != u32::from_be_bytes(check.try_into().expect("4 bytes")) {
        return Err(InflateError::Checksum);
    }
    Ok(inflater.out)
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in data.chunks(5552) {
        for &byte in chunk {
            a += u32::from(byte);
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    b << 16 | a
}

/// Least-significant-bit-first reader; past the end it reads zeros and remembers the overrun.
struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    buf: u64,
    count: u32,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        BitReader {
            data,
            pos: 0,
            buf: 0,
            count: 0,
        }
    }

    #[inline]
    fn refill(&mut self) {
        while self.count <= 56 {
            let byte = self.data.get(self.pos).copied().unwrap_or(0);
            self.buf |= u64::from(byte) << self.count;
            self.pos += 1;
            self.count += 8;
        }
    }

    #[inline]
    fn peek(&mut self, n: u32) -> u32 {
        if self.count < n {
            self.refill();
        }
        (self.buf & ((1u64 << n) - 1)) as u32
    }

    #[inline]
    fn consume(&mut self, n: u32) {
        self.buf >>= n;
        self.count -= n;
    }

    #[inline]
    fn bits(&mut self, n: u32) -> u32 {
        let v = self.peek(n);
        self.consume(n);
        v
    }

    /// Bytes of input consumed, counting a partly used byte as consumed.
    fn byte_pos(&self) -> usize {
        self.pos - (self.count / 8) as usize
    }

    fn overran(&self) -> bool {
        self.byte_pos() > self.data.len()
    }

    /// Drops the bits up to the next byte boundary and empties the buffer.
    fn align(&mut self) {
        self.consume(self.count % 8);
        self.pos -= (self.count / 8) as usize;
        self.buf = 0;
        self.count = 0;
    }
}

const FAST_BITS: u32 = 10;
const MAX_SYMBOLS: usize = 288;

/// A canonical Huffman code (stb_image's layout): a direct table for codes up to `FAST_BITS`
/// long, and first-code/max-code tables for the rest.
struct Huffman {
    /// `length << 9 | symbol` for every bit-reversed prefix of a short code; 0 for none.
    fast: [u16; 1 << FAST_BITS],
    first_code: [u16; 16],
    /// One past the last code of each length, shifted to 16 bits; 0x10000 sentinel at 16.
    max_code: [u32; 17],
    first_symbol: [u16; 16],
    size: [u8; MAX_SYMBOLS],
    value: [u16; MAX_SYMBOLS],
}

impl Huffman {
    fn new(lengths: &[u8]) -> Result<Box<Huffman>, InflateError> {
        let mut h = Box::new(Huffman {
            fast: [0; 1 << FAST_BITS],
            first_code: [0; 16],
            max_code: [0; 17],
            first_symbol: [0; 16],
            size: [0; MAX_SYMBOLS],
            value: [0; MAX_SYMBOLS],
        });
        let mut counts = [0u32; 17];
        for &len in lengths {
            counts[len as usize] += 1;
        }
        counts[0] = 0;
        let mut next_code = [0u32; 16];
        let (mut code, mut k) = (0u32, 0u32);
        for len in 1..16 {
            if counts[len] > 1 << len {
                return Err(InflateError::Invalid);
            }
            next_code[len] = code;
            h.first_code[len] = code as u16;
            h.first_symbol[len] = k as u16;
            code += counts[len];
            if counts[len] != 0 && code > 1 << len {
                return Err(InflateError::Invalid);
            }
            h.max_code[len] = code << (16 - len);
            code <<= 1;
            k += counts[len];
        }
        h.max_code[16] = 0x10000;
        for (symbol, &len) in lengths.iter().enumerate() {
            if len == 0 {
                continue;
            }
            let len = len as usize;
            let c = (next_code[len] - u32::from(h.first_code[len]) + u32::from(h.first_symbol[len]))
                as usize;
            h.size[c] = len as u8;
            h.value[c] = symbol as u16;
            if len as u32 <= FAST_BITS {
                let mut j = reverse(next_code[len], len as u32) as usize;
                while j < 1 << FAST_BITS {
                    h.fast[j] = (len << 9 | symbol) as u16;
                    j += 1 << len;
                }
            }
            next_code[len] += 1;
        }
        Ok(h)
    }

    #[inline]
    fn decode(&self, bits: &mut BitReader<'_>) -> Result<u16, InflateError> {
        let peek = bits.peek(16);
        let fast = self.fast[(peek & ((1 << FAST_BITS) - 1)) as usize];
        if fast != 0 {
            bits.consume(u32::from(fast >> 9));
            return Ok(fast & 511);
        }
        let k = reverse(peek, 16);
        let mut len = FAST_BITS as usize + 1;
        while k >= self.max_code[len] {
            len += 1;
        }
        if len >= 16 {
            return Err(InflateError::Invalid);
        }
        let index = ((k >> (16 - len)) as usize + self.first_symbol[len] as usize)
            .wrapping_sub(self.first_code[len] as usize);
        if index >= MAX_SYMBOLS || self.size[index] as usize != len {
            return Err(InflateError::Invalid);
        }
        bits.consume(len as u32);
        Ok(self.value[index])
    }
}

fn reverse(v: u32, n: u32) -> u32 {
    v.reverse_bits() >> (32 - n)
}

const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LENGTH_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
const CODE_LENGTH_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

struct Inflater<'a> {
    bits: BitReader<'a>,
    out: Vec<u8>,
    limit: usize,
}

impl Inflater<'_> {
    fn run(&mut self) -> Result<(), InflateError> {
        loop {
            let last = self.bits.bits(1) == 1;
            match self.bits.bits(2) {
                0 => self.stored()?,
                1 => {
                    let mut lengths = [0u8; 288 + 32];
                    lengths[..144].fill(8);
                    lengths[144..256].fill(9);
                    lengths[256..280].fill(7);
                    lengths[280..288].fill(8);
                    lengths[288..].fill(5);
                    let (lit, dist) = (
                        Huffman::new(&lengths[..288])?,
                        Huffman::new(&lengths[288..])?,
                    );
                    self.block(&lit, &dist)?;
                }
                2 => {
                    let (lit, dist) = self.dynamic_codes()?;
                    self.block(&lit, &dist)?;
                }
                _ => return Err(InflateError::Invalid),
            }
            if self.bits.overran() {
                return Err(InflateError::Truncated);
            }
            if last {
                return Ok(());
            }
        }
    }

    fn stored(&mut self) -> Result<(), InflateError> {
        self.bits.align();
        let data = self.bits.data;
        let pos = self.bits.pos;
        let header = data.get(pos..pos + 4).ok_or(InflateError::Truncated)?;
        let len = u16::from_le_bytes([header[0], header[1]]);
        if len != !u16::from_le_bytes([header[2], header[3]]) {
            return Err(InflateError::Invalid);
        }
        let body = data
            .get(pos + 4..pos + 4 + len as usize)
            .ok_or(InflateError::Truncated)?;
        self.reserve(body.len())?;
        self.out.extend_from_slice(body);
        self.bits.pos = pos + 4 + len as usize;
        Ok(())
    }

    fn dynamic_codes(&mut self) -> Result<(Box<Huffman>, Box<Huffman>), InflateError> {
        let hlit = self.bits.bits(5) as usize + 257;
        let hdist = self.bits.bits(5) as usize + 1;
        let hclen = self.bits.bits(4) as usize + 4;
        if hlit > 286 || hdist > 30 {
            return Err(InflateError::Invalid);
        }
        let mut code_lengths = [0u8; 19];
        for &i in &CODE_LENGTH_ORDER[..hclen] {
            code_lengths[i] = self.bits.bits(3) as u8;
        }
        let code = Huffman::new(&code_lengths)?;
        let mut lengths = [0u8; 286 + 30];
        let total = hlit + hdist;
        let mut n = 0;
        while n < total {
            let symbol = code.decode(&mut self.bits)?;
            let (value, repeat) = match symbol {
                0..=15 => (symbol as u8, 1),
                16 => {
                    let previous = *lengths[..n].last().ok_or(InflateError::Invalid)?;
                    (previous, 3 + self.bits.bits(2) as usize)
                }
                17 => (0, 3 + self.bits.bits(3) as usize),
                18 => (0, 11 + self.bits.bits(7) as usize),
                _ => return Err(InflateError::Invalid),
            };
            if n + repeat > total {
                return Err(InflateError::Invalid);
            }
            lengths[n..n + repeat].fill(value);
            n += repeat;
            if self.bits.overran() {
                return Err(InflateError::Truncated);
            }
        }
        if lengths[256] == 0 {
            return Err(InflateError::Invalid);
        }
        Ok((
            Huffman::new(&lengths[..hlit])?,
            Huffman::new(&lengths[hlit..total])?,
        ))
    }

    fn block(&mut self, lit: &Huffman, dist: &Huffman) -> Result<(), InflateError> {
        loop {
            if self.bits.overran() {
                return Err(InflateError::Truncated);
            }
            let symbol = lit.decode(&mut self.bits)? as usize;
            if symbol < 256 {
                if self.out.len() >= self.limit {
                    return Err(InflateError::TooLarge);
                }
                self.out.push(symbol as u8);
                continue;
            }
            if symbol == 256 {
                return Ok(());
            }
            let i = symbol - 257;
            if i >= LENGTH_BASE.len() {
                return Err(InflateError::Invalid);
            }
            let len = LENGTH_BASE[i] as usize + self.bits.bits(u32::from(LENGTH_EXTRA[i])) as usize;
            let d = dist.decode(&mut self.bits)? as usize;
            if d >= DIST_BASE.len() {
                return Err(InflateError::Invalid);
            }
            let distance =
                DIST_BASE[d] as usize + self.bits.bits(u32::from(DIST_EXTRA[d])) as usize;
            if distance > self.out.len() {
                return Err(InflateError::Invalid);
            }
            self.reserve(len)?;
            let start = self.out.len() - distance;
            if distance >= len {
                self.out.extend_from_within(start..start + len);
            } else {
                for k in 0..len {
                    let byte = self.out[start + k];
                    self.out.push(byte);
                }
            }
        }
    }

    fn reserve(&mut self, n: usize) -> Result<(), InflateError> {
        if self.out.len() + n > self.limit {
            return Err(InflateError::TooLarge);
        }
        Ok(())
    }
}
