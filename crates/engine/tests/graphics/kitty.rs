//! test_image_put, test_image_layer_grouping, test_image_parents, test_gr_scroll,
//! test_gr_reset and test_gr_delete.

use super::common::pos;
use super::*;

const CW: u32 = 10;
const CH: u32 = 20;

fn place(p: &ImagePlacement) -> (i32, i32, [f32; 4]) {
    (p.x, p.y, p.dest)
}

#[test]
fn chunked_frame_replies_identify_the_upload() {
    let mut t = screen(10, 5, 10, 20);
    let red = [255, 0, 0, 255];
    let green = [0, 255, 0, 255];
    assert_eq!(send(&mut t, "a=T,i=7,s=1,v=1", &red), Some(ok("i=7")));
    let image = layers(&t)[0].image;
    assert_eq!(send(&mut t, "a=f,i=7,s=1,v=1,m=1", &green[..3]), None);
    assert_eq!(send(&mut t, "a=f,m=0", &green[3..]), Some(ok("i=7,r=2")));
    assert_eq!(t.image(image).unwrap().rgba, red);
    send(&mut t, "a=a,i=7,c=2", b"");
    assert_eq!(t.image(image).unwrap().rgba, green);
}

#[test]
fn continuation_without_action_edits_the_displayed_frame() {
    let mut t = screen(10, 5, 10, 20);
    send(&mut t, "a=T,i=7,s=2,v=1,f=24", b"abcdef");
    let image = layers(&t)[0].image;
    let version = t.image(image).unwrap().version;
    let generation = t.images_generation();
    assert_eq!(send(&mut t, "a=f,i=7,r=1,s=2,v=1,f=24,m=1", b"abc"), None);
    assert_eq!(send(&mut t, "m=1", b"xyz"), None);
    assert_eq!(t.image(image).unwrap().rgba, b"abc\xffdef\xff");
    assert_eq!(send(&mut t, "m=0", b""), Some(ok("i=7,r=1")));
    assert_ne!(t.images_generation(), generation);
    let view = t.image(image).unwrap();
    assert_ne!(view.version, version);
    assert_eq!(view.rgba, b"abc\xffxyz\xff");
    assert_eq!(layers(&t).len(), 1);
}

#[test]
fn chunked_frame_errors_respect_quiet_levels() {
    let mut t = screen(10, 5, 10, 20);
    send(&mut t, "a=t,i=7,s=1,v=1", b"rgba");
    let upload = |t: &mut Terminal, first, last, data: &[u8]| {
        let keys = format!("a=f,i=7,s=1,v=1,m=1,q={first}");
        assert_eq!(send(t, &keys, b"rgb"), None);
        send(t, &format!("a=f,m=0,q={last}"), data)
    };
    assert_eq!(
        upload(&mut t, 1, 0, b""),
        Some(("ENODATA".into(), "i=7,r=2".into()))
    );
    assert_eq!(upload(&mut t, 2, 0, b""), None);
    assert_eq!(
        upload(&mut t, 1, 0, &[0; 16]),
        Some(("EFBIG".into(), "i=7,r=2".into()))
    );
    assert_eq!(upload(&mut t, 0, 2, &[0; 16]), None);
    assert_eq!(upload(&mut t, 1, 0, b"a"), None);
}

#[test]
fn image_put() {
    let mut t = screen(10, 5, 10, 20);
    assert_eq!(put_image(&mut t, 1, CW, CH, Put::default()), "OK");
    let l0 = layers(&t);
    assert_eq!(l0.len(), 1);
    assert_near(src(&t, &l0[0]), [0.0, 0.0, 1.0, 1.0]);
    assert_eq!(place(&l0[0]), (0, 0, [0.0, 0.0, 10.0, 20.0]));
    assert_eq!(pos(&t), (1, 0));
    let put = Put {
        c: 10,
        r: 1,
        x: 2,
        y: 1,
        w: 3,
        h: 5,
        cx: 3,
        cy: 1,
        z: -1,
        p: 17,
        ..Put::default()
    };
    assert_eq!(put_ref(&mut t, 1, put), ok("i=1,p=17"));
    let l2 = layers(&t);
    assert_eq!(l2.len(), 2);
    assert_eq!(l2[1], l0[0]);
    assert_near(src(&t, &l2[0]), [0.2, 0.05, 0.5, 0.3]);
    assert_eq!(place(&l2[0]), (1, 0, [3.0, 1.0, 97.0, 19.0]));
    assert_eq!(pos(&t), (0, 1));
    let stay = Put {
        cursor: 1,
        ..Put::default()
    };
    assert_eq!(put_image(&mut t, 2, 10, 20, stay), "OK");
    assert_eq!(pos(&t), (0, 1));
    t.feed(b"\x1bc");
    assert_eq!(t.image_count(), 0);
    let three = Put {
        c: 3,
        ..Put::default()
    };
    assert_eq!(put_image(&mut t, 3, 2 * CW, 2 * CH, three), "OK");
    assert_eq!(pos(&t), (3, 2));
    assert_eq!(place(&layers(&t)[0]), (0, 0, [0.0, 0.0, 30.0, 60.0]));
}

#[test]
fn unscaled_images_cover_only_their_pixel_rows() {
    let mut t = screen(20, 10, 10, 20);
    let centered = Put {
        cx: 2,
        ..Put::default()
    };
    put_image(&mut t, 42, 16, 16, centered);
    assert_eq!(pos(&t), (2, 0));
    delete(&mut t, "d=y,y=2");
    let p = layers(&t)[0];
    assert_eq!((p.cols, p.rows), (2, 1));
    t.set_cell_pixel_size(8, 12);
    let p = layers(&t)[0];
    assert_eq!((p.cols, p.rows), (3, 2));
    delete(&mut t, "d=y,y=2");
    assert!(layers(&t).is_empty());
}

#[test]
fn draw_order() {
    let mut t = screen(10, 5, 10, 20);
    let order = |t: &Terminal| -> Vec<(u32, u32, i32)> {
        layers(t).iter().map(|l| (l.id, l.placement, l.z)).collect()
    };
    assert_eq!(put_image(&mut t, 1, 10, 20, Put::default()), "OK");
    for (p, z) in [(2, 0), (3, -2), (4, -2)] {
        let put = Put {
            c: 2,
            r: 1,
            p,
            z,
            ..Put::default()
        };
        put_ref(&mut t, 1, put);
    }
    assert_eq!(order(&t), [(1, 3, -2), (1, 4, -2), (1, 0, 0), (1, 2, 0)]);
    let below = Put {
        z: -1,
        ..Put::default()
    };
    assert_eq!(put_image(&mut t, 2, 8, 16, below), "OK");
    assert_eq!(
        order(&t),
        [(1, 3, -2), (1, 4, -2), (2, 0, -1), (1, 0, 0), (1, 2, 0)]
    );
}

/// Visible placements as (image id, placement id, column, row), sorted.
fn positions(t: &Terminal) -> Vec<(u32, u32, i32, i32)> {
    let mut out: Vec<_> = layers(t)
        .iter()
        .map(|l| (l.id, l.placement, l.x, l.y))
        .collect();
    out.sort();
    out
}

fn child(p: u32, parent: u32, parent_p: u32, dx: i32, dy: i32) -> Put {
    Put {
        p,
        parent,
        parent_p,
        dx,
        dy,
        ..Put::default()
    }
}

#[test]
fn image_parents() {
    let mut t = screen(10, 5, 10, 20);
    assert_eq!(put_image(&mut t, 1, 10, 20, Put::default()), "OK");
    assert_eq!(put_ref(&mut t, 1, child(1, 0, 0, 0, 0)), ok("i=1,p=1"));
    let mut pos = vec![(1, 0, 0, 0), (1, 1, 1, 0)];
    assert_eq!(positions(&t), pos);
    let missing = |p, q| ("ENOPARENT".to_string(), format!("i=1,p={p}")).eq(&q);
    assert!(missing(33, put_ref(&mut t, 1, child(33, 1, 2, 0, 0))));
    assert!(missing(33, put_ref(&mut t, 1, child(33, 33, 0, 0, 0))));
    let own = put_ref(&mut t, 1, child(1, 1, 1, 0, 0));
    assert_eq!(own, ("EINVAL".into(), "i=1,p=1".into()));

    assert_eq!(put_image(&mut t, 2, 10, 20, Put::default()), "OK");
    pos.push((2, 0, 2, 0));
    assert_eq!(positions(&t), pos);
    let before = common::pos(&t);
    assert_eq!(put_ref(&mut t, 1, child(2, 2, 0, 0, 3)), ok("i=1,p=2"));
    assert_eq!(
        common::pos(&t),
        before,
        "a child image leaves the cursor alone"
    );
    pos.push((1, 2, 2, 3));
    assert_eq!(put_ref(&mut t, 2, child(3, 2, 0, 0, 4)), ok("i=2,p=3"));
    pos.push((2, 3, 2, 4));
    assert_eq!(put_ref(&mut t, 2, child(4, 2, 3, -1, 0)), ok("i=2,p=4"));
    pos.push((2, 4, 1, 4));
    pos.sort();
    assert_eq!(positions(&t), pos);
    let cycle = put_ref(&mut t, 2, child(3, 2, 4, 0, 0));
    assert_eq!(cycle, ("ECYCLE".into(), "i=2,p=3".into()));
    assert_eq!(positions(&t), pos);
    let deep = (5..12).find_map(|i| {
        let (code, _) = put_ref(&mut t, 2, child(i, 2, i - 1, -1, 0));
        (code != "OK").then_some(code)
    });
    assert_eq!(deep.as_deref(), Some("ETOODEEP"));
    // Deleting a parent deletes its descendants.
    delete(&mut t, "d=i,i=2,p=3");
    pos.retain(|&(i, p, ..)| !(i == 2 && (p == 3 || p == 4)));
    assert_eq!(positions(&t), pos);
    assert_eq!(put_ref(&mut t, 2, child(3, 2, 0, 0, 4)), ok("i=2,p=3"));
    let grandchild = child(97, 2, 3, 0, 0);
    assert_eq!(put_image(&mut t, 3, 10, 20, grandchild), "OK");
    pos.extend([(2, 3, 2, 4), (3, 97, 2, 4)]);
    pos.sort();
    assert_eq!(positions(&t), pos);
    // And images left without placements go with them.
    delete(&mut t, "d=i,i=2");
    assert_eq!(positions(&t), [(1, 0, 0, 0), (1, 1, 1, 0)]);
    let virtual_child = Put {
        unicode: 1,
        ..child(11, 1, 0, 0, 0)
    };
    let refused = put_ref(&mut t, 1, virtual_child);
    assert_eq!(refused, ("EINVAL".into(), "i=1,p=11".into()));

    // Children of a virtual placement follow its first placeholder cell.
    let mut t = screen(10, 5, 10, 20);
    let virt = Put {
        c: 4,
        r: 2,
        unicode: 1,
        ..Put::default()
    };
    put_image(&mut t, 42, 20, 20, virt);
    assert!(positions(&t).is_empty());
    assert_eq!(put_ref(&mut t, 42, child(11, 42, 0, 1, 2)), ok("i=42,p=11"));
    assert!(positions(&t).is_empty(), "no placeholder cells yet");
    let cells = "\u{10EEEE}\u{305}\u{305}\u{10EEEE}\u{305}\u{30D}";
    t.feed(format!("\x1b[38;5;42m\x1b[2;2H{cells}\x1b[H{cells}").as_bytes());
    assert_eq!(
        positions(&t),
        [(42, 0, 0, 0), (42, 0, 1, 1), (42, 11, 1, 2)]
    );
    t.feed(b"\x1b[H\x1b[J");
    assert!(positions(&t).is_empty());
    t.feed(format!("\x1b[3;3H{cells}").as_bytes());
    assert_eq!(positions(&t), [(42, 0, 2, 2), (42, 11, 3, 4)]);
}

const INDEX: &[u8] = b"\x1bD";
const REVERSE_INDEX: &[u8] = b"\x1bM";

#[test]
fn clipping_accounts_for_the_first_cell_offset_and_partial_last_row() {
    let mut t = screen(10, 5, 10, 20);
    t.feed(b"\x1b[1;2r");
    let offset = Put {
        cy: 7,
        ..Put::default()
    };
    put_image(&mut t, 7, 10, 27, offset);
    t.feed(INDEX);
    let lower = layers(&t)[0];
    assert_eq!(lower.src, [0., 13., 10., 14.]);
    assert_eq!(lower.dest, [0., 0., 10., 14.]);
    t.feed(b"\x1b[H");
    put_image(&mut t, 7, 10, 27, offset);
    t.feed(b"\x1b[H\x1bM");
    let upper = layers(&t)[0];
    assert_eq!(upper.src, [0., 0., 10., 13.]);
    assert_eq!(upper.dest, [0., 7., 10., 13.]);
}

#[test]
fn scrolling_clips_scaled_images_at_both_margins() {
    for (w, h, c, r, width) in [(1, 2, 0, 2, 20.), (20, 80, 1, 0, 10.), (10, 80, 1, 2, 10.)] {
        for reverse in [false, true] {
            let mut t = screen(10, 6, 10, 20);
            t.feed(b"\x1b[2;5r");
            t.feed(if reverse { b"\x1b[4;1H" } else { b"\x1b[2;1H" });
            let put = Put {
                c,
                r,
                cursor: 1,
                ..Put::default()
            };
            assert_eq!(put_image(&mut t, 7, w, h, put), "OK");
            let (scroll, y, source) = if reverse {
                t.feed(b"\x1b[2;1H");
                (REVERSE_INDEX, 4, [0., 0., 1., 0.5])
            } else {
                t.feed(b"\x1b[5;1H");
                (INDEX, 1, [0., 0.5, 1., 1.])
            };
            t.feed(scroll);
            let visible = layers(&t);
            assert_eq!(visible.len(), 1, "{w}x{h}, reverse={reverse}");
            let p = &visible[0];
            assert_eq!((p.y, p.rows), (y, 1));
            assert_near(src(&t, p), source);
            assert_near(p.dest, [0., 0., width, 20.]);
            t.feed(scroll);
            assert!(layers(&t).is_empty());
        }
    }
}

#[test]
fn scroll() {
    let mut t = screen(10, 5, 10, 20);
    put_image(&mut t, 0, 10, 20, Put::default());
    assert_eq!(layers(&t).len(), 1);
    for _ in 0..5 {
        t.feed(INDEX);
    }
    assert_eq!((layers(&t).len(), t.image_count()), (0, 1));
    // It stays while its line is within the scrollback's reach.
    for _ in 0..4 {
        t.feed(INDEX);
        assert_eq!((layers(&t).len(), t.image_count()), (0, 1));
    }
    t.feed(INDEX);
    assert_eq!(t.image_count(), 0);

    // Images outside the scroll region stay put.
    t.feed(b"\x1bc");
    put_image(&mut t, 1, CW, CH, Put::default());
    for _ in 0..4 {
        t.feed(INDEX);
    }
    put_image(&mut t, 2, CW, CH, Put::default());
    t.feed(b"\x1b[2;4r");
    assert_eq!(t.image_count(), 2);
    for _ in 0..10 {
        t.feed(INDEX);
        assert_eq!(t.image_count(), 2);
    }
    for _ in 0..5 {
        t.feed(REVERSE_INDEX);
    }
    // Index clips an image leaving the region at the top.
    let tall = Put {
        z: -1,
        ..Put::default()
    };
    put_image(&mut t, 0, CW, 2 * CH, tall);
    assert_eq!(t.image_count(), 3);
    assert_near(src(&t, &layers(&t)[0]), [0.0, 0.0, 1.0, 1.0]);
    t.feed(INDEX);
    t.feed(INDEX);
    assert_eq!(layers(&t).len(), 3);
    assert_near(src(&t, &layers(&t)[0]), [0.0, 0.5, 1.0, 1.0]);
    t.feed(INDEX);
    assert_eq!(t.image_count(), 2);
    // Reverse index clips one leaving at the bottom.
    for _ in 0..5 {
        t.feed(REVERSE_INDEX);
    }
    put_image(&mut t, 0, CW, 2 * CH, tall);
    assert_eq!(t.image_count(), 3);
    assert_near(src(&t, &layers(&t)[0]), [0.0, 0.0, 1.0, 1.0]);
    while t.cursor().y != 1 {
        t.feed(REVERSE_INDEX);
    }
    t.feed(REVERSE_INDEX);
    t.feed(REVERSE_INDEX);
    assert_near(src(&t, &layers(&t)[0]), [0.0, 0.0, 1.0, 0.5]);
    t.feed(REVERSE_INDEX);
    assert_eq!(t.image_count(), 2);
}

#[test]
fn reset() {
    let mut t = screen(10, 5, 10, 20);
    put_image(&mut t, 1, CW, CH, Put::default());
    assert_eq!(layers(&t).len(), 1);
    t.feed(b"\x1bc");
    assert_eq!(t.image_count(), 0);
    // Kitty's reset keeps the scrollback and the images in it; termy's RIS clears both.
    put_image(&mut t, 1, CW, CH, Put::default());
    for _ in 0..5 {
        t.feed(INDEX);
    }
    t.feed(b"\x1bc");
    assert_eq!(t.image_count(), 0);
}

#[test]
fn delete_variants() {
    let mut t = screen(10, 5, 10, 20);
    let at = |t: &mut Terminal, keys: &str| delete(t, keys);
    put_image_as(&mut t, "t", 1, CW, CH, Put::default());
    assert_eq!(t.image_count(), 1);
    at(&mut t, "d=I,i=1");
    assert_eq!(t.image_count(), 0);
    put_image_as(&mut t, "t", 2, CW, CH, Put::default());
    put_image_as(&mut t, "t", 3, CW, CH, Put::default());
    assert_eq!(t.image_count(), 2);
    at(&mut t, "d=R,x=2,y=3");
    assert_eq!(t.image_count(), 0);

    put_image(&mut t, 4, CW, CH, Put::default());
    send(&mut t, "a=d", b"");
    assert_eq!((t.image_count(), layers(&t).len()), (1, 0));
    at(&mut t, "d=A");
    assert_eq!(t.image_count(), 1);
    t.feed(b"\x1bc");
    assert_eq!(t.image_count(), 0);
    put_image(&mut t, 5, CW, CH, Put::default());
    at(&mut t, "d=A");
    assert_eq!(t.image_count(), 0);
    put_image(&mut t, 6, CW, CH, Put::default());
    at(&mut t, "d=I,i=6,p=7");
    assert_eq!(t.image_count(), 1);
    at(&mut t, "d=I,i=6");
    assert_eq!(t.image_count(), 0);
    let nine = Put {
        p: 9,
        ..Put::default()
    };
    put_image(&mut t, 7, CW, CH, nine);
    at(&mut t, "d=I,i=7,p=9");
    assert_eq!(t.image_count(), 0);

    t.feed(b"\x1bc");
    put_image(&mut t, 8, CW, CH, Put::default());
    put_image(&mut t, 9, CW, CH, Put::default());
    at(&mut t, "d=C");
    assert_eq!(t.image_count(), 2);
    t.feed(b"\x1b[1;1H");
    at(&mut t, "d=C");
    assert_eq!(t.image_count(), 1);
    at(&mut t, "d=P,x=2,y=1");
    assert_eq!(t.image_count(), 0);
    let z9 = Put {
        z: 9,
        ..Put::default()
    };
    put_image(&mut t, 10, CW, CH, z9);
    at(&mut t, "d=Z,z=9");
    assert_eq!(t.image_count(), 0);
    for id in 1..=3 {
        put_image(&mut t, id, CW, CH, Put::default());
    }
    at(&mut t, "d=R,y=2");
    assert_eq!(t.image_count(), 1);
    at(&mut t, "d=R,x=3,y=3");
    assert_eq!(t.image_count(), 0);

    // Put, delete the placements, put again; then delete for good.
    let id = 999_999;
    assert_eq!(put_image(&mut t, id, CW, CH, Put::default()), "OK");
    assert_eq!(put_ref(&mut t, id, Put::default()), ok("i=999999"));
    at(&mut t, "d=i,i=999999");
    assert_eq!(t.image_count(), 1);
    assert_eq!(put_ref(&mut t, id, Put::default()), ok("i=999999"));
    at(&mut t, "d=I,i=999999");
    let gone = put_ref(&mut t, id, Put::default());
    assert_eq!(gone, ("ENOENT".into(), "i=999999".into()));
    assert_eq!(t.image_count(), 0);

    // Lowercase deletes placements but keeps the data.
    t.feed(b"\x1bc");
    for id in [9_999_999, 10_000_000] {
        assert_eq!(put_image(&mut t, id, CW, CH, Put::default()), "OK");
        assert_eq!(put_ref(&mut t, id, Put::default()), ok(&format!("i={id}")));
    }
    at(&mut t, "d=i,i=9999999");
    assert_eq!(t.image_count(), 2);
    at(&mut t, "d=I,i=10000000");
    assert_eq!(t.image_count(), 1);
}
