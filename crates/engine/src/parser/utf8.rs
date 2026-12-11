//! Decoding of complete UTF-8 sequences, shared by the parser and printers.

/// The character at the start of `bytes` as a scalar value and its length, when
/// it is printable ASCII or a complete, well-formed multi-byte sequence.
///
/// Each multi-byte form assembles the code point first and then validates it
/// with one combined test (continuation bytes, overlong forms, surrogates and
/// the U+10FFFF limit), so the only branches are on the lead byte.
#[inline(always)]
pub fn decode(bytes: &[u8]) -> Option<(u32, usize)> {
    // 0x80..=0xbf are exactly the bytes below -0x40 as i8.
    let cont = |b: u8| (b as i8) < -0x40;
    let low = |b: u8| (b & 0x3f) as u32;
    match *bytes {
        [b0 @ 0x20..=0x7e, ..] => Some((b0 as u32, 1)),
        [b0 @ 0xc2..=0xdf, b1, ..] => cont(b1).then_some(((b0 as u32 & 0x1f) << 6 | low(b1), 2)),
        [b0 @ 0xe0..=0xef, b1, b2, ..] => {
            let cp = (b0 as u32 & 0x0f) << 12 | low(b1) << 6 | low(b2);
            let valid = cont(b1) & cont(b2) & (cp >= 0x800) & (cp & 0xf800 != 0xd800);
            valid.then_some((cp, 3))
        }
        [b0 @ 0xf0..=0xf4, b1, b2, b3, ..] => {
            let cp = (b0 as u32 & 0x07) << 18 | low(b1) << 12 | low(b2) << 6 | low(b3);
            let valid = cont(b1) & cont(b2) & cont(b3) & (0x1_0000..=0x10_ffff).contains(&cp);
            valid.then_some((cp, 4))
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

    /// The first character of `bytes` as `decode` must report it, from std.
    fn reference(bytes: &[u8]) -> Option<(u32, usize)> {
        let valid = match std::str::from_utf8(bytes) {
            Ok(s) => s,
            Err(e) => std::str::from_utf8(&bytes[..e.valid_up_to()]).unwrap(),
        };
        let c = valid.chars().next()?;
        (!c.is_ascii() || (' '..='~').contains(&c)).then_some((c as u32, c.len_utf8()))
    }

    #[test]
    fn matches_std_for_every_two_and_three_byte_sequence() {
        let tails = [0x41, 0x80, 0x8f, 0x90, 0x9f, 0xa0, 0xbf, 0xc0, 0xff];
        for b0 in 0x80..=0xffu8 {
            for b1 in 0..=0xffu8 {
                let thirds: Vec<u8> = if (0xe0..=0xef).contains(&b0) {
                    (0..=0xff).collect()
                } else {
                    tails.to_vec()
                };
                for b2 in thirds {
                    for b3 in tails {
                        let buf = [b0, b1, b2, b3];
                        assert_eq!(decode(&buf), reference(&buf), "{buf:x?}");
                    }
                }
            }
        }
    }
}
