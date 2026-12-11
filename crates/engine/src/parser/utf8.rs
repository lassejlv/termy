//! Decoding of complete UTF-8 sequences, shared by the parser and printers.

/// The character at the start of `bytes` as a scalar value and its length, when
/// it is printable ASCII or a complete, well-formed multi-byte sequence.
#[inline(always)]
pub fn decode(bytes: &[u8]) -> Option<(u32, usize)> {
    let cont = |b: u8| (b & 0xc0 == 0x80).then_some((b & 0x3f) as u32);
    match *bytes {
        [b0 @ 0x20..=0x7e, ..] => Some((b0 as u32, 1)),
        [b0 @ 0xc2..=0xdf, b1, ..] => Some(((b0 & 0x1f) as u32) << 6 | cont(b1)?).map(|c| (c, 2)),
        [b0 @ 0xe0..=0xef, b1, b2, ..] => {
            let valid = match b0 {
                0xe0 => (0xa0..=0xbf).contains(&b1),
                0xed => (0x80..=0x9f).contains(&b1),
                _ => b1 & 0xc0 == 0x80,
            };
            if !valid {
                return None;
            }
            Some((
                ((b0 & 0x0f) as u32) << 12 | ((b1 & 0x3f) as u32) << 6 | cont(b2)?,
                3,
            ))
        }
        [b0 @ 0xf0..=0xf4, b1, b2, b3, ..] => {
            let valid = match b0 {
                0xf0 => (0x90..=0xbf).contains(&b1),
                0xf4 => (0x80..=0x8f).contains(&b1),
                _ => b1 & 0xc0 == 0x80,
            };
            if !valid {
                return None;
            }
            let c = ((b0 & 0x07) as u32) << 18
                | ((b1 & 0x3f) as u32) << 12
                | cont(b2)? << 6
                | cont(b3)?;
            Some((c, 4))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::decode;

    #[test]
    fn matches_std_for_every_scalar_and_rejects_the_rest() {
        let mut buf = [0u8; 4];
        for c in (' '..='~').chain('\u{80}'..=char::MAX) {
            let s = c.encode_utf8(&mut buf);
            let mut padded = s.as_bytes().to_vec();
            padded.extend_from_slice(b"xyz");
            assert_eq!(decode(s.as_bytes()), Some((c as u32, s.len())), "{c:?}");
            assert_eq!(decode(&padded), Some((c as u32, s.len())), "{c:?} padded");
            if s.len() > 1 {
                let mut cut = s.as_bytes()[..s.len() - 1].to_vec();
                assert_eq!(decode(&cut), None, "truncated {c:?}");
                cut.extend_from_slice(b"xyz");
                assert_eq!(decode(&cut), None, "truncated {c:?} padded");
            }
        }
        for b in 0u8..=0xff {
            let expected = (0x20..=0x7e).contains(&b).then_some((b as u32, 1));
            assert_eq!(decode(&[b, b'a', b'a', b'a']), expected, "{b:#x}");
        }
        for bad in [
            &b"\x1b"[..],
            b"\x7f",
            b"\xc0\x80xx",
            b"\xe0\x9f\xbfx",
            b"\xed\xa0\x80x",
            b"\xf0\x8f\xbf\xbf",
            b"\xf4\x90\x80\x80x",
            b"\x80",
            b"\xc0\x80",
            b"\xc1\xbf",
            b"\xe0\x80\x80",
            b"\xed\xa0\x80",
            b"\xf0\x80\x80\x80",
            b"\xf4\x90\x80\x80",
            b"\xf5\x80\x80\x80",
            b"\xe4\xb8\x41",
        ] {
            assert_eq!(decode(bad), None, "{bad:?}");
        }
    }
}
