//! Word-at-a-time scan for runs of printable ASCII.

const ONES: u64 = 0x0101_0101_0101_0101;
const HIGH: u64 = 0x8080_8080_8080_8080;

/// Length of the run of bytes in `0x20..=0x7e` at the start of `bytes`.
#[inline]
pub(super) fn printable_run(bytes: &[u8]) -> usize {
    let (chunks, rest) = bytes.as_chunks::<8>();
    let mut n = 0;
    for chunk in chunks {
        let w = u64::from_le_bytes(*chunk);
        // High bit of each byte set when the byte is < 0x20, == 0x7f or >= 0x80.
        // Borrows and carries only spill into bytes above the first flagged one.
        let bad = ((w.wrapping_sub(ONES * 0x20) & !w) | w.wrapping_add(ONES) | w) & HIGH;
        if bad != 0 {
            return n + (bad.trailing_zeros() / 8) as usize;
        }
        n += 8;
    }
    n + rest
        .iter()
        .take_while(|&&b| matches!(b, 0x20..=0x7e))
        .count()
}

#[cfg(test)]
mod tests {
    use super::printable_run;

    #[test]
    fn matches_bytewise_scan_for_every_byte_and_position() {
        for bad in (0u8..0x20).chain(0x7f..=0xff) {
            for pos in 0..20 {
                let mut buf = [b'a'; 20];
                buf[pos] = bad;
                assert_eq!(printable_run(&buf), pos, "byte {bad:#x} at {pos}");
                // Bytes after the first bad one must not change the result.
                for &after in &[0x00u8, 0x1f, 0x20, 0x7f, 0xff] {
                    let mut b2 = buf;
                    for v in b2.iter_mut().skip(pos + 1) {
                        *v = after;
                    }
                    assert_eq!(printable_run(&b2), pos);
                }
            }
        }
        for good in 0x20u8..=0x7e {
            assert_eq!(printable_run(&[good; 19]), 19);
        }
        assert_eq!(printable_run(&[]), 0);
    }
}
