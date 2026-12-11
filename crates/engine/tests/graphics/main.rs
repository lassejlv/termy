//! Kitty's graphics tests (kitty_tests/graphics.py) that need a whole screen: placement,
//! draw order, relative placements, Unicode placeholders, scrolling, reset and deletion; plus
//! termy's own checks of erasure, the alternate screen, resize and animation.

#[path = "../common/mod.rs"]
mod common;
mod iterm;
mod kitty;
mod placeholders;
mod screen;

use termy_engine::{ImagePlacement, Terminal, TerminalOptions};

/// Kitty's `create_screen`: `cols` x `lines` cells of `cw` x `ch` pixels, 5 lines of scrollback.
pub fn screen(cols: u16, lines: u16, cw: u16, ch: u16) -> Terminal {
    let mut t = Terminal::new(TerminalOptions {
        cols,
        rows: lines,
        scrollback_lines: 5.max(lines as usize),
        ..Default::default()
    });
    t.set_cell_pixel_size(cw, ch);
    t
}

pub fn b64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let n = chunk.iter().fold(0u32, |n, &b| n << 8 | b as u32) << (8 * (3 - chunk.len()));
        for i in 0..4 {
            out.push(if i <= chunk.len() {
                ALPHABET[(n >> (18 - 6 * i)) as usize & 63] as char
            } else {
                '='
            });
        }
    }
    out
}

/// Sends a graphics command; the reply's code and keys (`("OK", "i=1,p=2")`), if any.
pub fn send(t: &mut Terminal, keys: &str, payload: &[u8]) -> Option<(String, String)> {
    let mut apc = format!("\x1b_G{keys}");
    if !payload.is_empty() {
        apc.push(';');
        apc.push_str(&b64(payload));
    }
    apc.push_str("\x1b\\");
    t.feed(apc.as_bytes());
    let out = String::from_utf8(t.take_output()?).unwrap();
    let body = out
        .strip_prefix("\x1b_G")
        .unwrap()
        .strip_suffix("\x1b\\")
        .unwrap();
    let (keys, message) = body.split_once(';').unwrap();
    let code = message.split(':').next().unwrap();
    Some((code.to_string(), keys.to_string()))
}

/// Kitty's `put_cmd` keys, every one spelled out as its test helper does.
#[derive(Clone, Copy, Default)]
pub struct Put {
    pub z: i32,
    pub c: u32,
    pub r: u32,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub cx: u32,
    pub cy: u32,
    pub p: u32,
    pub cursor: u32,
    pub unicode: u32,
    pub parent: u32,
    pub parent_p: u32,
    pub dx: i32,
    pub dy: i32,
}

impl Put {
    fn keys(&self) -> String {
        format!(
            "z={},c={},r={},x={},y={},w={},h={},X={},Y={},p={},C={},U={},P={},Q={},H={},V={}",
            self.z,
            self.c,
            self.r,
            self.x,
            self.y,
            self.w,
            self.h,
            self.cx,
            self.cy,
            self.p,
            self.cursor,
            self.unicode,
            self.parent,
            self.parent_p,
            self.dx,
            self.dy
        )
    }
}

/// Kitty's `put_image`: transmits and places `w` x `h` RGB pixels as image `id` (0: none).
pub fn put_image(t: &mut Terminal, id: u32, w: u32, h: u32, put: Put) -> String {
    put_image_as(t, "T", id, w, h, put)
}

pub fn put_image_as(t: &mut Terminal, action: &str, id: u32, w: u32, h: u32, put: Put) -> String {
    let id = if id == 0 {
        String::new()
    } else {
        format!("i={id},")
    };
    let keys = format!("a={action},f=24,{id}s={w},v={h},{}", put.keys());
    let data = vec![b'x'; (w * h * 3) as usize];
    send(t, &keys, &data).map_or_else(String::new, |(code, _)| code)
}

/// Kitty's `put_ref`: another placement of image `id`.
pub fn put_ref(t: &mut Terminal, id: u32, put: Put) -> (String, String) {
    send(t, &format!("a=p,i={id},{}", put.keys()), b"").unwrap()
}

pub fn delete(t: &mut Terminal, keys: &str) {
    send(t, &format!("a=d,{keys}"), b"");
}

pub fn layers(t: &Terminal) -> Vec<ImagePlacement> {
    let mut out = Vec::new();
    t.image_placements(&mut out);
    out
}

/// A layer's source rectangle as fractions of its image: left, top, right, bottom.
pub fn src(t: &Terminal, p: &ImagePlacement) -> [f32; 4] {
    let img = t.image(p.image).unwrap();
    let (w, h) = (img.width as f32, img.height as f32);
    [
        p.src[0] / w,
        p.src[1] / h,
        (p.src[0] + p.src[2]) / w,
        (p.src[1] + p.src[3]) / h,
    ]
}

pub fn assert_near(a: [f32; 4], b: [f32; 4]) {
    assert!(
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4),
        "{a:?} != {b:?}"
    );
}

pub fn ok(keys: &str) -> (String, String) {
    ("OK".to_string(), keys.to_string())
}
