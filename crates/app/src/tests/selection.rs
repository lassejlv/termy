//! The pointer: selection and copy (what is selected stays on its text, and the copied text
//! matches what is drawn selected), mouse reports and links.

use super::*;

/// A window whose terminal keeps `lines` of scrollback, showing `output`.
fn with_scrollback(output: &str, lines: usize) -> Runtime<Term> {
    let output = output.to_owned();
    runtime_with("", move |t| {
        t.config.scrollback.lines = lines;
        t.show(output.as_bytes());
    })
}

fn wheel(rt: &mut Runtime<Term>, lines: f32) {
    let (x, y) = cell(rt, 10, 10);
    let dy = rt.state.metrics.cell_h * lines;
    rt.wheel_event(WheelEvent::new(0.0, dy).at(x, y));
    rt.frame(FRAME);
}

#[test]
fn a_selection_keeps_its_text_while_a_full_scrollback_drops_lines() {
    let lines: String = (0..60).map(|i| format!("line {i}\r\n")).collect();
    let mut rt = with_scrollback(&lines, 20);
    wheel(&mut rt, 10.0);
    click(&mut rt, (2, 0), 3);
    assert_eq!(rt.state.selected_text(), "line 27");
    wheel(&mut rt, -10.0);
    feed(&mut rt, "more 1\r\nmore 2\r\nmore 3\r\n");
    assert_eq!(
        rt.state.selected_text(),
        "line 27",
        "the selection in history follows its line as older ones are dropped"
    );
    click(&mut rt, (2, 20), 3);
    assert_eq!(rt.state.selected_text(), "more 1");
    feed(&mut rt, "more 4\r\nmore 5\r\n");
    assert_eq!(
        rt.state.selected_text(),
        "more 1",
        "a selection on screen moves up with its line"
    );
    feed(&mut rt, &"evict\r\n".repeat(40));
    assert!(
        rt.state.selection().is_none(),
        "a selection whose line left the scrollback ends"
    );
}

#[test]
fn a_selection_starting_on_half_a_wide_character_copies_all_of_it() {
    let mut rt = runtime("ab漢字cd");
    drag(&mut rt, (3, 0), (6, 0));
    assert_eq!(rt.state.selected_text(), "漢字c");
}

#[test]
fn copying_a_wrapped_line_keeps_the_spaces_at_the_wrap() {
    let line = format!("{} world", "x".repeat(79));
    let mut rt = runtime(&line);
    click(&mut rt, (3, 0), 3);
    assert_eq!(rt.state.selected_text(), line);
    let mut rt = runtime(&format!("{}漢字  \r\nnext", "x".repeat(79)));
    click(&mut rt, (3, 0), 3);
    assert_eq!(
        rt.state.selected_text(),
        format!("{}漢字", "x".repeat(79)),
        "the blank a wide character left at the wrap is not text; a line's own end still drops its blanks"
    );
}

#[test]
fn alt_drag_selects_a_block() {
    let mut rt = runtime("abcdef\r\nghij\r\nklmnopqr");
    rt.physical_input(PhysicalInput::Modifiers(Mods {
        alt: true,
        ..Mods::default()
    }));
    drag(&mut rt, (2, 0), (5, 2));
    assert_eq!(rt.state.selected_text(), "cdef\nij\nmnop");
    assert_eq!(
        rt.state.selection().map(|s| s.mode()),
        Some(termy_engine::SelectionMode::Block)
    );
}

#[test]
fn double_click_follows_a_wrapped_word_and_the_configured_separators() {
    let line = format!("{} key=value", "x".repeat(74));
    let mut rt = runtime(&line);
    click(&mut rt, (1, 1), 2);
    assert_eq!(rt.state.selected_text(), "key=value", "across the wrap");
    let mut config = rt.state.config.clone();
    config.selection.word_separators = "=".to_owned();
    rt.state.apply_config(config, 2.0);
    rt.frame(1.0);
    click(&mut rt, (1, 1), 2);
    assert_eq!(rt.state.selected_text(), "value");
    rt.frame(1.0);
    click(&mut rt, (77, 0), 2);
    assert_eq!(rt.state.selected_text(), "key");
}

#[test]
fn drag_selects_and_the_copy_shortcut_copies() {
    let mut rt = runtime("first line\r\nsecond line\r\nthird");
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    drag(&mut rt, (6, 0), (5, 1));
    assert_eq!(rt.state.selected_text(), "line\nsecond");
    press(&mut rt, Key::Command('c'), shortcut());
    rt.frame(FRAME);
    assert_eq!(
        clipboard.text().as_deref().map(String::as_str),
        Some("line\nsecond")
    );
    assert!(
        sent(&mut rt).is_empty(),
        "the copy chord isn't sent to the shell"
    );
}

#[test]
fn double_click_selects_a_word_and_triple_click_a_line() {
    let mut rt = runtime("cargo build --release && ok\r\nnext");
    click(&mut rt, (8, 0), 2);
    assert_eq!(rt.state.selected_text(), "build");
    click(&mut rt, (14, 0), 3);
    assert_eq!(rt.state.selected_text(), "cargo build --release && ok");
}

#[test]
fn a_click_clears_the_selection() {
    let mut rt = runtime("some text here");
    drag(&mut rt, (0, 0), (3, 0));
    assert_eq!(rt.state.selected_text(), "some");
    click(&mut rt, (8, 0), 1);
    assert_eq!(rt.state.selected_text(), "");
}

#[test]
fn blinking_does_not_clear_a_selection() {
    let mut rt = runtime("\x1b[5mblink\x1b[0m");
    drag(&mut rt, (0, 0), (4, 0));
    assert_eq!(rt.state.selected_text(), "blink");
    for _ in 0..120 {
        rt.frame(FRAME);
        if rt.state.text_blink_off {
            break;
        }
    }
    assert!(rt.state.text_blink_off);
    assert_eq!(rt.state.selected_text(), "blink");
}

#[test]
fn output_over_the_selection_clears_it() {
    let mut rt = runtime("keep\r\nchange");
    drag(&mut rt, (0, 1), (5, 1));
    assert_eq!(rt.state.selected_text(), "change");
    feed(&mut rt, "\x1b[1;1Hkept");
    assert_eq!(
        rt.state.selected_text(),
        "change",
        "output elsewhere leaves it"
    );
    feed(&mut rt, "\x1b[2;1Hother!");
    assert!(rt.state.selection().is_none());
}

#[test]
fn mouse_reports_go_to_the_app_and_shift_forces_selection() {
    let mut rt = runtime("\x1b[?1000h\x1b[?1006hhello world");
    let (x, y) = cell(&rt, 2, 1);
    rt.pointer_down(x, y);
    rt.frame(FRAME);
    rt.pointer_up(x, y);
    rt.frame(FRAME);
    assert_eq!(sent(&mut rt), b"\x1b[<0;3;2M\x1b[<0;3;2m");
    rt.physical_input(PhysicalInput::Modifiers(Mods {
        shift: true,
        ..Mods::default()
    }));
    drag(&mut rt, (0, 0), (4, 0));
    assert!(sent(&mut rt).is_empty());
    assert_eq!(rt.state.selected_text(), "hello");
}

#[test]
fn links_underline_under_the_pointer_and_open_with_ctrl_click() {
    let mut rt = runtime(
        "\x1b]8;;https://example.com/docs\x1b\\the docs\x1b]8;;\x1b\\ and \x1b]8;;javascript:alert(1)\x1b\\bad\x1b]8;;\x1b\\",
    );
    let before = rt.state.pane().screen.rows()[0].clone();
    let (x, y) = cell(&rt, 2, 0);
    rt.pointer_move(x, y);
    rt.frame(FRAME);
    assert_eq!(
        rt.state.pane().hover.as_ref().map(|l| l.uri()),
        Some("https://example.com/docs")
    );
    assert!(
        !std::rc::Rc::ptr_eq(&before, &rt.state.pane().screen.rows()[0]),
        "the link's row is redrawn underlined"
    );
    rt.physical_input(PhysicalInput::Modifiers(open_mods()));
    rt.pointer_down(x, y);
    rt.frame(FRAME);
    rt.pointer_up(x, y);
    rt.frame(FRAME);
    assert_eq!(rt.take_url_requests(), ["https://example.com/docs"]);
    assert!(
        rt.state.selection().is_none(),
        "the click opens, it doesn't select"
    );
    let (x, y) = cell(&rt, 14, 0);
    rt.pointer_move(x, y);
    rt.frame(FRAME);
    rt.pointer_down(x, y);
    rt.frame(FRAME);
    rt.pointer_up(x, y);
    rt.frame(FRAME);
    assert!(
        rt.take_url_requests().is_empty(),
        "only web, mail, ftp and file links open"
    );
    rt.physical_input(PhysicalInput::Modifiers(Mods::default()));
    let (x, y) = cell(&rt, 30, 5);
    rt.pointer_move(x, y);
    rt.frame(FRAME);
    assert!(rt.state.pane().hover.is_none());
}

#[test]
fn dragging_a_selection_past_the_top_scrolls_history() {
    let lines: String = (0..100).map(|i| format!("line {i}\r\n")).collect();
    let mut rt = runtime(&lines);
    let (x, y) = cell(&rt, 3, 5);
    rt.pointer_down(x, y);
    rt.frame(FRAME);
    rt.pointer_move(x, y - 20.0);
    rt.frame(FRAME);
    rt.pointer_move(x, -15.0);
    for _ in 0..10 {
        rt.frame(0.05);
    }
    let scrolled = with_terminal(&mut rt, |t| t.display_offset());
    assert!(scrolled >= 5, "scrolled {scrolled} lines");
    rt.pointer_move(x, y);
    rt.frame(0.05);
    for _ in 0..10 {
        rt.frame(0.05);
    }
    assert_eq!(
        with_terminal(&mut rt, |t| t.display_offset()),
        scrolled,
        "stops once back inside"
    );
    rt.pointer_up(x, y);
    rt.frame(FRAME);
    let text = rt.state.selected_text();
    assert!(
        text.lines().count() > 10,
        "the selection reaches the lines scrolled in: {text:?}"
    );
}

#[test]
fn select_all_takes_the_scrollback_and_the_screen_and_copies() {
    let lines: String = (0..100).map(|i| format!("line {i}\r\n")).collect();
    let mut rt = runtime(&format!("{lines}$ "));
    let board = rune::clipboard::memory();
    rt.use_clipboard(&board);
    let ctrl_shift = shortcut();
    press(&mut rt, Key::Command('a'), ctrl_shift);
    let text = rt.state.selected_text();
    assert!(text.starts_with("line 0\n"), "{text:?}");
    assert!(text.contains("line 99\n"));
    assert!(text.trim_end().ends_with('$'));
    press(&mut rt, Key::Command('c'), ctrl_shift);
    assert_eq!(
        board.text().as_deref().map(String::as_str),
        Some(text.as_str())
    );
}
