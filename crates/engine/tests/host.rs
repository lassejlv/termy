//! OSC 50 font, OSC 46 / mode 46 logging and OSC 176 app id, under the security policy.

mod common;

use common::*;
use termy_engine::{Event, FontRequest, SecurityPolicy, Terminal, TerminalOptions};

fn with_policy(policy: SecurityPolicy) -> Terminal {
    Terminal::new(TerminalOptions {
        cols: 20,
        rows: 4,
        security: policy,
        ..Default::default()
    })
}

#[test]
fn ris_clears_host_state_and_stops_logging() {
    let mut t = with_policy(SecurityPolicy {
        allow_log_file: true,
        ..Default::default()
    });
    t.feed(b"\x1b[?46h\x1b]6;1;bg;red;brightness;20\x07\x1b]3008;start=id\x07\x1b]1337;SetBadgeFormat=QQ==\x07");
    t.drain_events().for_each(drop);
    t.feed(b"\x1bc");
    let events: Vec<_> = t.drain_events().collect();
    assert!(events.contains(&Event::TabColor(None)));
    assert!(events.contains(&Event::Contexts));
    assert!(events.contains(&Event::Badge(String::new())));
    assert!(events.contains(&Event::Logging(false)));
}

#[test]
fn revoking_logging_stops_the_host_and_clears_mode_46() {
    let enabled = SecurityPolicy {
        allow_log_file: true,
        ..Default::default()
    };
    let mut t = with_policy(enabled);
    t.feed(b"\x1b[?46h");
    assert_eq!(t.drain_events().collect::<Vec<_>>(), [Event::Logging(true)]);
    t.set_security_policy(SecurityPolicy::default());
    assert_eq!(
        t.drain_events().collect::<Vec<_>>(),
        [Event::Logging(false)]
    );
    t.set_security_policy(enabled);
    t.feed(b"\x1b[?46$p");
    assert_eq!(reply(&mut t), "\x1b[?46;2$y");
}

fn fonts(t: &mut Terminal, specs: &[&str]) -> Vec<FontRequest> {
    for spec in specs {
        t.feed(format!("\x1b]50;{spec}\x07").as_bytes());
    }
    t.drain_events()
        .filter_map(|e| match e {
            Event::FontChange(f) => Some(f),
            _ => None,
        })
        .collect()
}

fn set(family: &str, size: Option<f32>) -> FontRequest {
    FontRequest::Set {
        family: family.into(),
        size,
    }
}

#[test]
fn font_changes() {
    let mut t = term(20, 4);
    let got = fonts(
        &mut t,
        &[
            "xft:DejaVu Sans Mono:size=12",
            "Fira Code-14.5",
            "Menlo",
            "Menlo:style=Bold",
            "#+",
            "#-3",
            "#0",
            "#3 Hack-10",
            "-misc-fixed-medium-r-normal--13-120-75-75-c-70-iso10646-1",
            "#7",
            "Huge:size=900",
        ],
    );
    assert_eq!(
        got,
        [
            set("DejaVu Sans Mono", Some(12.0)),
            set("Fira Code", Some(14.5)),
            set("Menlo", None),
            set("Menlo", None),
            FontRequest::Step(1),
            FontRequest::Step(-3),
            FontRequest::Reset,
            set("Hack", Some(10.0)),
            set("Huge", None),
        ]
    );
    let mut t = with_policy(SecurityPolicy {
        allow_font_change: false,
        ..Default::default()
    });
    assert_eq!(fonts(&mut t, &["Menlo"]), []);
}

#[test]
fn font_queries() {
    let mut t = term(20, 4);
    t.feed(b"\x1b]50;?\x07");
    assert_eq!(
        reply(&mut t),
        "",
        "nothing to answer before the embedder sets the font"
    );
    t.set_font("Iosevka\x1b[31m", 13.0);
    t.feed(b"\x1b]50;?\x07");
    assert_eq!(reply(&mut t), "\x1b]50;Iosevka[31m:size=13\x07");
}

#[test]
fn logging_needs_the_policy() {
    let mut t = term(20, 4);
    t.feed(b"\x1b]46;/etc/passwd\x07\x1b[?46h\x1b[?46$p");
    assert_eq!(t.drain_events().count(), 0);
    assert_eq!(reply(&mut t), "\x1b[?46;4$y");

    let mut t = with_policy(SecurityPolicy {
        allow_log_file: true,
        ..Default::default()
    });
    t.feed(b"\x1b]46;/tmp/termy.log\x07\x1b[?46h\x1b[?46h\x1b[?46$p\x1b]46;\x07\x1b[?46l");
    assert_eq!(
        t.drain_events().collect::<Vec<_>>(),
        [
            Event::LogFile(Some("/tmp/termy.log".into())),
            Event::Logging(true),
            Event::LogFile(None),
            Event::Logging(false),
        ]
    );
    assert_eq!(reply(&mut t), "\x1b[?46;1$y");
}

#[test]
fn app_id() {
    let mut t = term(20, 4);
    t.feed(b"\x1b]176;org.example.editor\x07\x1b]176;\x07");
    assert_eq!(
        t.drain_events().collect::<Vec<_>>(),
        [
            Event::AppId("org.example.editor".into()),
            Event::AppId(String::new())
        ]
    );
}
