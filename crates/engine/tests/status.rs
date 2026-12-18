//! OSC 7501, the Program Status Protocol.

mod common;

use common::*;
use termy_engine::{BlockedKind, Event, StatusState, Terminal};

fn b64(s: &str) -> String {
    let mut out = String::new();
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    for c in s.as_bytes().chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..=c.len() {
            out.push(A[(n >> (18 - 6 * i)) as usize & 63] as char);
        }
    }
    out
}

fn report(t: &mut Terminal, body: &str) {
    t.feed(format!("\x1b]7501;{body}\x1b\\").as_bytes());
}

fn states(t: &Terminal) -> Vec<(String, StatusState)> {
    t.program_status()
        .records()
        .iter()
        .map(|r| (r.id().to_owned(), r.state()))
        .collect()
}

#[test]
fn a_report_sets_the_root_record() {
    let mut t = term(20, 3);
    // The example from the specification.
    t.feed(b"\x1b]7501;state=blocked:kind=permission:app=terraform:msg=QXBwbHkgMyB0byBhZGQsIDEgdG8gY2hhbmdlLCAwIHRvIGRlc3Ryb3k/\x1b\\");
    let status = t.program_status();
    let root = status.get("").unwrap();
    assert_eq!(root.state(), StatusState::Blocked);
    assert_eq!(root.kind(), Some(BlockedKind::Permission));
    assert_eq!(root.app(), Some("terraform"));
    assert_eq!(
        root.msg(),
        Some("Apply 3 to add, 1 to change, 0 to destroy?")
    );
    assert_eq!(root.progress(), None);
    assert_eq!(t.drain_events().collect::<Vec<_>>(), [Event::ProgramStatus]);
    assert_eq!(t.text(), "", "nothing reaches the screen");

    // A report replaces its record completely.
    report(&mut t, "state=working:progress=40");
    let root = t.program_status().get("").unwrap();
    assert_eq!(
        (
            root.state(),
            root.progress(),
            root.app(),
            root.msg(),
            root.kind()
        ),
        (StatusState::Working, Some(40), None, None, None)
    );
}

#[test]
fn ids_make_a_tree_that_clears_by_subtree() {
    let mut t = term(20, 3);
    report(
        &mut t,
        &format!("state=working:app=deploy:msg={}", b64("Deploying v2.4.1")),
    );
    report(
        &mut t,
        &format!(
            "state=working:id=us-east:title={}:progress=40",
            b64("US East")
        ),
    );
    report(&mut t, "state=blocked:kind=question:id=us-east/db");
    report(&mut t, "state=done:id=eu-west");
    report(&mut t, "state=idle:id=us-eastern");
    let status = t.program_status();
    let db = status.get("us-east/db").unwrap();
    assert_eq!(status.app(db), Some("deploy"), "inherited from the root");
    assert_eq!(status.get("us-east").unwrap().title(), Some("US East"));
    report(&mut t, "state=clear:id=us-east");
    assert_eq!(
        states(&t),
        [
            (String::new(), StatusState::Working),
            ("eu-west".into(), StatusState::Done),
            ("us-eastern".into(), StatusState::Idle),
        ]
    );
    report(&mut t, "state=clear");
    assert!(t.program_status().is_empty());
}

#[test]
fn pairs_are_parsed_leniently_and_reports_rejected_whole() {
    let mut t = term(20, 3);
    // Whitespace, a pair without '=', an unknown key, a bad value, a repeated key.
    report(
        &mut t,
        " state = idle : junk : future=1 : app=a b : app = cargo : progress=5",
    );
    let root = t.program_status().get("").unwrap();
    assert_eq!(
        (root.state(), root.app(), root.progress()),
        (StatusState::Idle, Some("cargo"), None)
    );
    t.drain_events().count();

    let ignored = [
        "app=cargo".to_owned(),                                // no state
        "state=sleeping".into(),                               // unknown state
        "state=done:msg=!!!!".into(),                          // value outside the set: skipped,
        "state=done:id=a//b".into(),                           // empty id segment
        format!("state=done:id={}", "a/".repeat(8) + "a"),     // 9 levels
        format!("state=done:id={}", "x".repeat(33)),           // segment too long
        format!("state=done:msg={}", b64("two\nlines")),       // control character
        format!("state=done:msg={}", b64("\u{85}")),           // C1 control
        "state=done:msg=Zm9v!".into(),                         // value outside the set: skipped
        format!("state=done:app={}", "a".repeat(33)),          // app over its limit
        format!("state=done:title={}", b64(&"t".repeat(193))), // title over its limit
        format!("state=done:msg={}", b64(&"m".repeat(2049))),  // msg over its limit
        format!("state=done:{}=1", "k".repeat(17)),            // key over its limit
        format!("state=done:pad={}", "p".repeat(4100)),        // sequence over 4096 bytes
    ];
    for body in &ignored[..2] {
        report(&mut t, body);
        assert_eq!(
            t.program_status().get("").unwrap().state(),
            StatusState::Idle,
            "{body}"
        );
    }
    for body in &ignored[2..] {
        report(&mut t, "state=idle");
        report(&mut t, body);
        let root = t.program_status().get("").unwrap();
        let skipped_pair = body.contains("!!") || body.ends_with("Zm9v!");
        assert_eq!(
            root.state(),
            if skipped_pair {
                StatusState::Done
            } else {
                StatusState::Idle
            },
            "{body}"
        );
    }
    // kind only with blocked, progress only with working and blocked, both within range.
    report(&mut t, "state=done:kind=auth:progress=50");
    let root = t.program_status().get("").unwrap();
    assert_eq!((root.kind(), root.progress()), (None, None));
    report(&mut t, "state=blocked:kind=login:progress=101");
    let root = t.program_status().get("").unwrap();
    assert_eq!((root.kind(), root.progress()), (None, None));
    report(&mut t, "state=blocked:kind=auth:progress=100:app=a+b.c_d-e");
    let root = t.program_status().get("").unwrap();
    assert_eq!(
        (root.kind(), root.progress(), root.app()),
        (Some(BlockedKind::Auth), Some(100), Some("a+b.c_d-e"))
    );
    report(&mut t, "state=idle:app=caf\u{e9}");
    assert_eq!(t.program_status().get("").unwrap().app(), None);
}

#[test]
fn records_are_capped_by_least_recent_update() {
    let mut t = term(20, 3);
    for i in 0..300 {
        report(&mut t, &format!("state=working:id=job{i}"));
    }
    report(&mut t, "state=done:id=job100");
    let status = t.program_status();
    assert_eq!(status.records().len(), 256);
    assert!(status.get("job43").is_none() && status.get("job44").is_some());
    assert_eq!(status.records().last().unwrap().id(), "job100");
}

#[test]
fn prompts_and_exits_drop_running_records() {
    let mut t = term(20, 3);
    for (id, state) in [
        ("a", "idle"),
        ("b", "working"),
        ("c", "done"),
        ("d", "blocked"),
        ("e", "error"),
    ] {
        report(&mut t, &format!("state={state}:id={id}"));
    }
    t.drain_events().count();
    t.feed(b"\x1b]133;A\x07$ ");
    assert_eq!(
        states(&t),
        [
            ("a".into(), StatusState::Idle),
            ("c".into(), StatusState::Done),
            ("e".into(), StatusState::Error),
        ]
    );
    assert_eq!(t.drain_events().collect::<Vec<_>>(), [Event::ProgramStatus]);
    t.feed(b"\x1b]133;A\x07");
    assert_eq!(t.drain_events().count(), 0, "nothing to drop, no event");

    report(&mut t, "state=working:id=f");
    t.program_exited();
    assert!(t.program_status().get("f").is_none());
    assert_eq!(t.program_status().records().len(), 3);

    // Screens and soft resets keep records; a full reset removes them.
    t.feed(b"\x1b[?1049h\x1b[!p\x1b[?1049l");
    assert_eq!(t.program_status().records().len(), 3);
    t.drain_events().count();
    t.feed(b"\x1bc");
    assert!(t.program_status().is_empty());
    assert_eq!(t.drain_events().collect::<Vec<_>>(), [Event::ProgramStatus]);
}

#[test]
fn feature_detection_is_answered_in_kind() {
    let mut t = term(20, 3);
    t.feed(b"\x1b]7501;?\x1b\\");
    assert_eq!(
        reply(&mut t),
        "\x1b]7501;?:states=idle,working,done,blocked,error:kinds=permission,question,auth\x1b\\"
    );
    t.feed(b"\x1b]7501;?\x07");
    assert!(reply(&mut t).ends_with("auth\x07"));
    assert!(t.program_status().is_empty());
}
