//! JPEG and GIF decoding against what PIL (libjpeg-turbo, its GIF composer) makes of the same
//! files: every sampling, grayscale, progressive, optimized tables, Adobe CMYK, EXIF
//! orientation; still, interlaced and animated GIFs with each disposal and local tables.

use super::super::{gif, jpeg};

struct Case {
    name: String,
    data: Vec<u8>,
    size: (u32, u32),
    frames: Vec<(Vec<u8>, u32)>,
}

fn cases() -> Vec<Case> {
    let blob: &[u8] = include_bytes!("../../../tests/data/images/codec-fixtures.bin");
    let u32_of = |b: &[u8]| u32::from_le_bytes(b.try_into().unwrap());
    let mut at = 0;
    let mut out = Vec::new();
    while at < blob.len() {
        let mut take = |n: usize| {
            at += n;
            &blob[at - n..at]
        };
        let n = take(1)[0] as usize;
        let name = String::from_utf8(take(n).to_vec()).unwrap();
        let len = u32_of(take(4)) as usize;
        let size = (u32_of(take(4)), u32_of(take(4)));
        let data = take(len).to_vec();
        let count = u32_of(take(4));
        let frames = (0..count)
            .map(|_| {
                let delay = u32_of(take(4));
                let n = u32_of(take(4)) as usize;
                (take(n).to_vec(), delay)
            })
            .collect();
        out.push(Case {
            name,
            data,
            size,
            frames,
        });
    }
    out
}

/// The largest channel difference and how many channel values differ by more than 1.
fn compare(a: &[u8], b: &[u8]) -> (u8, usize) {
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).fold((0, 0), |(worst, off), (&x, &y)| {
        let d = x.abs_diff(y);
        (worst.max(d), off + (d > 1) as usize)
    })
}

#[test]
fn jpegs_decode_like_libjpeg() {
    let mut seen = 0;
    for case in cases().iter().filter(|c| c.name.starts_with("jpeg:")) {
        let img = jpeg::decode(&case.data, 10_000, 1 << 26)
            .unwrap_or_else(|e| panic!("{}: {e:?}", case.name));
        assert_eq!((img.width, img.height), case.size, "{}", case.name);
        let (worst, off) = compare(&img.rgba, &case.frames[0].0);
        eprintln!(
            "{}: worst {worst}, {off} values off by more than 1",
            case.name
        );
        assert!(
            worst <= 3 && off * 100 <= img.rgba.len(),
            "{}: worst {worst}, {off} off",
            case.name
        );
        seen += 1;
    }
    assert!(seen >= 12);
}

#[test]
fn gifs_compose_like_pil() {
    let mut seen = 0;
    for case in cases().iter().filter(|c| c.name.starts_with("gif:")) {
        let img = gif::decode(&case.data, 10_000, 1 << 26)
            .unwrap_or_else(|e| panic!("{}: {e:?}", case.name));
        assert_eq!((img.width, img.height), case.size, "{}", case.name);
        assert_eq!(img.frames.len(), case.frames.len(), "{}", case.name);
        for (i, ((mine, delay), (theirs, duration))) in
            img.frames.iter().zip(&case.frames).enumerate()
        {
            assert_eq!(mine, theirs, "{} frame {i}", case.name);
            if case.frames.len() > 1 {
                assert_eq!(*delay, (*duration).max(20), "{} frame {i}", case.name);
            }
        }
        seen += 1;
    }
    assert_eq!(seen, 5);
}

#[test]
fn hostile_sizes_are_refused() {
    let tiny = b"GIF89a\x01\0\x01\0\0\0\0\x2c\0\0\0\0\xff\xff\xff\xff\0\x02\0\x3b";
    assert_eq!(
        gif::decode(tiny, 10_000, 1 << 20).unwrap_err().0,
        "bad frame rectangle"
    );
    let case = cases().into_iter().find(|c| c.name == "jpeg:444").unwrap();
    assert!(jpeg::decode(&case.data, 16, 1 << 20).is_err());
    assert!(jpeg::decode(&case.data, 100, 100).is_err());
    assert!(jpeg::decode(&case.data[..case.data.len() / 2], 100, 1 << 20).is_ok());
    let marker = case
        .data
        .windows(2)
        .position(|w| w == [0xff, 0xc0])
        .unwrap();
    let mut duplicate = case.data.clone();
    let length = u16::from_be_bytes([case.data[marker + 2], case.data[marker + 3]]) as usize;
    duplicate.splice(
        marker..marker,
        case.data[marker..marker + 2 + length].iter().copied(),
    );
    assert_eq!(
        jpeg::decode(&duplicate, 100, 1 << 20).unwrap_err().0,
        "duplicate frame"
    );
    assert!(jpeg::decode(b"\xff\xd8\xff\xd9", 100, 1 << 20).is_err());
}
