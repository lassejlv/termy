//! Screen readers: what output is announced and when, the scrollback text, the names and roles
//! the window's parts have, and that none of it runs while no reader is connected.

use rune::accesskit::{Action, Node, Role, TreeUpdate};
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
fn a_flood_that_skips_over_the_command_does_not_count_its_echo() {
    let mut speech = Speech::default();
    let mut t = term("$ ");
    speech.look(&t, 0.0);
    speech.typed(&t);
    let output: String = (1..=300).map(|i| format!("{i}\r\n")).collect();
    arrive(&mut speech, &mut t, &format!("seq 300\r\n{output}"), 0.1);
    assert_eq!(
        said(&speech.look(&t, 0.5)),
        Some("300 lines of output. 299\n300")
    );
}

#[test]
fn history_stops_at_the_first_visible_row_even_in_a_long_wrap() {
    let mut t = term("");
    t.feed(&vec![b'x'; 40 * 250]);
    let mut speech = Speech::default();
    speech.look(&t, 0.0);
    assert_eq!(speech.history.len(), 200 * 40);
    t.feed(b"\x1b[?1049h");
    assert!(speech.look(&t, 0.1).history);
    assert!(speech.history.is_empty());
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

fn node<'a>(tree: &'a TreeUpdate, key: &str) -> Option<&'a Node> {
    tree.nodes
        .iter()
        .map(|(_, n)| n)
        .find(|n| n.author_id() == Some(key))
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
    rt.update(|s: &mut Term, _| s.speech.reader = true);
    rt.frame(FRAME);
}

fn terminal_lines(t: &TreeUpdate) -> Vec<&str> {
    let mut grids = t.nodes.iter().filter(|(_, n)| n.role() == Role::Terminal);
    let (_, grid) = grids.next().expect("one accessible terminal");
    assert!(grids.next().is_none(), "the overlays stay hidden");
    grid.children()
        .iter()
        .map(|id| {
            let (_, run) = t.nodes.iter().find(|(key, _)| key == id).unwrap();
            assert_eq!(run.role(), Role::TextRun);
            run.value().unwrap_or_default()
        })
        .collect()
}

#[test]
fn mixed_double_size_rows_have_one_reading_and_a_scaled_caret() {
    let mut rt = runtime("normal\r\n\x1b#6wide 汉e\u{301}\r\n\x1b#3TALL\r\n\x1b#4TALL\r\nplain");
    let inactive = rt.state.pane().screen.rows().to_vec();
    reader(&mut rt);
    let tree = rt.accessibility_tree();
    assert_eq!(
        &terminal_lines(&tree)[..5],
        ["normal\n", "wide 汉e\u{301}\n", "TALL\n", "\n", "plain\n"]
    );
    assert!(std::rc::Rc::ptr_eq(
        &inactive[0],
        &rt.state.pane().screen.rows()[0]
    ));
    feed(&mut rt, "\x1b[2;4H");
    let t = rt.accessibility_tree();
    let grid = node(&t, "grid").unwrap();
    let caret = grid.text_selection().unwrap().focus;
    assert_eq!((caret.node, caret.character_index), (grid.children()[1], 3));
    feed(&mut rt, "\x1b[4;3H");
    let t = rt.accessibility_tree();
    let grid = node(&t, "grid").unwrap();
    let caret = grid.text_selection().unwrap().focus;
    assert_eq!((caret.node, caret.character_index), (grid.children()[2], 2));
    feed(&mut rt, "\x1b[4;1Hother\x1b[K");
    let t = rt.accessibility_tree();
    assert_eq!(&terminal_lines(&t)[2..4], ["TALL\n", "other\n"]);
    feed(
        &mut rt,
        "\x1b[H\x1b_Ga=T,f=24,s=1,v=1,i=7,c=12,r=1,C=1,z=-1,q=2;/wAA\x1b\\",
    );
    assert!(rt.find("grid-fills").is_some());
    let t = rt.accessibility_tree();
    assert_eq!(
        &terminal_lines(&t)[1..4],
        ["wide 汉e\u{301}\n", "TALL\n", "other\n"]
    );
    rt.update(|s, _| s.speech.reader = false);
    rt.frame(FRAME);
    assert!(std::rc::Rc::ptr_eq(
        &inactive[1],
        &rt.state.pane().screen.rows()[1]
    ));
}

#[test]
fn only_matching_double_height_halves_share_an_announcement() {
    let (mut speech, mut t) = ran();
    arrive(
        &mut speech,
        &mut t,
        "\x1b#6wide\r\n\x1b#3TALL\r\n\x1b#4\x1b[1mTALL  \x1b[m\r\n\x1b#4solo\r\n",
        0.1,
    );
    assert_eq!(said(&speech.look(&t, 0.6)), Some("wide\nTALL\nsolo"));
    arrive(&mut speech, &mut t, "\r\n\r\n\r\n\r\n\r\n", 1.5);
    assert_eq!(speech.history.matches("TALL").count(), 1);
}

#[test]
fn text_selection_tracks_a_drag_without_taking_the_keyboard() {
    let mut rt = runtime("first line\r\nsecond line\r\nthird");
    reader(&mut rt);
    drag(&mut rt, (6, 0), (5, 1));
    let t = rt.accessibility_tree();
    let selected = node(&t, "selected-text").expect("an accessible selection");
    let range = selected.text_selection().unwrap();
    assert_ne!(range.anchor.node, range.focus.node);
    assert_eq!(
        (range.anchor.character_index, range.focus.character_index),
        (0, 6)
    );
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains(r#""value":"line\nsecond""#)
    );
    click(&mut rt, (0, 0), 1);
    assert!(node(&rt.accessibility_tree(), "selected-text").is_none());
    press(&mut rt, text("x"), Mods::default());
    assert_eq!(sent(&mut rt), b"x");
}

#[test]
fn a_reader_can_activate_a_draggable_tab() {
    let mut rt = runtime("hello");
    reader(&mut rt);
    press(&mut rt, Key::Command('t'), ctrl_shift());
    assert_eq!(rt.state.active, 1);
    let key = format!("session-{}", rt.state.tabs[0].id);
    assert!(rt.accessibility_action(&key, Action::Click, None));
    rt.frame(FRAME);
    assert_eq!(rt.state.active, 0);
    rt.update(|s, _| s.begin_rename(0));
    rt.frame(FRAME);
    let tree = rt.accessibility_tree();
    assert_eq!(node(&tree, "tab-name").unwrap().label(), Some("Tab name"));
    assert!(
        tree.nodes
            .iter()
            .any(|(id, node)| { *id == tree.focus && node.label() == Some("Tab name") })
    );
}

#[test]
fn chrome_has_names_and_roles_and_decorations_stay_out() {
    let mut rt = runtime("$ ");
    press(&mut rt, Key::Command('t'), ctrl_shift());
    let t = rt.accessibility_tree();
    assert_eq!(node(&t, "tabs").unwrap().role(), Role::TabList);
    let second = node(&t, &format!("session-{}", rt.state.tabs[1].id)).unwrap();
    assert_eq!(second.role(), Role::Tab);
    assert!(second.label().is_some_and(|n| !n.is_empty()));
    assert_eq!(second.is_selected(), Some(true));
    assert_eq!(node(&t, "new-tab").unwrap().label(), Some("New tab"));
    for hidden in ["caret", "ime", "readers-off"] {
        assert!(node(&t, hidden).is_none(), "{hidden} is decoration");
    }
    press(&mut rt, Key::Command('f'), ctrl_shift());
    let t = rt.accessibility_tree();
    assert_eq!(node(&t, "search").unwrap().role(), Role::Search);
    for (key, name) in [
        ("find-regex", "Regular expression"),
        ("find-case", "Match case"),
        ("find-prev", "Previous match"),
        ("find-next", "Next match"),
        ("find-close", "Close"),
        ("find-query", "Find"),
    ] {
        assert_eq!(node(&t, key).unwrap().label(), Some(name), "{key}");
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
    let t = rt.accessibility_tree();
    assert_eq!(node(&t, "grid").unwrap().label(), Some("Terminal"));
    assert!(node(&t, "scrollback").is_none());
}

#[test]
fn with_a_reader_panes_are_named_and_the_scrollback_is_there() {
    let lines: String = (0..40).map(|i| format!("line {i}\r\n")).collect();
    let mut rt = runtime(&lines);
    reader(&mut rt);
    let t = rt.accessibility_tree();
    assert_eq!(node(&t, "scrollback").unwrap().role(), Role::Document);
    let json = rt.accessibility_json().to_string();
    assert!(json.contains("\"name\":\"line 0\"") && json.contains("\"name\":\"line 1\""));
    let grid = node(&t, "grid").unwrap();
    assert_eq!(grid.role(), Role::Terminal);
    assert!(grid.label().is_some_and(|n| !n.is_empty()));
    rt.update(|s, _| s.speech.reader = false);
    rt.frame(FRAME);
    assert!(!rt.state.speech.active);
    assert!(rt.state.speech.history.is_empty());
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
