//! iTerm2's inline images (OSC 1337 File=, MultipartFile=/FilePart=/FileEnd): decoding PNG,
//! JPEG and animated GIF, iTerm2's sizing, the cursor after an image, and downloads.

use super::common::pos;
use super::*;
use termy_engine::Event;

const PNG: &[u8] = include_bytes!("../data/images/iterm.png");
const JPEG: &[u8] = include_bytes!("../data/images/iterm.jpg");
const GIF: &[u8] = include_bytes!("../data/images/iterm.gif");

fn file(t: &mut Terminal, args: &str, data: &[u8]) {
    t.feed(format!("\x1b]1337;File={args}:{}\x07", b64(data)).as_bytes());
}

/// (cells across, cells down, image size) of the one visible image.
fn shown(t: &Terminal) -> (u32, u32, (u32, u32)) {
    let l = layers(t);
    assert_eq!(l.len(), 1, "{l:?}");
    let img = t.image(l[0].image).unwrap();
    (l[0].cols, l[0].rows, (img.width, img.height))
}

#[test]
fn png_at_its_own_size_moves_the_cursor_past_it() {
    // 40x20 pixels in 10x20 cells: 4x1 cells.
    let mut t = screen(20, 5, 10, 20);
    t.feed(b"ab");
    file(&mut t, "inline=1", PNG);
    assert_eq!(shown(&t), (4, 1, (40, 20)));
    assert_eq!((layers(&t)[0].x, layers(&t)[0].y), (2, 0));
    assert_eq!(
        layers(&t)[0].dest,
        [0.0, 0.0, 40.0, 20.0],
        "drawn at its own size"
    );
    assert_eq!(pos(&t), (6, 0));
    let img = t.image(layers(&t)[0].image).unwrap();
    assert_eq!(&img.rgba[..4], [200, 30, 30, 255]);
}

#[test]
fn jpeg_and_sizes_in_cells_pixels_and_percent() {
    let mut t = screen(20, 10, 10, 20);
    file(&mut t, "inline=1;width=8", JPEG);
    assert_eq!(
        shown(&t),
        (8, 2, (40, 20)),
        "8 cells wide keeps the aspect: 80x40 px"
    );
    t.feed(b"\x1bc");
    t.set_cell_pixel_size(10, 20);
    file(&mut t, "inline=1;height=60px", JPEG);
    assert_eq!(shown(&t), (12, 3, (40, 20)));
    t.feed(b"\x1bc");
    t.set_cell_pixel_size(10, 20);
    file(&mut t, "inline=1;width=45px", JPEG);
    assert_eq!(shown(&t), (5, 2, (40, 20)));
    assert_eq!(
        layers(&t)[0].dest,
        [0.0, 0.0, 45.0, 22.0],
        "exact pixels, not whole cells"
    );
    t.feed(b"\x1bc");
    t.set_cell_pixel_size(10, 20);
    file(
        &mut t,
        "inline=1;width=50%;height=2;preserveAspectRatio=0",
        JPEG,
    );
    assert_eq!(shown(&t), (10, 2, (40, 20)));
    t.feed(b"\x1bc");
    t.set_cell_pixel_size(10, 20);
    file(&mut t, "inline=1;width=10;height=10", JPEG);
    assert_eq!(shown(&t), (10, 3, (40, 20)), "fits the box: 100x50 px");
}

#[test]
fn wide_images_shrink_to_the_session() {
    let mut t = screen(2, 5, 10, 20);
    file(&mut t, "inline=1", PNG);
    assert_eq!(shown(&t), (2, 1, (40, 20)), "20x10 px");
}

#[test]
fn animated_gifs_animate() {
    let mut t = screen(20, 5, 10, 20);
    file(&mut t, "inline=1", GIF);
    let (_, _, size) = shown(&t);
    assert_eq!(size, (20, 10));
    let first = t.image(layers(&t)[0].image).unwrap().rgba[..4].to_vec();
    assert_eq!(first, [255, 0, 0, 255]);
    assert_eq!(t.animate_images(1000), Some(50));
    assert_eq!(t.animate_images(1050), Some(60));
    assert_eq!(
        &t.image(layers(&t)[0].image).unwrap().rgba[..4],
        [0, 255, 0, 255]
    );
}

#[test]
fn multipart_transfers() {
    let mut t = screen(20, 5, 10, 20);
    t.feed(b"\x1b]1337;MultipartFile=inline=1;size=111\x07");
    let data = b64(PNG);
    for part in data.as_bytes().chunks(40) {
        t.feed(b"\x1b]1337;FilePart=");
        t.feed(part);
        t.feed(b"\x07");
    }
    assert!(layers(&t).is_empty(), "nothing before FileEnd");
    t.feed(b"\x1b]1337;FileEnd\x07");
    assert_eq!(shown(&t), (4, 1, (40, 20)));
    t.feed(b"\x1b]1337;FileEnd\x07");
    assert_eq!(t.image_count(), 1, "a second FileEnd has nothing to finish");
}

#[test]
fn cursor_can_stay_and_text_paints_over() {
    let mut t = screen(20, 5, 10, 20);
    file(&mut t, "inline=1;doNotMoveCursor=1", PNG);
    assert_eq!(pos(&t), (0, 0));
    t.feed(b"X");
    let img = t.image(layers(&t)[0].image).unwrap();
    assert_eq!(&img.rgba[..4], [0, 0, 0, 0], "the printed cell is cleared");
    assert_eq!(&img.rgba[40..44], [200, 30, 30, 255]);
}

#[test]
fn downloads_and_unknown_data() {
    let mut t = screen(20, 5, 10, 20);
    let name = b64(b"notes.txt");
    file(&mut t, &format!("name={name};size=5"), b"hello");
    let events: Vec<Event> = t.drain_events().collect();
    assert_eq!(
        events,
        [Event::FileDownload {
            name: "notes.txt".into(),
            data: b"hello".to_vec()
        }]
    );
    assert_eq!(t.image_count(), 0);
    file(&mut t, "inline=1", b"not an image");
    assert_eq!((t.image_count(), pos(&t)), (0, (0, 0)));
}
