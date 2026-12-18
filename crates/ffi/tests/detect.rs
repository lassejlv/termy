//! Link detection entry points, called the way C would call them.

use std::ptr::{null, null_mut};

use termy::*;

const BOTH: u32 = TERMY_DETECT_URLS | TERMY_DETECT_PATHS;

fn feed(t: *mut TermyTerminal, s: &str) {
    assert_eq!(
        unsafe { termy_terminal_feed(t, s.as_ptr(), s.len()) },
        TERMY_OK
    );
}

#[test]
fn a_path_under_the_pointer_comes_with_where_it_may_be() {
    let t = termy_terminal_new(40, 3, 100);
    let (mut ptr, mut len) = (null(), 1);
    assert_eq!(
        unsafe { termy_terminal_cwd(t, &mut ptr, &mut len) },
        TERMY_OK
    );
    assert!(ptr.is_null() && len == 0);
    feed(
        t,
        "\x1b]7;file://h/home/me/p\x07a/src/x.rs:3:7 | https://e.example",
    );
    assert_eq!(
        unsafe { termy_terminal_cwd(t, &mut ptr, &mut len) },
        TERMY_OK
    );
    let cwd = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len) };
    assert_eq!(cwd, b"/home/me/p");

    let top = unsafe { termy_terminal_viewport_line(t, 0) };
    let mut d = TermyDetected::default();
    let mut buf = [0u8; 128];
    assert_eq!(
        unsafe {
            termy_detect_at(
                t,
                top,
                4,
                BOTH,
                &mut d,
                buf.as_mut_ptr(),
                buf.len(),
                &mut len,
            )
        },
        TERMY_OK
    );
    assert_eq!(d.kind, TERMY_DETECTED_PATH);
    assert_eq!((d.start.col, d.end.col, d.line, d.column), (0, 13, 3, 7));
    assert_eq!(
        &buf[..len],
        b"a/src/x.rs\0/home/me/p/a/src/x.rs\0/home/me/p/src/x.rs\0"
    );
    // Too small: the length, and the detection anyway.
    let mut small = TermyDetected::default();
    assert_eq!(
        unsafe { termy_detect_at(t, top, 4, BOTH, &mut small, null_mut(), 0, &mut len) },
        TERMY_ERR_BUFFER_TOO_SMALL
    );
    assert_eq!((small, len), (d, 53));

    assert_eq!(
        unsafe {
            termy_detect_at(
                t,
                top,
                20,
                BOTH,
                &mut d,
                buf.as_mut_ptr(),
                buf.len(),
                &mut len,
            )
        },
        TERMY_OK
    );
    assert_eq!(d.kind, TERMY_DETECTED_URL);
    assert_eq!(&buf[..len], b"https://e.example\0");
    assert_eq!(
        unsafe {
            termy_detect_at(
                t,
                top,
                20,
                TERMY_DETECT_PATHS,
                &mut d,
                buf.as_mut_ptr(),
                128,
                &mut len,
            )
        },
        TERMY_ERR_NOT_FOUND
    );
    assert_eq!(
        unsafe { termy_detect_at(t, top, 0, 0x04, &mut d, buf.as_mut_ptr(), 128, &mut len) },
        TERMY_ERR_INVALID
    );
    unsafe { termy_terminal_free(t) };
}

#[test]
fn the_viewport_fills_what_fits() {
    let t = termy_terminal_new(30, 3, 100);
    feed(t, "README.md\r\nhttps://a.example\r\nsrc/lib.rs");
    let mut out = [TermyDetected::default(); 2];
    let mut count = 0;
    assert_eq!(
        unsafe { termy_detect_viewport(t, BOTH, out.as_mut_ptr(), 2, &mut count) },
        TERMY_ERR_BUFFER_TOO_SMALL
    );
    assert_eq!(count, 3);
    assert_eq!(
        [out[0].kind, out[1].kind],
        [TERMY_DETECTED_PATH, TERMY_DETECTED_URL]
    );
    assert_eq!(
        unsafe { termy_detect_viewport(t, TERMY_DETECT_URLS, out.as_mut_ptr(), 2, &mut count) },
        TERMY_OK
    );
    assert_eq!((count, out[0].start.col, out[0].end.col), (1, 0, 16));
    assert_eq!(
        unsafe { termy_detect_viewport(t, BOTH, null_mut(), 0, &mut count) },
        TERMY_ERR_BUFFER_TOO_SMALL
    );
    assert_eq!(count, 3);
    unsafe { termy_terminal_free(t) };
}
