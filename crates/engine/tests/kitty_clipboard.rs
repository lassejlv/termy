//! kitty's clipboard protocol, OSC 5522, and paste events (DEC mode 5522).

mod common;

use common::*;
use termy_engine::{
    ClipboardCredential, ClipboardError, ClipboardLocation, ClipboardPolicy, ClipboardRead,
    ClipboardWrite, Event, Terminal, TerminalOptions,
};

fn b64(s: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in s.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= c.len() {
                A[(n >> (18 - 6 * i) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    out
}

fn osc(meta: &str, payload: &str) -> String {
    format!("\x1b]5522;{meta};{payload}\x1b\\")
}

fn with_read(read: ClipboardRead) -> Terminal {
    Terminal::new(TerminalOptions {
        cols: 20,
        rows: 4,
        clipboard: ClipboardPolicy { read, write: true },
        ..Default::default()
    })
}

#[test]
fn writes_of_several_types_in_chunks() {
    let mut t = term(20, 4);
    let png = b64(b"\x89PNG....");
    let (a, b) = png.split_at(5);
    t.feed(osc("type=write:id=mux 1!", "").as_bytes());
    t.feed(
        osc(
            &format!("type=wdata:mime={}", b64(b"text/plain")),
            &b64(b"hello"),
        )
        .as_bytes(),
    );
    t.feed(osc(&format!("type=wdata:mime={}", b64(b"image/png")), a).as_bytes());
    t.feed(osc(&format!("type=wdata:mime={}", b64(b"image/png")), b).as_bytes());
    t.feed(
        osc(
            &format!("type=walias:mime={}", b64(b"text/plain")),
            &b64(b"UTF8_STRING text/x-x"),
        )
        .as_bytes(),
    );
    t.feed(b"\x1b]5522;type=wdata\x1b\\");
    assert_eq!(
        reply(&mut t),
        "\x1b]5522;type=write:status=DONE:id=mux1\x1b\\",
        "ids are sanitized"
    );
    assert!(t.drain_events().any(|e| e == Event::ClipboardWrite));
    assert_eq!(
        t.take_clipboard_write(),
        Some(ClipboardWrite {
            location: ClipboardLocation::Clipboard,
            items: vec![
                ("text/plain".into(), b"hello".to_vec()),
                ("image/png".into(), b"\x89PNG....".to_vec()),
            ],
            aliases: vec![(
                "text/plain".into(),
                vec!["UTF8_STRING".into(), "text/x-x".into()]
            )],
            credential: None,
        })
    );
    assert_eq!(t.take_clipboard_write(), None);
}

#[test]
fn bad_writes_are_refused() {
    let mut t = term(20, 4);
    let wdata = format!("type=wdata:mime={}", b64(b"text/plain"));
    // Not padded as a whole.
    t.feed(osc("type=write", "").as_bytes());
    t.feed(osc(&wdata, "aGk").as_bytes());
    t.feed(b"\x1b]5522;type=wdata\x1b\\");
    assert_eq!(reply(&mut t), "\x1b]5522;type=write:status=EINVAL\x1b\\");
    // Whitespace is not base64; later packets of the request are ignored.
    t.feed(osc("type=write", "").as_bytes());
    t.feed(osc(&wdata, "aGk h").as_bytes());
    t.feed(osc(&wdata, "aGk=").as_bytes());
    t.feed(b"\x1b]5522;type=wdata\x1b\\");
    assert_eq!(reply(&mut t), "\x1b]5522;type=write:status=EINVAL\x1b\\");
    // Data without a type.
    t.feed(osc("type=write", "").as_bytes());
    t.feed(osc("type=wdata", "aGk=").as_bytes());
    assert_eq!(reply(&mut t), "\x1b]5522;type=write:status=EINVAL\x1b\\");
    // A new write replaces an unfinished one without a word.
    t.feed(osc("type=write", "").as_bytes());
    t.feed(osc(&wdata, &b64(b"old")).as_bytes());
    t.feed(osc("type=write:loc=primary", "").as_bytes());
    t.feed(osc(&wdata, &b64(b"new")).as_bytes());
    t.feed(b"\x1b]5522;type=wdata\x1b\\");
    assert_eq!(reply(&mut t), "\x1b]5522;type=write:status=DONE\x1b\\");
    let w = t.take_clipboard_write().unwrap();
    assert_eq!(
        (w.location, w.items),
        (
            ClipboardLocation::Primary,
            vec![("text/plain".into(), b"new".to_vec())]
        )
    );
    // The policy.
    t.set_clipboard_policy(ClipboardPolicy {
        read: ClipboardRead::Ask,
        write: false,
    });
    t.feed(osc("type=write", "").as_bytes());
    t.feed(osc(&wdata, &b64(b"x")).as_bytes());
    t.feed(b"\x1b]5522;type=wdata\x1b\\");
    assert_eq!(reply(&mut t), "\x1b]5522;type=write:status=EPERM\x1b\\");
    assert_eq!(t.take_clipboard_write(), None);
}

#[test]
fn reads_and_their_answers() {
    let mut t = with_read(ClipboardRead::Ask);
    t.feed(osc("type=read:id=a", &b64(b".")).as_bytes());
    let read = t.pending_clipboard_mime_read().unwrap().clone();
    assert_eq!(
        (read.mimes, read.ask),
        (None, false),
        "listing types needs no permission"
    );
    assert!(
        !t.answer_clipboard_data(&[("x", b"y")]),
        "a listing wants types"
    );
    assert!(t.answer_clipboard_types(&["text/plain", "image/png"]));
    assert_eq!(
        reply(&mut t),
        format!(
            "\x1b]5522;type=read:status=OK:id=a\x1b\\\x1b]5522;type=read:status=DATA:mime=Lg==:id=a;{}\x1b\\\x1b]5522;type=read:status=DONE:id=a\x1b\\",
            b64(b"text/plain image/png")
        )
    );

    let pw = format!("pw={}:name={}", b64(b"secret"), b64(b"vim"));
    t.feed(
        osc(
            &format!("type=read:loc=primary:{pw}"),
            &b64(b"text/plain image/png"),
        )
        .as_bytes(),
    );
    let read = t.pending_clipboard_mime_read().unwrap().clone();
    assert_eq!(read.location, ClipboardLocation::Primary);
    assert_eq!(
        read.mimes,
        Some(vec!["text/plain".into(), "image/png".into()])
    );
    assert_eq!(
        read.credential,
        Some(ClipboardCredential {
            password: "secret".into(),
            name: "vim".into()
        })
    );
    assert!(read.ask);
    let big = vec![7u8; 5000];
    assert!(t.answer_clipboard_data(&[("image/png", &big)]));
    let out = reply(&mut t);
    let mime = b64(b"image/png");
    assert_eq!(
        out.matches(&format!("status=DATA:mime={mime};")).count(),
        2,
        "4096-byte chunks"
    );
    assert!(out.contains(&b64(&big[..4096])) && out.ends_with("type=read:status=DONE\x1b\\"));

    t.feed(osc("type=read", &b64(b"text/plain")).as_bytes());
    assert!(t.refuse_clipboard_mime_read(ClipboardError::Unavailable));
    assert_eq!(reply(&mut t), "\x1b]5522;type=read:status=ENOSYS\x1b\\");
    t.feed(osc("type=read", &b64(b"text/plain")).as_bytes());
    assert!(t.answer_clipboard_data(&[]));
    assert_eq!(
        reply(&mut t),
        "\x1b]5522;type=read:status=ENOSYS\x1b\\",
        "none of the types"
    );

    // A newer read replaces a waiting one, which hears EBUSY.
    t.feed(osc("type=read:id=1", &b64(b"text/plain")).as_bytes());
    t.feed(osc("type=read:id=2", &b64(b"text/html")).as_bytes());
    assert_eq!(reply(&mut t), "\x1b]5522;type=read:status=EBUSY:id=1\x1b\\");

    let mut t = with_read(ClipboardRead::Deny);
    t.feed(osc("type=read", &b64(b"text/plain")).as_bytes());
    assert_eq!(reply(&mut t), "\x1b]5522;type=read:status=EPERM\x1b\\");
    assert!(t.pending_clipboard_mime_read().is_none());
    t.feed(osc("type=read", "dGV4dC9wbGFpbg").as_bytes());
    assert_eq!(reply(&mut t), "", "unpadded: ignored");
}

#[test]
fn paste_events() {
    let mut t = with_read(ClipboardRead::Ask);
    assert!(
        !t.paste_event(ClipboardLocation::Clipboard, &["text/plain"]),
        "mode off: paste as usual"
    );
    t.feed(b"\x1b[?5522$p\x1b[?5522h\x1b[?5522$p");
    assert_eq!(reply(&mut t), "\x1b[?5522;2$y\x1b[?5522;1$y");
    assert!(t.input_modes().paste_events);
    assert!(t.paste_event(ClipboardLocation::Primary, &["text/plain", "text/html"]));
    let out = reply(&mut t);
    let pw = out
        .split(":pw=")
        .nth(1)
        .and_then(|s| s.split(['\x1b', ';', ':']).next())
        .unwrap()
        .to_owned();
    assert_eq!(
        out,
        format!(
            "\x1b]5522;type=read:status=OK:loc=primary:pw={pw}\x1b\\\x1b]5522;type=read:status=DATA:mime=Lg==:pw={pw};{}\x1b\\\x1b]5522;type=read:status=DONE:pw={pw}\x1b\\",
            b64(b"text/plain text/html")
        )
    );
    let name = b64(b"Paste event");
    // The password is for the primary selection only, and for one read.
    t.feed(
        osc(
            &format!("type=read:pw={pw}:name={name}"),
            &b64(b"text/plain"),
        )
        .as_bytes(),
    );
    assert!(t.pending_clipboard_mime_read().unwrap().ask);
    t.feed(
        osc(
            &format!("type=read:loc=primary:pw={pw}"),
            &b64(b"text/plain"),
        )
        .as_bytes(),
    );
    assert!(
        t.pending_clipboard_mime_read().unwrap().ask,
        "a password needs its name"
    );
    t.feed(
        osc(
            &format!("type=read:loc=primary:pw={pw}:name={name}"),
            &b64(b"text/plain"),
        )
        .as_bytes(),
    );
    assert!(!t.pending_clipboard_mime_read().unwrap().ask, "vouched for");
    t.feed(
        osc(
            &format!("type=read:loc=primary:pw={pw}:name={name}"),
            &b64(b"text/plain"),
        )
        .as_bytes(),
    );
    assert!(t.pending_clipboard_mime_read().unwrap().ask, "used up");

    assert!(t.paste_event(ClipboardLocation::Primary, &["text/plain"]));
    let other = reply(&mut t);
    assert!(!other.contains(&pw), "a new password each time");
}
