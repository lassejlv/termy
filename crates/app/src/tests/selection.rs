//! Selection and copy: what is selected stays on its text, and the copied text matches what is
//! drawn selected.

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
