//! Sixel images (DCS q): decoding, where the cursor goes after one (as xterm), DECSDM and
//! mode 8452, scrolling, text painting over images, size limits and XTSMGRAPHICS.

mod common;

use common::*;
use termy_engine::{ImagePlacement, Terminal, TerminalOptions};

fn screen(cols: u16, rows: u16) -> Terminal {
    let mut t = term(cols, rows);
    t.set_cell_pixel_size(10, 20);
    t
}

fn layers(t: &Terminal) -> Vec<ImagePlacement> {
    let mut out = Vec::new();
    t.image_placements(&mut out);
    out
}

fn sixel(t: &mut Terminal, params: &str, body: &str) {
    t.feed(format!("\x1bP{params}q{body}\x1b\\").as_bytes());
}

/// The one visible image: (width, height, RGBA).
fn image(t: &Terminal) -> (u32, u32, Vec<u8>) {
    let l = layers(t);
    assert_eq!(l.len(), 1);
    let img = t.image(l[0].image).unwrap();
    (img.width, img.height, img.rgba.to_vec())
}

fn pixel(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 4] {
    let i = ((y * img.0 + x) * 4) as usize;
    img.2[i..i + 4].try_into().unwrap()
}

const RED: [u8; 4] = [255, 0, 0, 255];
const BLACK: [u8; 4] = [0, 0, 0, 255];
const CLEAR: [u8; 4] = [0, 0, 0, 0];

#[test]
fn decodes_bands_repeats_and_registers() {
    let mut t = screen(20, 10);
    // Register 1 red in RGB percent; four full columns, then a new band of two.
    sixel(&mut t, "", "#1;2;100;0;0#1~~~~-!2~");
    let img = image(&t);
    assert_eq!((img.0, img.1), (4, 12));
    assert_eq!(pixel(&img, 0, 0), RED);
    assert_eq!(pixel(&img, 3, 5), RED);
    assert_eq!(pixel(&img, 1, 11), RED);
    // Unset pixels take register 0 (VT340 black) unless P2 is 1.
    assert_eq!(pixel(&img, 3, 6), BLACK);
    t.feed(b"\x1bc");
    t.set_cell_pixel_size(10, 20);
    sixel(&mut t, "0;1", "#1;2;100;0;0#1~~~~-!2~");
    assert_eq!(pixel(&image(&t), 3, 6), CLEAR);
}

#[test]
fn hls_colors_and_the_default_register() {
    let mut t = screen(20, 10);
    // DEC hue 120 is red; register 3 (VT340 green) draws until one is chosen.
    sixel(&mut t, "0;1", "~#2;1;120;50;100#2~#3;1;240;50;100#3~");
    let img = image(&t);
    assert_eq!(pixel(&img, 0, 0), [51, 204, 51, 255]);
    assert_eq!(pixel(&img, 1, 0), RED);
    assert_eq!(pixel(&img, 2, 0), [0, 255, 0, 255]);
}

#[test]
fn raster_attributes_size_the_background() {
    let mut t = screen(20, 10);
    sixel(&mut t, "", "\"1;1;20;30#1;2;100;0;0#1@");
    let img = image(&t);
    assert_eq!((img.0, img.1), (20, 30));
    assert_eq!(pixel(&img, 0, 0), RED);
    assert_eq!(pixel(&img, 19, 29), BLACK);
}

#[test]
fn cursor_ends_on_the_last_row_like_xterm() {
    let mut t = screen(20, 10);
    t.feed(b"\x1b[3;5H");
    // 45 pixels tall in 20 pixel cells: rows 2..=4.
    sixel(&mut t, "", &format!("\"1;1;25;45{}", "!25~-".repeat(8)));
    assert_eq!(pos(&t), (4, 4));
    assert_eq!((layers(&t)[0].x, layers(&t)[0].y), (4, 2));
    // Mode 8452: just right of the image instead.
    t.feed(b"\x1b[?8452h\x1b[3;5H");
    sixel(&mut t, "", "\"1;1;25;45");
    assert_eq!(pos(&t), (7, 4));
    // Past the right margin it wraps to the next row.
    t.feed(b"\x1b[3;19H");
    sixel(&mut t, "", "\"1;1;25;45");
    assert_eq!(pos(&t), (0, 5));
}

#[test]
fn images_past_the_bottom_scroll_the_screen() {
    let mut t = screen(20, 5);
    t.feed(b"top\x1b[5;1H");
    sixel(&mut t, "", "\"1;1;10;60");
    assert_eq!(pos(&t), (0, 4));
    assert_eq!(layers(&t)[0].y, 2);
    assert!(!grid(&t)[0].starts_with("top"), "the text scrolled away");
}

#[test]
fn sixel_display_mode_draws_at_the_top_left() {
    let mut t = screen(20, 5);
    t.feed(b"\x1b[?80h\x1b[3;4H");
    sixel(&mut t, "", "\"1;1;10;60");
    assert_eq!(pos(&t), (3, 2));
    assert_eq!((layers(&t)[0].x, layers(&t)[0].y), (0, 0));
    t.feed(b"\x1b[?80$p");
    assert_eq!(reply(&mut t), "\x1b[?80;1$y");
    t.feed(b"\x1b[?1070$p");
    assert_eq!(reply(&mut t), "\x1b[?1070;3$y");
}

#[test]
fn text_and_erasure_paint_over_sixels() {
    let mut t = screen(20, 5);
    sixel(&mut t, "0;1", "#1;2;100;0;0#1!30~-!30~-!30~-!30~");
    let before = t.image(layers(&t)[0].image).unwrap().version;
    t.feed(b"\x1b[1;2HX");
    let img = image(&t);
    assert_eq!(pixel(&img, 9, 0), RED);
    assert_eq!(pixel(&img, 10, 0), CLEAR, "the printed cell");
    assert_eq!(pixel(&img, 19, 19), CLEAR);
    assert_eq!(pixel(&img, 20, 0), RED);
    assert_ne!(t.image(layers(&t)[0].image).unwrap().version, before);
    t.feed(b"\x1b[2;1H\x1b[K");
    let img = image(&t);
    assert_eq!(pixel(&img, 0, 20), CLEAR);
    assert_eq!(pixel(&img, 29, 23), CLEAR);
}

#[test]
fn sizes_are_bounded() {
    let mut t = Terminal::new(TerminalOptions {
        cols: 20,
        rows: 5,
        image_memory_limit: 1 << 20,
        ..Default::default()
    });
    t.set_cell_pixel_size(10, 20);
    sixel(&mut t, "", "\"1;1;99999;99999!99999~");
    let (w, h, rgba) = image(&t);
    assert!(w <= 10_000 && h <= 10_000);
    assert!(rgba.len() <= 1 << 20);
    sixel(&mut t, "", &"!9999~-".repeat(2000));
    assert!(t.image_count() <= 2);
}

#[test]
fn graphics_attributes() {
    let mut t = screen(20, 5);
    t.feed(b"\x1b[?1;1S");
    assert_eq!(reply(&mut t), "\x1b[?1;0;1024S");
    t.feed(b"\x1b[?2;1S");
    assert_eq!(reply(&mut t), "\x1b[?2;0;200;100S");
    t.feed(b"\x1b[?2;4S");
    assert_eq!(reply(&mut t), "\x1b[?2;0;10000;10000S");
    t.feed(b"\x1b[?3;1S");
    assert_eq!(reply(&mut t), "\x1b[?3;1;0S");
}
