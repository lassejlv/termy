//! test_animation_frame_loading: frame transmission, editing, gaps, the current frame, frame
//! deletion and composition.

use super::*;

/// Kitty's `expand`: rows of single-digit pixels, as RGB bytes.
fn expand(rows: &[&str]) -> Vec<u8> {
    rows.iter()
        .flat_map(|r| r.bytes().flat_map(|b| [b, b, b]))
        .collect()
}

/// The extra frames of image 1 as (gap, RGB bytes), with kitty's frame ids implied by order.
fn extra(k: &Kitty) -> Vec<(u32, Vec<u8>)> {
    k.image(1).frames[1..]
        .iter()
        .map(|f| (f.gap, rgb(&f.rgba)))
        .collect()
}

fn rgb(rgba: &[u8]) -> Vec<u8> {
    rgba.chunks(4)
        .flat_map(|p| {
            assert_eq!(p[3], 255);
            [p[0], p[1], p[2]]
        })
        .collect()
}

/// Kitty's `t`: a frame command that must succeed on image 1 with frame number `frame`.
fn t(k: &mut Kitty, over: &str, payload: &[u8], frame: u32) {
    let r = k.li(over, Some(payload)).unwrap();
    assert_eq!(
        (r.code.as_str(), r.id, r.frame),
        ("OK", 1, frame),
        "{}",
        r.msg
    );
}

#[test]
fn frame_clipping_metadata_and_placement_limits() {
    let mut k = Kitty::with_limit(cost(4, 3) + 4 * 3 * 4);
    assert_eq!(k.li("a=t", None).unwrap().code, "OK");
    let before = k.image(1).frames[0].rgba.clone();
    t(&mut k, "r=1,x=1000", &[b'2'; 36], 1);
    assert_eq!(k.image(1).frames[0].rgba, before);
    assert_eq!(
        k.li("", None).unwrap().code,
        "ENOSPC",
        "metadata counts too"
    );
    assert_eq!(k.reply("a=p,i=1,r=1000000000", &[]).unwrap().code, "EINVAL");
    assert!(k.g.placements[0].is_empty());
}

#[test]
fn frame_loading() {
    let mut k = Kitty::new();
    assert_eq!(k.li("", None).unwrap().code, "ENOENT");
    assert_eq!(k.li("a=t", None).unwrap().code, "OK");
    assert_eq!(k.used(), cost(4, 3));

    assert_eq!(k.li("z=77,m=1", Some(&[b'2'; 12])), None);
    assert_eq!(k.li("z=77,m=1", Some(&[b'2'; 12])), None);
    t(&mut k, "z=77", &[b'2'; 12], 2);
    assert_eq!(extra(&k), [(77, vec![b'2'; 36])]);
    t(&mut k, "r=2", &[b'3'; 36], 2);
    assert_eq!(extra(&k), [(77, vec![b'3'; 36])]);
    t(&mut k, "r=2,s=2,v=2", &[b'4'; 12], 2);
    assert_eq!(extra(&k), [(77, expand(&["4433", "4433", "3333"]))]);
    t(&mut k, "r=2,s=2,v=2,x=1,y=1", &[b'5'; 12], 2);
    assert_eq!(extra(&k), [(77, expand(&["4433", "4553", "3553"]))]);
    t(&mut k, "r=2", &[b'3'; 36], 2);
    assert_eq!(extra(&k), [(77, vec![b'3'; 36])]);

    // A new frame built on an earlier one.
    t(&mut k, "c=2,s=2,v=2,z=101", &[b'4'; 12], 3);
    let third = b"444444333333444444333333333333333333".to_vec();
    assert_eq!(extra(&k), [(77, vec![b'3'; 36]), (101, third.clone())]);

    // Gaps and the current frame.
    assert_eq!(k.image(1).frames[0].gap, 0);
    assert_eq!(k.li("a=a,r=1,z=13", None), None);
    assert_eq!(k.image(1).frames[0].gap, 13);
    assert_eq!(k.li("a=a,r=2,z=43", None), None);
    assert_eq!(extra(&k)[0].0, 43);
    assert_eq!(k.image(1).current, 0);
    assert_eq!(k.li("a=a,c=2", None), None);
    assert_eq!(k.image(1).current, 1);

    // Deleting frames.
    t(&mut k, "", &[b'5'; 36], 4);
    assert_eq!(
        extra(&k),
        [
            (43, vec![b'3'; 36]),
            (101, third.clone()),
            (40, vec![b'5'; 36])
        ]
    );
    assert_eq!(k.image(1).current, 1);
    assert_eq!(k.li("a=d,d=f,r=1", None), None);
    assert_eq!(k.image(1).current, 0);
    assert_eq!(rgb(&k.image(1).frames[0].rgba), [b'3'; 36]);
    assert_eq!(extra(&k), [(101, third), (40, vec![b'5'; 36])]);
    assert_eq!(k.li("a=a,c=3", None), None);
    assert_eq!(k.image(1).current, 2);
    assert_eq!(k.li("a=d,d=f,r=2", None), None);
    assert_eq!(k.image(1).current, 1);
    assert_eq!(rgb(&k.image(1).frames[0].rgba), [b'3'; 36]);
    assert_eq!(extra(&k), [(40, vec![b'5'; 36])]);
    assert_eq!(k.li("a=d,d=f", None), None);
    assert_eq!(k.image(1).current, 0);
    assert_eq!(rgb(k.image(1).pixels()), [b'5'; 36]);
    assert!(extra(&k).is_empty());
    assert_eq!(k.li("a=d,d=f", None), None);
    assert_eq!(rgb(k.image(1).pixels()), [b'5'; 36]);
    assert_eq!(k.count(), 1);
    assert_eq!(k.li("a=d,d=F", None), None);
    assert_eq!(k.count(), 0);
    assert_eq!(k.used(), 0);

    // Composition.
    assert_eq!(k.li("a=t", None).unwrap().code, "OK");
    assert_eq!(k.used(), cost(4, 3));
    t(&mut k, "", &[b'2'; 36], 2);
    t(&mut k, "", &[b'3'; 36], 3);
    assert_eq!(extra(&k), [(40, vec![b'2'; 36]), (40, vec![b'3'; 36])]);
    assert_eq!(k.li("a=c,i=11", None).unwrap().code, "ENOENT");
    assert_eq!(k.li("a=c,r=1,c=2", None).unwrap().code, "OK");
    let base = b"abcdefghijkl".repeat(3);
    assert_eq!(extra(&k), [(40, base.clone()), (40, vec![b'3'; 36])]);
    assert_eq!(
        k.li("a=c,r=2,c=3,w=1,h=2,x=1,y=1", None).unwrap().code,
        "OK"
    );
    let mut composed = vec![b'3'; 12];
    for _ in 0..2 {
        composed.extend(b"333abc");
        composed.extend([b'3'; 6]);
    }
    assert_eq!(extra(&k), [(40, base), (40, composed)]);
}
