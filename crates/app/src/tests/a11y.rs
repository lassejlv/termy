//! Screen readers: what output is announced and when, the scrollback text, the names and roles
//! the window's parts have, and that none of it runs while no reader is connected.

use termy_engine::{Terminal, TerminalOptions};

use super::*;
use crate::a11y::{Look, Speech};

fn term(text: &str) -> Terminal {
    let mut t = Terminal::new(TerminalOptions {
        cols: 40,
        rows: 6,
        scrollback_lines: 1000,
        ..Default::default()
    });
    t.feed(text.as_bytes());
    t
}

fn said(look: &Look) -> Option<&str> {
    look.say.as_deref()
}

/// A shell that ran a command: the cursor on an empty line under its prompt, looked at.
fn ran() -> (Speech, Terminal) {
    let mut speech = Speech::default();
    let t = term("$ run\r\n");
    speech.look(&t, 0.0);
    (speech, t)
}

/// Feeds `bytes` at `now` and looks, as the app's poll does when output arrives.
fn arrive(speech: &mut Speech, t: &mut Terminal, bytes: &str, now: f64) -> Look {
    t.feed(bytes.as_bytes());
    speech.look(t, now)
}

#[test]
fn output_is_read_once_it_pauses_without_the_typed_line_or_the_cursor_line() {
    let mut speech = Speech::default();
    let mut t = term("$ ");
    assert_eq!(speech.look(&t, 0.0).say, None);
    speech.typed(&t);
    let look = arrive(
        &mut speech,
        &mut t,
        "ls\r\nfile1  file2\r\nfile3\r\n$ ",
        1.0,
    );
    assert_eq!(said(&look), None, "still coming");
    assert!(look.wake.is_some_and(|w| w > 0.0 && w <= 0.35), "{look:?}");
    let look = speech.look(&t, 1.5);
    assert_eq!(said(&look), Some("file1  file2\nfile3"));
    let look = speech.look(&t, 2.0);
    assert_eq!(look, Look::default(), "read once, nothing left to wake for");
}

#[test]
fn shell_marks_leave_out_prompts_and_a_new_prompt_reads_at_once() {
    let mut speech = Speech::default();
    let mut t = term("");
    speech.look(&t, 0.0);
    let look = arrive(
        &mut speech,
        &mut t,
        "\x1b]133;A\x07$ \x1b]133;B\x07make\r\n\x1b]133;C\x07compiling\r\ndone\r\n\
         \x1b]133;D;0\x07\x1b]133;A\x07$ ",
        0.1,
    );
    assert_eq!(said(&look), Some("compiling\ndone"));
}

#[test]
fn a_flood_is_silent_then_counted_with_its_last_lines() {
    let mut speech = Speech::default();
    let mut t = term("$ ");
    speech.look(&t, 0.0);
    let mut now = 0.0;
    for i in 0..300 {
        now += 0.01;
        let look = arrive(&mut speech, &mut t, &format!("line {i}\r\n"), now);
        assert_eq!(look.say, None, "silent while it outruns speech");
    }
    let look = speech.look(&t, now + 0.5);
    assert_eq!(said(&look), Some("300 lines of output. line 298\nline 299"));
}

#[test]
fn lines_gone_from_the_scrollback_before_a_look_are_counted() {
    let mut speech = Speech::default();
    let mut t = Terminal::new(TerminalOptions {
        cols: 40,
        rows: 6,
        scrollback_lines: 10,
        ..Default::default()
    });
    t.feed(b"$ run\r\n");
    speech.look(&t, 0.0);
    let burst: String = (0..100).map(|i| format!("line {i}\r\n")).collect();
    arrive(&mut speech, &mut t, &burst, 0.1);
    let look = speech.look(&t, 1.0);
    assert_eq!(said(&look), Some("100 lines of output. line 98\nline 99"));
}

#[test]
fn a_slow_trickle_is_read_line_by_line() {
    let (mut speech, mut t) = ran();
    let mut spoken = Vec::new();
    for i in 0..4 {
        let at = 0.5 * f64::from(i);
        arrive(&mut speech, &mut t, &format!("step {i}\r\n"), at);
        spoken.extend(speech.look(&t, at + 0.4).say);
    }
    assert_eq!(spoken, ["step 0", "step 1", "step 2", "step 3"]);
}

#[test]
fn steady_output_is_summed_up_every_few_seconds_not_only_at_the_end() {
    let mut speech = Speech::default();
    let mut t = term("$ ");
    speech.look(&t, 0.0);
    let mut spoken = Vec::new();
    for i in 1..=25 {
        let now = 0.2 * f64::from(i);
        let look = arrive(&mut speech, &mut t, &format!("step {i}\r\n"), now);
        if let Some(say) = look.say {
            spoken.push((now, say));
        }
    }
    let first = &spoken[0];
    assert!(first.0 <= 0.2 + 2.0 + 1e-9, "{spoken:?}");
    assert!(first.1.ends_with("step 11"), "the latest lines: {spoken:?}");
    assert!(spoken.len() >= 2, "{spoken:?}");
    assert!(spoken.iter().all(|(_, say)| say.len() < 60), "{spoken:?}");
}

#[test]
fn full_screen_programs_are_not_read() {
    let mut speech = Speech::default();
    let mut t = term("$ ");
    speech.look(&t, 0.0);
    arrive(
        &mut speech,
        &mut t,
        "vim\r\n\x1b[?1049h\x1b[Hline one\r\nline two\r\n",
        1.0,
    );
    assert_eq!(speech.look(&t, 2.0).say, None);
    arrive(&mut speech, &mut t, "\x1b[?1049l", 3.0);
    assert_eq!(
        speech.look(&t, 4.0).say,
        None,
        "leaving it reads no backlog"
    );
    arrive(&mut speech, &mut t, "after\r\n", 5.0);
    assert_eq!(said(&speech.look(&t, 5.5)), Some("after"));
}

#[test]
fn output_on_a_cleared_screen_is_read() {
    let mut speech = Speech::default();
    let mut t = term("$ ");
    for i in 0..4 {
        arrive(&mut speech, &mut t, &format!("old {i}\r\n"), 0.0);
    }
    speech.look(&t, 1.0);
    arrive(&mut speech, &mut t, "\x1b[H\x1b[2Jfresh\r\n", 2.0);
    assert_eq!(said(&speech.look(&t, 2.5)), Some("fresh"));
}

#[test]
fn a_redraw_reads_only_the_lines_it_changed() {
    let (mut speech, mut t) = ran();
    arrive(&mut speech, &mut t, "a 1\r\nb 1\r\nc 1\r\n", 1.0);
    assert_eq!(said(&speech.look(&t, 1.5)), Some("a 1\nb 1\nc 1"));
    arrive(&mut speech, &mut t, "\x1b[3Aa 1\r\nb 2\r\nc 1\r\n", 2.0);
    assert_eq!(said(&speech.look(&t, 2.5)), Some("b 2"));
    arrive(&mut speech, &mut t, "\x1b[3Aa 2\r\nb 3", 3.0);
    let look = speech.look(&t, 3.5);
    assert_eq!(
        said(&look),
        Some("a 2"),
        "the cursor's line is still being written"
    );
}

#[test]
fn a_resize_reads_nothing() {
    let (mut speech, mut t) = ran();
    arrive(
        &mut speech,
        &mut t,
        &format!("{}\r\nshort\r\n", "x".repeat(30)),
        1.0,
    );
    speech.look(&t, 1.5);
    t.resize(20, 6);
    assert_eq!(speech.look(&t, 2.0), Look::default());
    t.resize(40, 4);
    assert_eq!(speech.look(&t, 3.0), Look::default());
}

#[test]
fn wrapped_lines_and_wide_characters_read_whole() {
    let (mut speech, mut t) = ran();
    let line = format!("{} 漢字 e\u{301}", "x".repeat(50));
    arrive(&mut speech, &mut t, &format!("{line}\r\n"), 1.0);
    assert_eq!(said(&speech.look(&t, 1.5)), Some(line.as_str()));
}

#[test]
fn the_scrollback_text_follows_the_screen_at_most_once_a_second() {
    let mut speech = Speech::default();
    let mut t = term("");
    for i in 0..10 {
        t.feed(format!("old {i}\r\n").as_bytes());
    }
    assert!(speech.look(&t, 0.0).history);
    assert_eq!(&*speech.history, "old 0\nold 1\nold 2\nold 3\nold 4");
    let look = arrive(&mut speech, &mut t, "new\r\n", 0.5);
    assert!(!look.history, "too soon");
    assert!(look.wake.is_some_and(|w| w <= 0.5), "{look:?}");
    let look = speech.look(&t, 1.0);
    assert!(look.history);
    assert!(speech.history.ends_with("old 5"), "{}", speech.history);
}

/// The scalar fields of the accessibility node with element key `key`: its tail in the JSON,
/// where `children`, sorted before `key`, can't be.
fn node(tree: &str, key: &str) -> Option<String> {
    let at = tree.find(&format!("\"key\":\"{key}\""))?;
    let end = tree[at..].find('}')? + at;
    Some(tree[at..end].to_owned())
}

fn tree(rt: &Runtime<Term>) -> String {
    rt.accessibility_json().to_string()
}

fn ctrl_shift() -> Mods {
    Mods {
        shift: true,
        ..ctrl()
    }
}

/// A steady (not blinking) cursor, which asks for no wakes of its own.
const STEADY: &str = "\x1b[2 q";

fn reader(rt: &mut Runtime<Term>) {
    rt.update(|s: &mut Term, _| s.speech.active = true);
    rt.frame(FRAME);
}

#[test]
fn chrome_has_names_and_roles_and_decorations_stay_out() {
    let mut rt = runtime("$ ");
    press(&mut rt, Key::Command('t'), ctrl_shift());
    let t = tree(&rt);
    let tabs = node(&t, "tabs").unwrap_or_else(|| panic!("a tab list: {t}"));
    assert!(tabs.contains("\"role\":\"tab-list\""), "{tabs}");
    let second = node(&t, "tab-1").unwrap();
    assert!(second.contains("\"role\":\"tab\""), "{second}");
    assert!(second.contains("\"name\""), "{second}");
    assert!(
        second.contains("\"states\":[\"selected\"]"),
        "the active tab: {second}"
    );
    let new = node(&t, "new-tab").unwrap();
    assert!(new.contains("\"name\":\"New tab\""), "{new}");
    for hidden in ["caret", "ime", "readers-off"] {
        assert!(node(&t, hidden).is_none(), "{hidden} is decoration: {t}");
    }
    press(&mut rt, Key::Command('f'), ctrl_shift());
    let t = tree(&rt);
    let panel = node(&t, "search").unwrap_or_else(|| panic!("the find panel: {t}"));
    assert!(panel.contains("\"role\":\"search\""), "{panel}");
    for (key, name) in [
        ("find-regex", "Regular expression"),
        ("find-case", "Match case"),
        ("find-prev", "Previous match"),
        ("find-next", "Next match"),
        ("find-close", "Close"),
        ("find-query", "Find"),
    ] {
        let found = node(&t, key).unwrap_or_else(|| panic!("{key}: {t}"));
        assert!(
            found.contains(&format!("\"name\":\"{name}\"")),
            "{key}: {found}"
        );
    }
}

#[test]
fn without_a_reader_nothing_is_read_built_or_woken_for() {
    let lines: String = (0..40).map(|i| format!("line {i}\r\n")).collect();
    let mut rt = runtime(&format!("{STEADY}{lines}"));
    feed(&mut rt, "more\r\n");
    rt.frame(1.0);
    assert!(rt.state.speech.history.is_empty(), "nothing looked at");
    assert_eq!(rt.next_wake(), None, "idle");
    let t = tree(&rt);
    assert!(node(&t, "grid").unwrap().contains("\"name\":\"Terminal\""));
    assert!(node(&t, "scrollback").is_none(), "{t}");
}

#[test]
fn with_a_reader_panes_are_named_and_the_scrollback_is_there() {
    let lines: String = (0..40).map(|i| format!("line {i}\r\n")).collect();
    let mut rt = runtime(&lines);
    reader(&mut rt);
    let t = tree(&rt);
    let scrollback = node(&t, "scrollback").unwrap_or_else(|| panic!("the scrollback: {t}"));
    assert!(scrollback.contains("\"role\":\"document\""), "{scrollback}");
    assert!(
        t.contains("\"name\":\"line 0\"") && t.contains("\"name\":\"line 1\""),
        "{t}"
    );
    let grid = node(&t, "grid").unwrap();
    assert!(grid.contains("\"role\":\"terminal\""), "{grid}");
    assert!(grid.contains("\"name\""), "{grid}");
}

#[test]
fn with_a_reader_output_wakes_the_app_until_it_is_read() {
    let mut rt = runtime(&format!("{STEADY}$ "));
    reader(&mut rt);
    rt.frame(1.0);
    assert_eq!(rt.next_wake(), None, "nothing to read");
    feed(&mut rt, "hello\r\n");
    let wake = rt.next_wake().expect("a wake to read it");
    assert!(wake.as_secs_f64() <= 0.35, "{wake:?}");
    rt.frame(0.5);
    assert_eq!(rt.next_wake(), None, "read, and idle again");
}
