//! ConEmu's OSC 9 sub-commands: progress (9;4) and the working directory (9;9).

mod common;

use common::*;
use termy_engine::{Event, Progress, ProgressState};

fn progress(state: ProgressState, value: u8) -> Progress {
    Progress { state, value }
}

#[test]
fn progress_follows_conemu_states() {
    let mut t = term(20, 3);
    let steps: [(&str, Progress); 9] = [
        ("4;1;40", progress(ProgressState::Normal, 40)),
        ("4;2", progress(ProgressState::Error, 40)),
        ("4;3", progress(ProgressState::Indeterminate, 40)),
        ("4;4;70", progress(ProgressState::Paused, 70)),
        ("4;4", progress(ProgressState::Paused, 70)),
        ("4;1;250", progress(ProgressState::Normal, 100)),
        ("4;1", progress(ProgressState::Normal, 0)),
        ("4;2;5", progress(ProgressState::Error, 5)),
        ("4;0;99", Progress::default()),
    ];
    for (args, want) in steps {
        t.feed(format!("\x1b]9;{args}\x1b\\").as_bytes());
        assert_eq!(t.progress(), want, "{args}");
    }
    let events: Vec<Event> = t.drain_events().collect();
    assert_eq!(
        events.len(),
        8,
        "the repeated paused report changed nothing: {events:?}"
    );
    assert_eq!(events.last(), Some(&Event::Progress(Progress::default())));
    // Malformed states change nothing.
    t.feed(b"\x1b]9;4;1;10\x07\x1b]9;4;9;50\x07\x1b]9;4;x\x07\x1b]9;4;\x07");
    assert_eq!(t.progress(), progress(ProgressState::Normal, 10));
    t.feed(b"\x1bc");
    assert_eq!(t.progress(), Progress::default(), "RIS clears it");
    assert_eq!(
        t.drain_events().last(),
        Some(Event::Progress(Progress::default()))
    );
}

#[test]
fn conemu_commands_are_never_notifications() {
    let mut t = term(20, 3);
    t.feed(b"\x1b]9;9;\"/home/me/src\"\x07\x1b]9;9;/tmp\x07");
    t.feed(b"\x1b]9;1;500\x07\x1b]9;12\x07");
    t.feed(b"\x1b]9;12;\x07\x1b]9;42\x07\x1b]9;13;x\x07\x1b]9;Build done\x07");
    let notify = |body: &str| Event::Notification {
        title: String::new(),
        body: body.into(),
    };
    assert_eq!(
        t.drain_events().collect::<Vec<_>>(),
        [
            Event::Cwd("/home/me/src".into()),
            Event::Cwd("/tmp".into()),
            notify("12"),
            notify("42"),
            notify("13;x"),
            notify("Build done"),
        ]
    );
}
