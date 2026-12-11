//! Scan for runs of printable ASCII: 16 bytes at a time with SSE2 on x86_64,
//! 8 at a time (SWAR) elsewhere.

/// Length of the run of printable ASCII (`0x20..=0x7e`) at the start of `bytes`.
#[inline]
pub(super) fn printable_run(bytes: &[u8]) -> usize {
    // SAFETY: SSE2 is part of the x86_64 baseline.
    #[cfg(target_arch = "x86_64")]
    let n = unsafe { sse2::run(bytes) };
    #[cfg(not(target_arch = "x86_64"))]
    let n = swar::run(bytes);
    n + bytes[n..]
        .iter()
        .take_while(|&&b| matches!(b, 0x20..=0x7e))
        .count()
}

/// Whole 16-byte blocks of the run; the caller finishes the tail bytewise.
#[cfg(target_arch = "x86_64")]
mod sse2 {
    use std::arch::x86_64::*;

    #[target_feature(enable = "sse2")]
    pub(super) fn run(bytes: &[u8]) -> usize {
        let (blocks, _) = bytes.as_chunks::<16>();
        for (i, block) in blocks.iter().enumerate() {
            let (lo, hi) = block.split_at(8);
            let v = _mm_set_epi64x(
                i64::from_le_bytes(hi.try_into().unwrap()),
                i64::from_le_bytes(lo.try_into().unwrap()),
            );
            // Signed compare: bytes >= 0x80 are negative, so they count as below 0x20.
            let control = _mm_cmplt_epi8(v, _mm_set1_epi8(0x20));
            let stop = _mm_or_si128(control, _mm_cmpeq_epi8(v, _mm_set1_epi8(0x7f)));
            let mask = _mm_movemask_epi8(stop);
            if mask != 0 {
                return i * 16 + mask.trailing_zeros() as usize;
            }
        }
        blocks.len() * 16
    }
}

/// Whole 8-byte words of the run; the caller finishes the tail bytewise.
#[cfg(not(target_arch = "x86_64"))]
mod swar {
    const ONES: u64 = 0x0101_0101_0101_0101;
    const HIGH: u64 = 0x8080_8080_8080_8080;

    pub(super) fn run(bytes: &[u8]) -> usize {
        let (words, _) = bytes.as_chunks::<8>();
        for (i, word) in words.iter().enumerate() {
            let w = u64::from_le_bytes(*word);
            // High bit of each byte set for bytes < 0x20, 0x7f and >= 0x80.
            // Borrows only spill into bytes above the first hit.
            let del = w ^ (ONES * 0x7f);
            let stop =
                ((w.wrapping_sub(ONES * 0x20) & !w) | (del.wrapping_sub(ONES) & !del) | w) & HIGH;
            if stop != 0 {
                return i * 8 + (stop.trailing_zeros() / 8) as usize;
            }
        }
        words.len() * 8
    }
}

#[cfg(test)]
mod tests {
    use super::printable_run;

    #[test]
    fn matches_bytewise_scan_for_every_byte_and_position() {
        for bad in (0u8..0x20).chain(0x7f..=0xff) {
            for pos in 0..40 {
                let mut buf = [b'a'; 40];
                buf[pos] = bad;
                assert_eq!(printable_run(&buf), pos, "byte {bad:#x} at {pos}");
                // Bytes after the first stop must not change the result.
                for after in [0x00u8, 0x1f, 0x20, 0x7f, 0x80, 0xff] {
                    let mut b2 = buf;
                    b2[pos + 1..].fill(after);
                    assert_eq!(printable_run(&b2), pos);
                }
            }
        }
        for good in 0x20u8..=0x7e {
            assert_eq!(printable_run(&[good; 37]), 37);
        }
        assert_eq!(printable_run(&[]), 0);
    }
}
