//! Image entry points: placements, pixels, generation and animation, called as C would.

use std::ptr::{null, null_mut};

use termy::*;

fn feed(t: *mut TermyTerminal, s: &[u8]) {
    assert_eq!(
        unsafe { termy_terminal_feed(t, s.as_ptr(), s.len()) },
        TERMY_OK
    );
}

#[test]
fn regis_reports_require_a_trusted_host() {
    let t = termy_terminal_new(20, 3, 0);
    let mut buf = [0; 32];
    let mut len = 0;
    unsafe {
        for (enabled, expected) in [(false, b"".as_slice()), (true, b"[0,0]\r"), (false, b"")] {
            assert_eq!(termy_terminal_set_regis_reports(t, enabled), TERMY_OK);
            feed(t, b"\x1bc\x1bP0pR(P)\x1b\\");
            assert_eq!(
                termy_terminal_read_output(t, buf.as_mut_ptr(), buf.len(), &mut len),
                TERMY_OK
            );
            assert_eq!(&buf[..len], expected);
        }
        assert_eq!(
            termy_terminal_set_regis_reports(null_mut(), true),
            TERMY_ERR_NULL
        );
        termy_terminal_free(t);
    }
}

#[test]
fn placements_and_pixels() {
    let t = termy_terminal_new(10, 4, 100);
    assert_eq!(
        unsafe { termy_terminal_set_cell_pixel_size(t, 10, 20) },
        TERMY_OK
    );
    // A 20x40 RGBA image of one color, placed over 3 columns.
    let mut apc = b"\x1b_Ga=T,f=32,s=20,v=40,c=3,i=1,q=2;".to_vec();
    let pixels: Vec<u8> = [1u8, 2, 3, 255].repeat(800);
    apc.extend(b64(&pixels).bytes());
    apc.extend_from_slice(b"\x1b\\");
    feed(t, &apc);
    let mut out = [TermyPlacement::default(); 2];
    assert_eq!(unsafe { termy_image_placements(t, out.as_mut_ptr(), 0) }, 1);
    assert_eq!(
        out[0],
        TermyPlacement::default(),
        "nothing written past cap"
    );
    assert_eq!(unsafe { termy_image_placements(t, out.as_mut_ptr(), 2) }, 1);
    let p = out[0];
    assert_eq!((p.id, p.x, p.y, p.cols, p.rows), (1, 0, 0, 3, 3));
    assert_eq!(p.dest, [0.0, 0.0, 30.0, 60.0]);
    assert_eq!(p.src, [0.0, 0.0, 20.0, 40.0]);
    let mut img = TermyImage {
        id: 0,
        width: 0,
        height: 0,
        rgba: null(),
        len: 0,
        version: 0,
    };
    assert_eq!(unsafe { termy_image_get(t, p.image, &mut img) }, TERMY_OK);
    assert_eq!(
        (img.id, img.width, img.height, img.len),
        (p.image, 20, 40, 3200)
    );
    let rgba = unsafe { std::slice::from_raw_parts(img.rgba, img.len) };
    assert_eq!(rgba, pixels);
    assert_eq!(unsafe { termy_image_count(t) }, 1);
    assert_ne!(unsafe { termy_image_generation(t) }, 0);
    unsafe { termy_terminal_free(t) };
}

#[test]
fn null_and_missing_are_reported() {
    let t = termy_terminal_new(10, 4, 100);
    let mut img = TermyImage {
        id: 0,
        width: 0,
        height: 0,
        rgba: null(),
        len: 0,
        version: 0,
    };
    let mut wake = 0;
    unsafe {
        assert_eq!(termy_image_placements(null(), null_mut(), 0), 0);
        assert_eq!(
            termy_image_placements(t, null_mut(), 4),
            0,
            "null with a capacity"
        );
        assert_eq!(termy_image_get(null(), 1, &mut img), TERMY_ERR_NULL);
        assert_eq!(termy_image_get(t, 1, &mut img), TERMY_ERR_NOT_FOUND);
        assert_eq!(termy_image_count(null()), 0);
        assert_eq!(termy_image_generation(null()), 0);
        assert!(!termy_image_animate(null_mut(), 0, &mut wake));
        assert!(!termy_image_animate(t, 0, &mut wake));
        termy_terminal_free(t);
    }
}

fn b64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let n = chunk.iter().fold(0u32, |n, &b| n << 8 | b as u32) << (8 * (3 - chunk.len()));
        for i in 0..4 {
            out.push(if i <= chunk.len() {
                A[(n >> (18 - 6 * i)) as usize & 63] as char
            } else {
                '='
            });
        }
    }
    out
}

#[test]
fn downloads_arrive_as_events() {
    let t = termy_terminal_new(10, 4, 100);
    // name=a.txt (base64 YS50eHQ=), contents "hi" (aGk=), not inline.
    feed(t, b"\x1b]1337;File=name=YS50eHQ=;size=2:aGk=\x07");
    let mut ev = TermyEvent {
        kind: 0,
        selection: 0,
        cols: 0,
        rows: 0,
        data: null(),
        len: 0,
    };
    assert!(unsafe { termy_terminal_next_event(t, &mut ev) });
    assert_eq!(ev.kind, TERMY_EVENT_FILE_DOWNLOAD);
    let data = unsafe { std::slice::from_raw_parts(ev.data, ev.len) };
    assert_eq!(data, b"a.txt\0hi");
    assert_eq!(unsafe { termy_image_count(t) }, 0);
    unsafe { termy_terminal_free(t) };
}
