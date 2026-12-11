//! UAPI.15 OSC 3008 hierarchical context signalling.

mod common;

use common::*;
use termy_engine::{ContextKind, Event, Terminal};

fn ids(t: &Terminal) -> Vec<&str> {
    t.contexts().iter().map(|c| c.id.as_str()).collect()
}

#[test]
fn contexts_nest_update_and_end() {
    let mut t = term(20, 3);
    t.feed(b"\x1b]3008;start=boot;type=boot;hostname=box\x1b\\");
    t.feed(b"\x1b]3008;start=sh;type=shell;cwd=/home/l\\x3bx;user=l\x1b\\");
    t.feed(b"\x1b]3008;start=run0;type=elevate;targetuser=root;pid=12\x1b\\");
    assert_eq!(ids(&t), ["boot", "sh", "run0"]);
    let sh = &t.contexts()[1];
    assert_eq!(
        (sh.kind, sh.cwd.as_str(), sh.user.as_str()),
        (ContextKind::Shell, "/home/l;x", "l")
    );
    assert_eq!(t.contexts()[2].target_user, "root");
    assert!(t.drain_events().any(|e| e == Event::Contexts));
    t.feed(b"\x1b]3008;start=sh;type=shell;cwd=/tmp\x1b\\");
    assert_eq!(ids(&t), ["boot", "sh"], "an update ends the subcontexts");
    assert_eq!(
        (t.contexts()[1].cwd.as_str(), t.contexts()[1].user.as_str()),
        ("/tmp", "")
    );
    t.feed(
        b"\x1b]3008;start=c;type=container;container=web\x1b\\\x1b]3008;end=sh;exit=success\x1b\\",
    );
    assert_eq!(ids(&t), ["boot"], "an end closes the subcontexts too");
    t.feed(b"\x1b]3008;end=nope\x1b\\\x1b]3008;start=\x1b\\\x1b]3008;bogus=x\x1b\\");
    assert_eq!(ids(&t), ["boot"]);
    t.feed(b"\x1b]3008;start=x;type=spaceship\x1b\\");
    assert_eq!(t.contexts()[1].kind, ContextKind::Unknown);
}

#[test]
fn context_ids_are_unescaped_before_length_checks_and_lookup() {
    let mut t = term(20, 3);
    let id = "\\x3b".repeat(64);
    t.feed(format!("\x1b]3008;start={id}\x07").as_bytes());
    assert_eq!(ids(&t), [";".repeat(64)]);
    t.feed(format!("\x1b]3008;start={id}x\x07").as_bytes());
    assert_eq!(t.contexts().len(), 1);
    t.feed(format!("\x1b]3008;end={id}\x07").as_bytes());
    assert!(t.contexts().is_empty());
}

#[test]
fn contexts_are_bounded() {
    let mut t = term(20, 3);
    for i in 0..40 {
        t.feed(format!("\x1b]3008;start=c{i}\x1b\\").as_bytes());
    }
    assert_eq!(t.contexts().len(), 32);
    assert_eq!(t.contexts()[31].id, "c31", "later contexts are dropped");
    let long = "x".repeat(65);
    t.feed(format!("\x1b]3008;start={long}\x1b\\").as_bytes());
    t.feed(b"\x1b]3008;end=c1\x1b\\");
    t.feed(format!("\x1b]3008;start=d;cwd={};user=u\x1b\\", "/".repeat(1025)).as_bytes());
    assert_eq!(ids(&t), ["c0", "d"]);
    assert_eq!(t.contexts()[1].cwd, "", "overly long fields are dropped");
    assert_eq!(t.contexts()[1].user, "u");
    t.feed(b"\x1bc");
    assert!(t.contexts().is_empty());
}
