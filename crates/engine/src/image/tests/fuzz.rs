//! Hostile input for the decoders: mutated and truncated zlib, PNG and sixel data never panic,
//! and what decodes stays within its limits. `TERMY_FUZZ_ROUNDS` raises the rounds.

use super::super::{gif, inflate, jpeg, png, sixel};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

fn rounds() -> usize {
    std::env::var("TERMY_FUZZ_ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(300)
}

/// A copy of `data` with a few flipped bits, overwritten bytes, a truncation or a duplication.
fn mutate(rng: &mut Rng, data: &[u8]) -> Vec<u8> {
    let mut out = data.to_vec();
    for _ in 0..1 + rng.below(4) {
        if out.is_empty() {
            break;
        }
        let at = rng.below(out.len());
        match rng.below(5) {
            0 => out[at] ^= 1 << rng.below(8),
            1 => out[at] = rng.next() as u8,
            2 => out.truncate(at),
            3 => {
                let piece = out[at..].to_vec();
                out.extend_from_slice(&piece[..piece.len().min(64)]);
            }
            _ => out.insert(at, rng.next() as u8),
        }
    }
    out
}

fn pngs() -> Vec<Vec<u8>> {
    let mut blob: &[u8] = include_bytes!("../../../tests/data/images/png-fixtures.bin");
    let mut out = Vec::new();
    while let Some((&len, rest)) = blob.split_first() {
        let rest = &rest[len as usize..];
        let n = u32::from_le_bytes(rest[..4].try_into().unwrap()) as usize;
        out.push(rest[4..4 + n].to_vec());
        let rest = &rest[4 + n..];
        let m = u32::from_le_bytes(rest[..4].try_into().unwrap()) as usize;
        blob = &rest[4 + m..];
    }
    out
}

#[test]
fn mutated_zlib_streams() {
    let mut rng = Rng(0x51ed_270b_27a3_a6c1);
    let base = include_bytes!("../../../tests/data/images/block.zlib");
    for _ in 0..rounds() * 10 {
        let limit = rng.below(40_000);
        if let Ok(out) = inflate::zlib(&mutate(&mut rng, base), limit) {
            assert!(out.len() <= limit);
        }
    }
}

#[test]
fn mutated_pngs() {
    let mut rng = Rng(0x9b97_10f4_4c3a_2e11);
    let pngs = pngs();
    for _ in 0..rounds() * 10 {
        let pick = rng.below(pngs.len());
        let png = mutate(&mut rng, &pngs[pick]);
        let (side, bytes) = (1 + rng.below(64) as u32, rng.below(4096));
        if let Ok(img) = png::decode(&png, side, bytes) {
            assert!(img.width <= side && img.height <= side);
            assert_eq!(img.rgba.len(), img.width as usize * img.height as usize * 4);
            assert!(img.rgba.len() <= bytes);
        }
    }
}

#[test]
fn random_sixel_bodies() {
    const PIECES: &[&[u8]] = &[
        b"#",
        b"!",
        b"\"",
        b"$",
        b"-",
        b";",
        b"~",
        b"?",
        b"@",
        b"0",
        b"1",
        b"2",
        b"9",
        b"100",
        b"360",
        b"99999",
        b"#1;2;100;0;0",
        b"#2;1;120;50;100",
        b"\"1;1;40;30",
        b"!500~",
    ];
    let mut rng = Rng(0x2f6b_8a11_cc0e_d4a7);
    for _ in 0..rounds() * 10 {
        let (side, bytes) = (1 + rng.below(300) as u32, rng.below(80_000));
        let mut s = sixel::Sixel::new(rng.below(3) as u16, side, bytes);
        for _ in 0..rng.below(40) {
            let mut chunk = Vec::new();
            for _ in 0..rng.below(30) {
                if rng.below(6) == 0 {
                    chunk.push(rng.next() as u8);
                } else {
                    chunk.extend_from_slice(PIECES[rng.below(PIECES.len())]);
                }
            }
            s.feed(&chunk);
        }
        if let Some(img) = s.finish() {
            assert!(img.width <= side && img.height <= side);
            assert_eq!(img.rgba.len(), img.width as usize * img.height as usize * 4);
            assert!(img.rgba.len() <= bytes);
        }
    }
}

/// The JPEG and GIF files of the codec fixtures.
fn codec_files() -> Vec<Vec<u8>> {
    let blob: &[u8] = include_bytes!("../../../tests/data/images/codec-fixtures.bin");
    let u32_at = |at: usize| u32::from_le_bytes(blob[at..at + 4].try_into().unwrap()) as usize;
    let (mut at, mut out) = (0, Vec::new());
    while at < blob.len() {
        at += 1 + blob[at] as usize;
        let len = u32_at(at);
        out.push(blob[at + 12..at + 12 + len].to_vec());
        at += 12 + len;
        let frames = u32_at(at);
        at += 4;
        for _ in 0..frames {
            at += 8 + u32_at(at + 4);
        }
    }
    out
}

#[test]
fn mutated_jpegs_and_gifs() {
    let mut rng = Rng(0x7a3c_51d2_9e04_b813);
    let files = codec_files();
    assert!(files.len() >= 20);
    for _ in 0..rounds() * 10 {
        let pick = rng.below(files.len());
        let data = mutate(&mut rng, &files[pick]);
        let (side, bytes) = (1 + rng.below(128) as u32, rng.below(1 << 16));
        if let Ok(img) = jpeg::decode(&data, side, bytes) {
            assert!(img.width.max(img.height) <= side);
            assert_eq!(img.rgba.len(), img.width as usize * img.height as usize * 4);
            assert!(img.rgba.len() <= bytes);
        }
        if let Ok(img) = gif::decode(&data, side, bytes) {
            assert!(img.width <= side && img.height <= side);
            let frame = img.width as usize * img.height as usize * 4;
            assert!(img.frames.iter().all(|(f, _)| f.len() == frame));
            assert!(img.frames.len() * frame <= bytes);
        }
    }
}
