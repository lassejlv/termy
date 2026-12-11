//! kitty's OSC 99 desktop notifications.

mod common;

use common::*;
use termy_engine::{DesktopNotification, Event, Occasion, Terminal, Urgency};

fn osc99(t: &mut Terminal, meta: &str, payload: &str) {
    t.feed(format!("\x1b]99;{meta};{payload}\x1b\\").as_bytes());
}

fn notifications(t: &mut Terminal) -> Vec<DesktopNotification> {
    t.drain_events()
        .filter_map(|e| match e {
            Event::DesktopNotification(n) => Some(*n),
            _ => None,
        })
        .collect()
}

#[test]
fn replay_kitten_notify_0_41_1() {
    let capture = b"\x1b]99;i=build:d=0:f=a2l0dGVuLW5vdGlmeQ==:u=2:w=5000;\x1b\\\
        \x1b]99;i=build:d=0:e=1;QnVpbGQgZmluaXNoZWQ=\x1b\\\
        \x1b]99;i=build:d=0:e=1:p=body;RXhpdCBzdGF0dXMgMQ==\x1b\\\
        \x1b]99;i=build;\x1b\\";
    for chunk in [1, 13, capture.len()] {
        let mut t = term(20, 3);
        for bytes in capture.chunks(chunk) {
            t.feed(bytes);
        }
        let records = notifications(&mut t);
        assert_eq!(records.len(), 1);
        let n = &records[0];
        assert_eq!(n.id.as_deref(), Some("build"));
        assert_eq!(n.app_name.as_deref(), Some("kitten-notify"));
        assert_eq!(n.title, "Build finished");
        assert_eq!(n.body, "Exit status 1");
        assert_eq!((n.urgency, n.expires_ms), (Urgency::Critical, Some(5000)));
    }
}

#[test]
fn simple_and_chunked_notifications() {
    let mut t = term(20, 3);
    osc99(&mut t, "", "Hello world");
    let n = notifications(&mut t);
    assert_eq!(n.len(), 1);
    assert_eq!(
        (n[0].id.as_deref(), n[0].title.as_str(), n[0].body.as_str()),
        (None, "Hello world", "")
    );
    assert!(n[0].focus && !n[0].report && n[0].urgency == Urgency::Normal);

    // The spec's title-then-body example, then chunks concatenated before display.
    osc99(&mut t, "i=1:d=0", "Hello world");
    assert!(notifications(&mut t).is_empty(), "d=0 holds it");
    osc99(&mut t, "i=1:p=body", "This is cool");
    let n = notifications(&mut t);
    assert_eq!(
        (n[0].id.as_deref(), n[0].title.as_str(), n[0].body.as_str()),
        (Some("1"), "Hello world", "This is cool")
    );
    osc99(&mut t, "i=x:d=0:e=1", "SGVs");
    osc99(&mut t, "i=x:d=0:e=1", "bG8=");
    osc99(
        &mut t,
        "i=x:p=body:e=1:u=2:o=unfocused:w=5000:a=report,-focus:c=1",
        "Qm9keQ",
    );
    let n = &notifications(&mut t)[0];
    assert_eq!((n.title.as_str(), n.body.as_str()), ("Hello", "Body"));
    assert_eq!(
        (n.urgency, n.occasion, n.expires_ms),
        (Urgency::Critical, Occasion::Unfocused, Some(5000))
    );
    assert!(n.report && !n.focus && n.report_close);

    // No title: the body is the title; neither: nothing.
    osc99(&mut t, "p=body", "only a body");
    assert_eq!(notifications(&mut t)[0].title, "only a body");
    osc99(&mut t, "p=body", "");
    assert!(notifications(&mut t).is_empty());
}

#[test]
fn metadata_lists_and_unsafe_text() {
    let mut t = term(20, 3);
    // f, t (twice), n, s are base64; g and i are identifiers with bad characters removed.
    osc99(
        &mut t,
        "i=id!1:f=a2l0dHk=:t=ZW1haWw=:t=aW0=:n=ZXJyb3I=:s=c2lsZW50:g=icon-9",
        "T",
    );
    let events: Vec<Event> = t.drain_events().collect();
    let Some(Event::DesktopNotification(n)) = events.last() else {
        panic!("{events:?}");
    };
    assert_eq!(n.id.as_deref(), Some("id1"));
    assert_eq!(n.app_name.as_deref(), Some("kitty"));
    assert_eq!(n.types, ["email", "im"]);
    assert_eq!(
        (
            n.icon_names.as_slice(),
            n.sound.as_deref(),
            n.icon_id.as_deref()
        ),
        (&["error".to_owned()][..], Some("silent"), Some("icon-9"))
    );
    // Buttons, separated by U+2028.
    osc99(&mut t, "i=b:p=buttons:d=0", "Yes\u{2028}No");
    osc99(&mut t, "i=b", "Proceed?");
    assert_eq!(notifications(&mut t)[0].buttons, ["Yes", "No"]);
    // Control characters refuse the chunk; huge text is capped.
    osc99(&mut t, "e=1", "dGl0bGUKbmV3bGluZQ==");
    assert!(notifications(&mut t).is_empty());
    osc99(&mut t, "", &"x".repeat(20_000));
    assert_eq!(notifications(&mut t)[0].title.len(), 8192);
}

#[test]
fn close_alive_queries_and_answers() {
    let mut t = term(20, 3);
    osc99(&mut t, "i=n1:p=close", "");
    osc99(&mut t, "p=close", "");
    osc99(&mut t, "i=q:p=alive", "");
    assert_eq!(
        t.drain_events().collect::<Vec<_>>(),
        [
            Event::CloseNotification { id: "n1".into() },
            Event::NotificationsAliveQuery { id: "q".into() },
        ]
    );
    t.answer_notifications_alive("q", &["n1", "evil\x1b;id"]);
    assert_eq!(reply(&mut t), "\x1b]99;i=q:p=alive;n1,evilid\x1b\\");
    t.notification_activated("n1", None);
    t.notification_activated("", Some(2));
    t.notification_closed("n1", false);
    t.notification_closed("n1", true);
    assert_eq!(
        reply(&mut t),
        "\x1b]99;i=n1;\x1b\\\x1b]99;i=0;2\x1b\\\x1b]99;i=n1:p=close;\x1b\\\x1b]99;i=n1:p=close;untracked\x1b\\"
    );
    t.feed(b"\x1b]99;i=abc:p=?;\x07");
    let r = reply(&mut t);
    assert!(
        r.starts_with("\x1b]99;i=abc:p=?;a=focus,report:") && r.ends_with("\x07"),
        "{r:?}"
    );
}

#[test]
fn pending_chunks_are_bounded() {
    let mut t = term(20, 3);
    for i in 0..20 {
        osc99(&mut t, &format!("i=p{i}:d=0"), "part");
    }
    osc99(&mut t, "i=p0", " done");
    assert_eq!(notifications(&mut t)[0].title, " done", "p0 was evicted");
    osc99(&mut t, "i=p19", " done");
    assert_eq!(notifications(&mut t)[0].title, "part done");
}
