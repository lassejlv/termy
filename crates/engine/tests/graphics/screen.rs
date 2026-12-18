//! How images live with the screen: erasure, the alternate screen, scrollback, resize, budget
//! and animation.

use super::*;

fn one_cell(t: &mut Terminal, id: u32) {
    assert_eq!(put_image(t, id, 10, 20, Put::default()), "OK");
}

#[test]
fn erase_display_clears_screen_images_and_three_clears_scrollback() {
    let mut t = screen(10, 5, 10, 20);
    one_cell(&mut t, 1);
    t.feed(b"\n\n\n\n\n");
    one_cell(&mut t, 2);
    assert_eq!(t.image_count(), 2);
    t.feed(b"\x1b[2J");
    assert_eq!(t.image_count(), 1, "the image in scrollback stays");
    t.feed(b"\x1b[3J");
    assert_eq!(t.image_count(), 0);
}

#[test]
fn screens_keep_their_own_images() {
    let mut t = screen(10, 5, 10, 20);
    one_cell(&mut t, 1);
    t.feed(b"\x1b[?1049h");
    assert!(layers(&t).is_empty());
    assert_eq!(
        put_ref(&mut t, 1, Put::default()).0,
        "ENOENT",
        "ids are per screen"
    );
    one_cell(&mut t, 1);
    assert_eq!(t.image_count(), 2);
    t.feed(b"\x1b[?1049l");
    assert_eq!(layers(&t).len(), 1);
    assert_eq!((layers(&t)[0].x, layers(&t)[0].y), (0, 0));
    t.feed(b"\x1b[?1049h");
    assert!(
        layers(&t).is_empty(),
        "1049 clears the alternate screen and its images"
    );
}

#[test]
fn scrollback_view_shows_images_in_history() {
    let mut t = screen(10, 5, 10, 20);
    one_cell(&mut t, 1);
    t.feed(b"\n\n\n\n\n\n");
    assert!(layers(&t).is_empty());
    t.scroll_display(2);
    let l = layers(&t);
    assert_eq!((l.len(), l[0].y), (1, 0));
}

#[test]
fn reverse_index_scrolls_the_screen_but_not_history() {
    let mut t = screen(10, 5, 10, 20);
    one_cell(&mut t, 1);
    t.feed(b"\n\n\n\n\n\x1b[H");
    assert!(layers(&t).is_empty());
    one_cell(&mut t, 2);
    t.feed(b"\x1bM");
    let positions = |t: &Terminal| layers(t).iter().map(|p| (p.id, p.y)).collect::<Vec<_>>();
    assert_eq!(positions(&t), [(2, 1)]);
    t.scroll_display(1);
    assert_eq!(positions(&t), [(1, 0), (2, 2)]);
}

#[test]
fn placements_follow_their_text_through_resize() {
    let mut t = screen(10, 5, 10, 20);
    t.feed(b"abcdefghijkl\r\n");
    one_cell(&mut t, 1);
    assert_eq!((layers(&t)[0].x, layers(&t)[0].y), (0, 2));
    // Narrower: the wrapped first line takes more rows, so the image moves down with it, step
    // by step (6 columns leave the line exactly full).
    for (cols, row) in [(9, 2), (6, 2), (5, 3), (4, 3), (3, 4), (10, 2)] {
        t.resize(cols, 5);
        assert_eq!(
            (layers(&t)[0].x, layers(&t)[0].y),
            (0, row),
            "{cols} columns"
        );
    }
    // A new cell size refits the placement.
    t.set_cell_pixel_size(5, 10);
    let l = layers(&t);
    assert_eq!(
        (l[0].cols, l[0].rows, l[0].dest),
        (2, 2, [0.0, 0.0, 10.0, 20.0])
    );
}

#[test]
fn old_checkpoints_restore_integer_source_rectangles() {
    let bytes = include_bytes!("../data/images/kitty-placement-v1.bin");
    let t = Terminal::decode_snapshot(bytes).unwrap();
    let p = layers(&t)[0];
    assert_eq!((p.id, p.placement), (4, 9));
    assert_eq!(p.src, [0., 1., 1., 2.]);
    assert_eq!(p.dest, [0., 0., 10., 40.]);
    assert_eq!(
        t.image(p.image).unwrap().rgba,
        [255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255]
    );
}

#[test]
fn fractional_clips_survive_checkpoints_and_rescaling() {
    let mut t = screen(10, 5, 10, 20);
    t.feed(b"\x1b[1;2r");
    send(&mut t, "a=T,i=7,s=1,v=1,c=4,r=2", &[0, 255, 0, 255]);
    t.feed(b"\x1bD");
    assert_eq!(layers(&t).len(), 1);
    let mut restored = Terminal::decode_snapshot(&t.encode_snapshot()).unwrap();
    assert_eq!(layers(&restored), layers(&t));
    restored.set_cell_pixel_size(5, 10);
    let p = layers(&restored)[0];
    assert_eq!(p.src, [0., 0.5, 1., 0.5]);
    assert_eq!(p.dest, [0., 0., 20., 10.]);
    restored.feed(b"\x1bD");
    assert!(layers(&restored).is_empty());
}

#[test]
fn the_budget_evicts_unplaced_images_first() {
    let mut t = Terminal::new(TerminalOptions {
        cols: 10,
        rows: 5,
        image_memory_limit: 3 * (10 * 20 * 4 + 256),
        ..Default::default()
    });
    t.set_cell_pixel_size(10, 20);
    put_image_as(&mut t, "t", 1, 10, 20, Put::default());
    one_cell(&mut t, 2);
    one_cell(&mut t, 3);
    one_cell(&mut t, 4);
    assert_eq!(t.image_count(), 3);
    assert_eq!(put_ref(&mut t, 1, Put::default()).0, "ENOENT");
    assert_eq!(layers(&t).len(), 3);
}

#[test]
fn animation_runs_only_while_visible() {
    let mut t = screen(10, 5, 10, 20);
    one_cell(&mut t, 1);
    let red = [255u8, 0, 0].repeat(200);
    assert_eq!(
        send(&mut t, "a=f,i=1,f=24,s=10,v=20,z=100", &red)
            .unwrap()
            .0,
        "OK"
    );
    assert_eq!(
        t.animate_images(0),
        None,
        "a stopped animation never wakes the host"
    );
    send(&mut t, "a=a,i=1,r=1,z=40", b"");
    send(&mut t, "a=a,i=1,s=3,v=1", b"");
    let first = t.image(layers(&t)[0].image).unwrap().version;
    assert_eq!(t.animate_images(1000), Some(40));
    assert_eq!(t.animate_images(1040), Some(100));
    let view = t.image(layers(&t)[0].image).unwrap();
    assert_ne!(view.version, first);
    assert_eq!(&view.rgba[..4], [255, 0, 0, 255]);
    // Scrolled out of view, it costs nothing: no wake-ups.
    t.feed(b"\n\n\n\n\n\n");
    assert_eq!(t.animate_images(2000), None);
}
