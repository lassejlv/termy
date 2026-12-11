//! Kitty's own graphics tests (kitty_tests/graphics.py) for transmission, image numbers, quotas
//! and animation frames, run on the graphics layer the way kitty runs them on its manager.
//! Kitty keeps 24-bit images as RGB; here every image is RGBA, so byte counts are converted.

mod codecs;
mod frames;
mod fuzz;
mod load;

use super::placement::CellSize;
use super::store::{IMAGE_OVERHEAD, Image};
use super::{DEFAULT_IMAGE_MEMORY, Graphics, ImageId, ScreenInfo};

/// A reply, split like kitty's `parse_full_response`.
#[derive(Debug, Default, PartialEq)]
struct Reply {
    code: String,
    msg: String,
    id: u32,
    number: u32,
    frame: u32,
    placement: u32,
    /// The keys as sent, like `i=1,I=2`.
    keys: String,
}

struct Kitty {
    g: Graphics,
    info: ScreenInfo,
}

impl Kitty {
    fn new() -> Self {
        Kitty::with_limit(DEFAULT_IMAGE_MEMORY)
    }

    /// Kitty's `create_screen()`: 5x5 cells of 10x20 pixels.
    fn with_limit(limit: usize) -> Self {
        Kitty {
            g: Graphics::new(limit),
            info: ScreenInfo {
                index: 0,
                top: 0,
                cursor_x: 0,
                cursor_line: 0,
                cell: CellSize {
                    width: 10,
                    height: 20,
                },
            },
        }
    }

    /// Sends `ESC _ G keys ; base64(payload) ESC \` and returns the reply.
    fn raw(&mut self, keys: &str, payload: &[u8]) -> Option<String> {
        let mut apc = format!("G{keys}").into_bytes();
        if !payload.is_empty() {
            apc.push(b';');
            crate::base64::encode(payload, &mut apc);
        }
        let reply = self.g.kitty(&apc, &self.info).reply?;
        Some(String::from_utf8(reply).unwrap())
    }

    /// The reply's message after `;`, as kitty's `parse_response`.
    fn msg(&mut self, keys: &str, payload: &[u8]) -> Option<String> {
        let reply = self.raw(keys, payload)?;
        let body = reply.split_once(';').unwrap().1;
        Some(body.strip_suffix("\x1b\\").unwrap().to_string())
    }

    /// The reply's code and keys, as kitty's `parse_response_with_ids`.
    fn ids(&mut self, keys: &str, payload: &[u8]) -> Option<(String, String)> {
        let reply = self.reply(keys, payload)?;
        Some((reply.code, reply.keys))
    }

    fn reply(&mut self, keys: &str, payload: &[u8]) -> Option<Reply> {
        let raw = self.raw(keys, payload)?;
        let raw = raw
            .strip_prefix("\x1b_G")
            .unwrap()
            .strip_suffix("\x1b\\")
            .unwrap();
        let (head, body) = raw.split_once(';').unwrap();
        let (code, msg) = body.split_once(':').unwrap_or((body, ""));
        let mut r = Reply {
            code: code.into(),
            msg: msg.into(),
            keys: head.into(),
            ..Reply::default()
        };
        for kv in head.split(',').filter(|kv| !kv.is_empty()) {
            let (k, v) = kv.split_once('=').unwrap();
            let v = v.parse().unwrap();
            match k {
                "i" => r.id = v,
                "I" => r.number = v,
                "r" => r.frame = v,
                "p" => r.placement = v,
                _ => panic!("unexpected key {k}"),
            }
        }
        Some(r)
    }

    fn find(&self, id: u32) -> Option<ImageId> {
        self.g.store.by_client(0, id)
    }

    fn image(&self, id: u32) -> &Image {
        let found = self
            .find(id)
            .unwrap_or_else(|| panic!("no image with id {id}"));
        self.g.store.get(found).unwrap()
    }

    fn by_number(&self, number: u32) -> Option<ImageId> {
        self.g.store.by_number(0, number)
    }

    fn count(&self) -> usize {
        self.g.image_count()
    }

    fn used(&self) -> usize {
        self.g.store.used()
    }
}

/// Kitty's `byte_block`: `n` bytes counting through 0..=255 over and over.
fn block(n: usize) -> Vec<u8> {
    (0..n).map(|i| i as u8).collect()
}

/// RGB pixels as the store keeps them: opaque RGBA.
fn rgba(rgb: &[u8]) -> Vec<u8> {
    rgb.chunks(3)
        .flat_map(|p| [p[0], p[1], p[2], 255])
        .collect()
}

/// What an image of `w` x `h` pixels costs the budget.
fn cost(w: usize, h: usize) -> usize {
    w * h * 4 + IMAGE_OVERHEAD
}

/// Kitty's `make_send_command` defaults: frame 4x3 RGB pixels of image 1.
const FRAME_KEYS: &str = "s=4,v=3,f=24,i=1,a=f";

/// `defaults` with the keys of `over` replacing theirs (an empty value drops a key).
fn keys(defaults: &str, over: &str) -> String {
    let pairs = |s: &str| -> Vec<(String, String)> {
        s.split(',')
            .filter(|kv| !kv.is_empty())
            .map(|kv| {
                let (k, v) = kv.split_once('=').unwrap();
                (k.to_string(), v.to_string())
            })
            .collect()
    };
    let over = pairs(over);
    let mut out: Vec<(String, String)> = pairs(defaults)
        .into_iter()
        .filter(|(k, _)| !over.iter().any(|(o, _)| o == k))
        .collect();
    out.extend(over);
    out.iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join(",")
}

impl Kitty {
    /// Kitty's `li`: a frame command with `FRAME_KEYS` defaults and the 4x3 `abcdefghijkl`
    /// pixels unless a payload is given.
    fn li(&mut self, over: &str, payload: Option<&[u8]>) -> Option<Reply> {
        let base = b"abcdefghijkl".repeat(3);
        self.reply(&keys(FRAME_KEYS, over), payload.unwrap_or(&base))
    }
}
