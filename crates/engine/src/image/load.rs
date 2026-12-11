//! Turning transmitted bytes into RGBA: zlib inflation, PNG decoding and raw RGB/RGBA checks,
//! with kitty's error codes.

use super::MAX_SIDE;
use super::command::Command;
use super::inflate;
use super::png;

/// A failed command: kitty's error code and message, sent as `CODE:message`.
#[derive(Debug)]
pub(super) struct Failure {
    pub code: &'static str,
    pub msg: String,
}

pub(super) fn fail<T>(code: &'static str, msg: impl Into<String>) -> Result<T, Failure> {
    Err(Failure {
        code,
        msg: msg.into(),
    })
}

/// Decoded pixels.
#[derive(Debug)]
pub(super) struct Pixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// Sent as 24-bit RGB: frames copy it instead of blending.
    pub opaque: bool,
}

/// Bytes a direct transmission may hold before kitty answers EFBIG: the raw size (plus room for
/// a zlib header) for RGB/RGBA, the budget for PNG.
pub(super) fn direct_limit(cmd: &Command, budget: usize) -> usize {
    match cmd.format {
        24 | 32 => {
            let raw = cmd.width as usize * cmd.height as usize * (cmd.format as usize / 8);
            raw.min(budget) + if cmd.compressed { 1024 } else { 10 }
        }
        _ => budget,
    }
}

/// Checks the keys that must hold before any data is read.
/// The one check kitty makes before a transmission replaces anything.
pub(super) fn check_size(cmd: &Command) -> Result<(), Failure> {
    if cmd.width > MAX_SIDE || cmd.height > MAX_SIDE {
        return fail("EINVAL", "Image too large");
    }
    Ok(())
}

pub(super) fn check_start(cmd: &Command) -> Result<(), Failure> {
    check_size(cmd)?;
    match cmd.format {
        24 | 32 if cmd.width == 0 || cmd.height == 0 => {
            fail("EINVAL", "Zero width/height not allowed")
        }
        24 | 32 | 100 => Ok(()),
        f => fail("EINVAL", format!("Unknown image format: {f}")),
    }
}

/// Decodes `data` as the command's format describes it, within `budget` bytes of RGBA.
pub(super) fn decode(cmd: &Command, data: Vec<u8>, budget: usize) -> Result<Pixels, Failure> {
    let data = if cmd.compressed {
        let expected = match cmd.format {
            100 if cmd.size != 0 => cmd.size as usize,
            100 => budget,
            f => cmd.width as usize * cmd.height as usize * (f as usize / 8),
        };
        match inflate::zlib(&data, expected.min(budget)) {
            Ok(out) if cmd.format != 100 && out.len() != expected => {
                return fail(
                    "EINVAL",
                    "Image data size post inflation does not match expected size",
                );
            }
            Ok(out) => out,
            Err(e) => {
                return fail(
                    "EINVAL",
                    format!("Failed to inflate image data with error: {e:?}"),
                );
            }
        }
    } else {
        data
    };
    if cmd.format == 100 {
        return match png::decode(&data, MAX_SIDE, budget) {
            Ok(img) => Ok(Pixels {
                width: img.width,
                height: img.height,
                rgba: img.rgba,
                opaque: false,
            }),
            Err(png::PngError::TooLarge) => fail("EINVAL", "Image too large"),
            Err(e) => fail("EBADPNG", format!("{e:?}")),
        };
    }
    let (w, h) = (cmd.width as usize, cmd.height as usize);
    let bpp = cmd.format as usize / 8;
    let needed = w * h * bpp;
    if data.len() < needed {
        return fail(
            "ENODATA",
            format!("Insufficient image data: {} < {needed}", data.len()),
        );
    }
    if w * h * 4 > budget {
        return fail("ENOSPC", "Image larger than the image memory limit");
    }
    let rgba = if bpp == 4 {
        let mut data = data;
        data.truncate(needed);
        data
    } else {
        let mut out = Vec::with_capacity(w * h * 4);
        for px in data[..needed].as_chunks::<3>().0 {
            out.extend_from_slice(&[px[0], px[1], px[2], 255]);
        }
        out
    };
    Ok(Pixels {
        width: cmd.width,
        height: cmd.height,
        rgba,
        opaque: bpp == 3,
    })
}
