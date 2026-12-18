//! Program status entry points, called the way C would call them.

use std::ptr::null;

use termy::*;

fn feed(t: *mut TermyTerminal, s: &[u8]) {
    assert_eq!(
        unsafe { termy_terminal_feed(t, s.as_ptr(), s.len()) },
        TERMY_OK
    );
}

fn text(p: *const std::ffi::c_char, len: usize) -> Option<String> {
    (!p.is_null()).then(|| {
        String::from_utf8(unsafe { std::slice::from_raw_parts(p.cast::<u8>(), len) }.to_vec())
            .unwrap()
    })
}

#[test]
fn records_and_their_event() {
    let t = termy_terminal_new(20, 3, 100);
    unsafe {
        feed(
            t,
            b"\x1b]7501;state=working:app=deploy:progress=7:msg=RGVwbG95aW5n\x1b\\",
        );
        feed(
            t,
            b"\x1b]7501;state=blocked:kind=auth:id=eu/west:title=RVU=\x1b\\",
        );
        let mut ev = std::mem::zeroed::<TermyEvent>();
        assert!(termy_terminal_next_event(t, &mut ev));
        assert_eq!(ev.kind, TERMY_EVENT_PROGRAM_STATUS);
        assert_eq!(termy_terminal_status_count(t), 2);
        let mut r = std::mem::zeroed::<TermyStatusRecord>();
        assert_eq!(termy_terminal_status_record(t, 0, &mut r), TERMY_OK);
        assert_eq!(text(r.id, r.id_len).as_deref(), Some(""));
        assert_eq!(
            (r.state, r.kind, r.progress),
            (TERMY_STATUS_WORKING, TERMY_BLOCKED_NONE, 7)
        );
        assert_eq!(text(r.app, r.app_len).as_deref(), Some("deploy"));
        assert_eq!(text(r.msg, r.msg_len).as_deref(), Some("Deploying"));
        assert_eq!(text(r.title, r.title_len), None);
        assert_eq!(termy_terminal_status_record(t, 1, &mut r), TERMY_OK);
        assert_eq!(text(r.id, r.id_len).as_deref(), Some("eu/west"));
        assert_eq!(
            (r.state, r.kind, r.progress),
            (TERMY_STATUS_BLOCKED, TERMY_BLOCKED_AUTH, -1)
        );
        assert_eq!(
            text(r.app, r.app_len).as_deref(),
            Some("deploy"),
            "inherited"
        );
        assert_eq!(text(r.title, r.title_len).as_deref(), Some("EU"));
        assert_eq!(
            termy_terminal_status_record(t, 2, &mut r),
            TERMY_ERR_NOT_FOUND
        );

        assert_eq!(termy_terminal_program_exited(t), TERMY_OK);
        assert_eq!(termy_terminal_status_count(t), 0);

        assert_eq!(termy_terminal_status_count(null()), 0);
        assert_eq!(
            termy_terminal_status_record(null(), 0, &mut r),
            TERMY_ERR_NULL
        );
        assert_eq!(
            termy_terminal_status_record(t, 0, std::ptr::null_mut()),
            TERMY_ERR_NOT_FOUND
        );
        assert_eq!(
            termy_terminal_program_exited(std::ptr::null_mut()),
            TERMY_ERR_NULL
        );
        termy_terminal_free(t);
    }
}

#[test]
fn progress_and_its_event() {
    let t = termy_terminal_new(20, 3, 100);
    unsafe {
        feed(t, b"\x1b]9;4;1;42\x1b\\");
        let mut ev = std::mem::zeroed::<TermyEvent>();
        assert!(termy_terminal_next_event(t, &mut ev));
        assert_eq!(ev.kind, TERMY_EVENT_PROGRESS);
        let (mut state, mut value) = (0, 0);
        assert_eq!(termy_terminal_progress(t, &mut state, &mut value), TERMY_OK);
        assert_eq!((state, value), (TERMY_PROGRESS_NORMAL, 42));
        feed(t, b"\x1b]9;4;3\x07");
        assert_eq!(termy_terminal_progress(t, &mut state, &mut value), TERMY_OK);
        assert_eq!((state, value), (TERMY_PROGRESS_INDETERMINATE, 42));
        assert_eq!(
            termy_terminal_progress(null(), &mut state, &mut value),
            TERMY_ERR_NULL
        );
        assert_eq!(
            termy_terminal_progress(t, std::ptr::null_mut(), &mut value),
            TERMY_ERR_NULL
        );
        termy_terminal_free(t);
    }
}

#[test]
fn pointer_shape_and_its_event() {
    let t = termy_terminal_new(20, 3, 100);
    unsafe {
        let (mut name, mut len) = (null(), 9);
        assert_eq!(
            termy_terminal_pointer_shape(t, &mut name, &mut len),
            TERMY_OK
        );
        assert_eq!((name.is_null(), len), (true, 0));
        feed(t, b"\x1b]22;>wait\x1b\\");
        let mut ev = std::mem::zeroed::<TermyEvent>();
        assert!(termy_terminal_next_event(t, &mut ev));
        assert_eq!(ev.kind, TERMY_EVENT_POINTER_SHAPE);
        assert_eq!(std::slice::from_raw_parts(ev.data, ev.len), b"wait");
        assert_eq!(
            termy_terminal_pointer_shape(t, &mut name, &mut len),
            TERMY_OK
        );
        assert_eq!(text(name, len).as_deref(), Some("wait"));
        assert_eq!(
            termy_terminal_pointer_shape(null(), &mut name, &mut len),
            TERMY_ERR_NULL
        );
        termy_terminal_free(t);
    }
}

fn s(v: TermyStr) -> Option<String> {
    text(v.ptr, v.len)
}

#[test]
fn desktop_notifications() {
    let t = termy_terminal_new(20, 3, 100);
    unsafe {
        feed(t, b"\x1b]99;i=n:d=0:u=2:t=ZW1haWw=:t=aW0=;Mail\x1b\\");
        feed(t, b"\x1b]99;i=n:p=buttons;Open\xe2\x80\xa8Later\x1b\\");
        let mut ev = std::mem::zeroed::<TermyEvent>();
        let mut n = std::mem::zeroed::<TermyDesktopNotification>();
        assert_eq!(
            termy_terminal_event_notification(t, &mut n),
            TERMY_ERR_NOT_FOUND
        );
        assert!(termy_terminal_next_event(t, &mut ev));
        assert_eq!(ev.kind, TERMY_EVENT_DESKTOP_NOTIFICATION);
        assert_eq!(std::slice::from_raw_parts(ev.data, ev.len), b"Mail");
        assert_eq!(termy_terminal_event_notification(t, &mut n), TERMY_OK);
        assert_eq!(s(n.id).as_deref(), Some("n"));
        assert_eq!(s(n.types).as_deref(), Some("email\nim"));
        assert_eq!(s(n.buttons).as_deref(), Some("Open\nLater"));
        assert_eq!((s(n.app_name), s(n.body).as_deref()), (None, Some("")));
        assert_eq!(
            (n.urgency, n.occasion, n.expires_ms),
            (TERMY_URGENCY_CRITICAL, TERMY_OCCASION_ALWAYS, -1)
        );
        assert!(n.focus && !n.report);

        feed(t, b"\x1b]99;i=n:p=close;\x1b\\\x1b]99;i=q:p=alive;\x1b\\");
        assert!(termy_terminal_next_event(t, &mut ev));
        assert_eq!(
            (ev.kind, std::slice::from_raw_parts(ev.data, ev.len)),
            (TERMY_EVENT_CLOSE_NOTIFICATION, &b"n"[..])
        );
        assert_eq!(
            termy_terminal_event_notification(t, &mut n),
            TERMY_ERR_NOT_FOUND
        );
        assert!(termy_terminal_next_event(t, &mut ev));
        assert_eq!(ev.kind, TERMY_EVENT_NOTIFICATIONS_ALIVE);
        let alive = "n,m";
        assert_eq!(
            termy_terminal_answer_notifications_alive(
                t,
                c"q".as_ptr(),
                1,
                alive.as_ptr().cast(),
                alive.len()
            ),
            TERMY_OK
        );
        assert_eq!(
            termy_terminal_notification_activated(t, c"n".as_ptr(), 1, 2),
            TERMY_OK
        );
        assert_eq!(
            termy_terminal_notification_closed(t, c"n".as_ptr(), 1, false),
            TERMY_OK
        );
        let (mut buf, mut len) = ([0u8; 128], 0);
        assert_eq!(
            termy_terminal_read_output(t, buf.as_mut_ptr(), buf.len(), &mut len),
            TERMY_OK
        );
        assert_eq!(
            std::str::from_utf8(&buf[..len]).unwrap(),
            "\x1b]99;i=q:p=alive;n,m\x1b\\\x1b]99;i=n;2\x1b\\\x1b]99;i=n:p=close;\x1b\\"
        );
        assert_eq!(
            termy_terminal_notification_activated(std::ptr::null_mut(), c"n".as_ptr(), 1, -1),
            TERMY_ERR_NULL
        );
        termy_terminal_free(t);
    }
}

#[test]
fn kitty_clipboard_protocol() {
    let t = termy_terminal_new(20, 3, 0);
    let st = |s: &'static str| TermyStr {
        ptr: s.as_ptr().cast(),
        len: s.len(),
    };
    unsafe {
        // text/plain = dGV4dC9wbGFpbg==, hi = aGk=
        feed(t, b"\x1b]5522;type=write\x1b\\\x1b]5522;type=wdata:mime=dGV4dC9wbGFpbg==;aGk=\x1b\\\x1b]5522;type=wdata\x1b\\");
        let mut ev = std::mem::zeroed::<TermyEvent>();
        assert!(termy_terminal_next_event(t, &mut ev));
        assert_eq!(ev.kind, TERMY_EVENT_CLIPBOARD_WRITE);
        let mut w = std::mem::zeroed::<TermyClipboardWrite>();
        assert_eq!(termy_terminal_take_clipboard_write(t, &mut w), TERMY_OK);
        assert_eq!(
            (w.location, w.item_count, w.alias_count),
            (TERMY_CLIPBOARD_LOCATION_CLIPBOARD, 1, 0)
        );
        let mut item = std::mem::zeroed::<TermyClipboardItem>();
        assert_eq!(
            termy_terminal_clipboard_write_item(t, 0, &mut item),
            TERMY_OK
        );
        assert_eq!(s(item.mime).as_deref(), Some("text/plain"));
        assert_eq!(std::slice::from_raw_parts(item.data, item.len), b"hi");
        assert_eq!(
            termy_terminal_clipboard_write_item(t, 1, &mut item),
            TERMY_ERR_NOT_FOUND
        );

        feed(t, b"\x1b]5522;type=read;dGV4dC9wbGFpbg==\x1b\\");
        let mut read = std::mem::zeroed::<TermyClipboardMimeRead>();
        assert_eq!(
            termy_terminal_pending_clipboard_mime_read(t, &mut read),
            TERMY_OK
        );
        assert!(!read.list_types && !read.ask);
        let borrowed = read.mimes.ptr;
        assert_eq!(
            termy_terminal_pending_clipboard_mime_read(t, &mut read),
            TERMY_OK
        );
        assert_eq!(borrowed, read.mimes.ptr);
        assert_eq!(s(read.mimes).as_deref(), Some("text/plain"));
        let data = TermyClipboardItem {
            mime: st("text/plain"),
            data: b"yo".as_ptr(),
            len: 2,
        };
        assert!(termy_terminal_answer_clipboard_data(t, &data, 1));
        assert!(!termy_terminal_refuse_clipboard_mime_read(
            t,
            TERMY_CLIPBOARD_DENIED
        ));

        feed(t, b"\x1b[?5522h");
        let types = [st("text/plain")];
        assert!(termy_terminal_paste_event(
            t,
            TERMY_CLIPBOARD_LOCATION_PRIMARY,
            types.as_ptr(),
            1
        ));
        let (mut buf, mut len) = ([0u8; 512], 0);
        assert_eq!(
            termy_terminal_read_output(t, buf.as_mut_ptr(), buf.len(), &mut len),
            TERMY_OK
        );
        let out = std::str::from_utf8(&buf[..len]).unwrap();
        assert!(out.starts_with(
            "\x1b]5522;type=write:status=DONE\x1b\\\x1b]5522;type=read:status=OK\x1b\\"
        ));
        assert!(
            out.contains("status=DATA:mime=dGV4dC9wbGFpbg==;eW8=")
                && out.contains(":loc=primary:pw=")
        );
        termy_terminal_free(t);
    }
}

#[test]
fn pointer_hiding_and_bell_volume() {
    let t = termy_terminal_new(20, 3, 100);
    unsafe {
        assert_eq!(
            termy_terminal_pointer_hide(t),
            TERMY_POINTER_HIDE_UNLESS_TRACKING
        );
        assert_eq!(termy_terminal_bell_volume(t), 8);
        feed(t, b"\x1b[>0p\x1b[3 t");
        assert_eq!(termy_terminal_pointer_hide(t), TERMY_POINTER_HIDE_NEVER);
        assert_eq!(termy_terminal_bell_volume(t), 3);
        feed(t, b"\x1b[>3p");
        assert_eq!(
            termy_terminal_pointer_hide(t),
            TERMY_POINTER_HIDE_EVEN_OUTSIDE
        );
        assert_eq!(
            termy_terminal_pointer_hide(null()),
            TERMY_POINTER_HIDE_UNLESS_TRACKING
        );
        assert_eq!(termy_terminal_bell_volume(null()), 8);
        termy_terminal_free(t);
    }
}
