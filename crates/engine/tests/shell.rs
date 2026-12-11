mod common;

use common::*;
use termy_engine::{Command, Direction, Event, Progress, ProgressState, ShellMarks, Terminal};

const A: &str = "\x1b]133;A\x07";
const B: &str = "\x1b]133;B\x07";
const C: &str = "\x1b]133;C\x07";

fn done(status: &str) -> String {
    format!("\x1b]133;D;{status}\x07")
}

/// A shell session: prompt, command line, output lines, finish.
fn session(t: &mut Terminal, command: &str, output: &[&str], status: &str) {
    t.feed(format!("{A}$ {B}{command}\r\n{C}").as_bytes());
    for line in output {
        t.feed(format!("{line}\r\n").as_bytes());
    }
    t.feed(done(status).as_bytes());
}

fn marks(t: &Terminal, line: u64) -> ShellMarks {
    let y = t.line_viewport_row(line).expect("visible");
    t.viewport_row(y).marks()
}

#[test]
fn marks_land_on_the_cursor_rows() {
    let mut t = term(20, 8);
    session(&mut t, "ls", &["a", "b"], "0");
    assert!(marks(&t, 0).contains(ShellMarks::PROMPT.union(ShellMarks::INPUT)));
    assert!(marks(&t, 1).contains(ShellMarks::OUTPUT));
    assert!(marks(&t, 3).contains(ShellMarks::DONE.union(ShellMarks::DONE_AT_START)));
    assert_eq!(t.viewport_row(3).exit_status(), Some(0));
    assert!(marks(&t, 2).is_empty());
}

#[test]
fn moving_between_prompts() {
    let mut t = term(20, 20);
    session(&mut t, "a", &["1"], "0");
    session(&mut t, "b", &["1", "2"], "0");
    t.feed(format!("{A}$ ").as_bytes());
    // Each prompt starts on the row its predecessor finished on: lines 0, 2 and 5.
    assert_eq!(t.prompt_line(None, Direction::Backward), Some(5));
    assert_eq!(t.prompt_line(Some(5), Direction::Backward), Some(2));
    assert_eq!(t.prompt_line(Some(2), Direction::Backward), Some(0));
    assert_eq!(t.prompt_line(Some(0), Direction::Backward), None);
    assert_eq!(t.prompt_line(None, Direction::Forward), Some(0));
    assert_eq!(t.prompt_line(Some(0), Direction::Forward), Some(2));
    assert_eq!(t.prompt_line(Some(3), Direction::Forward), Some(5));
    assert_eq!(t.prompt_line(Some(5), Direction::Forward), None);
}

#[test]
fn last_command_output_and_status() {
    let mut t = term(20, 20);
    session(&mut t, "a", &["1"], "0");
    session(&mut t, "false", &["x", "y"], "1");
    t.feed(format!("{A}$ ").as_bytes());
    assert_eq!(
        t.last_command(),
        Some(Command {
            prompt: Some(2),
            output: 3..5,
            finished: true,
            exit: Some(1),
        })
    );
    // Output without a final newline ends on the line D is on.
    t.feed(format!("{B}printf z\r\n{C}z{}", done("0")).as_bytes());
    assert_eq!(t.last_command().map(|c| c.output), Some(6..7));
    // Running: through the cursor line. The prompt after "z" starts a fresh line.
    t.feed(format!("{A}$ {B}sleep\r\n{C}tick\r\n").as_bytes());
    let running = t.last_command().unwrap();
    assert_eq!(
        (running.output, running.finished, running.exit),
        (8..10, false, None)
    );
}

#[test]
fn exit_statuses() {
    let mut t = term(20, 10);
    for (status, expected) in [
        ("0", Some(0)),
        ("127", Some(127)),
        ("256", Some(255)),
        ("-1", Some(255)),
        ("x", None),
        ("", None),
    ] {
        t.feed(format!("{C}{}\r\n", done(status)).as_bytes());
        assert_eq!(t.last_command().unwrap().exit, expected, "{status:?}");
    }
}

#[test]
fn marks_scroll_into_history_and_survive_reflow() {
    let mut t = term(10, 3);
    session(&mut t, "echo", &["long output line"], "0");
    for _ in 0..5 {
        t.feed(b"\r\n");
    }
    assert_eq!(t.prompt_line(None, Direction::Backward), Some(0));
    assert_eq!(t.last_command().unwrap().output.start, 1);
    t.resize(5, 3);
    // The output line now wraps over more rows; the marks stay on the rows
    // where their lines start.
    let command = t.last_command().unwrap();
    assert_eq!(command.prompt, Some(0));
    // "$ echo" now takes two rows; the output line starts on the third.
    assert_eq!(command.output.start, 2);
    t.scroll_to_line(2);
    let y = t.line_viewport_row(2).unwrap();
    let text: String = (0..5)
        .filter_map(|x| t.viewport_row(y).cell(x).char())
        .collect();
    assert_eq!(text, "long ");
}

#[test]
fn clearing_the_screen_drops_marks_but_erasing_a_line_keeps_them() {
    let mut t = term(20, 5);
    t.feed(format!("{A}$ \r\x1b[K$ ").as_bytes());
    assert_eq!(t.prompt_line(None, Direction::Backward), Some(0));
    t.feed(b"\x1b[2J");
    assert_eq!(t.prompt_line(None, Direction::Backward), None);
}

#[test]
fn notifications() {
    let mut t = term(20, 5);
    t.feed(b"\x1b]9;Build done\x07\x1b]9;4;1;50\x07\x1b]777;notify;Title;Body;more\x1b\\");
    t.feed(b"\x1b]777;other;x\x07\x1b]9;\x07");
    let events: Vec<Event> = t.drain_events().collect();
    assert_eq!(
        events,
        [
            Event::Notification {
                title: String::new(),
                body: "Build done".into()
            },
            // ConEmu's OSC 9;4 is progress, never a notification.
            Event::Progress(Progress {
                state: ProgressState::Normal,
                value: 50
            }),
            Event::Notification {
                title: "Title".into(),
                body: "Body;more".into()
            },
        ]
    );
}
