//! Keys and the wheel as other terminals send them, on layouts and devices beyond a US
//! keyboard and a notched mouse.

use rune::PhysicalKeyCode;

use super::*;

/// A key press as a native window delivers it: the physical key, the logical key and the
/// character the key types with no modifiers on the active layout.
fn press_physical(rt: &mut Runtime<Term>, code: PhysicalKeyCode, key: Key, mods: Mods, base: char) {
    physical_key(rt, code, key, mods, base, true);
}

fn physical_key(
    rt: &mut Runtime<Term>,
    code: PhysicalKeyCode,
    key: Key,
    mods: Mods,
    base: char,
    pressed: bool,
) {
    let physical = PhysicalInput::Key {
        key: code,
        mods,
        pressed,
        repeat: false,
        text: None,
        consumed_mods: Default::default(),
    };
    rt.physical_key_input(physical, KeyEvent { key, mods }, Some(base));
    rt.frame(FRAME);
}

#[test]
fn control_chords_on_a_non_latin_layout_send_the_us_key() {
    let mut rt = runtime("$ ");
    press_physical(
        &mut rt,
        PhysicalKeyCode::KeyC,
        Key::Command('c'),
        ctrl(),
        'с',
    );
    press_physical(
        &mut rt,
        PhysicalKeyCode::KeyD,
        Key::Command('d'),
        ctrl(),
        'в',
    );
    assert_eq!(
        sent(&mut rt),
        b"\x03\x04",
        "Ctrl+С and Ctrl+В on a Russian layout"
    );
}

#[test]
fn a_wheel_notch_is_one_report_to_an_application_reading_the_mouse() {
    let mut rt = runtime("\x1b[?1000h\x1b[?1006h");
    let (x, y) = cell(&rt, 2, 1);
    rt.wheel_event(WheelEvent::new(0.0, 40.0).ticks(Some(1.0)).at(x, y));
    rt.frame(FRAME);
    rt.wheel_event(WheelEvent::new(0.0, -80.0).ticks(Some(-2.0)).at(x, y));
    rt.frame(FRAME);
    assert_eq!(
        sent(&mut rt),
        b"\x1b[<64;3;2M\x1b[<65;3;2M\x1b[<65;3;2M",
        "one report per notch, as xterm and kitty send"
    );
}

#[test]
fn shift_and_a_trackpad_scroll_history_under_mouse_reporting() {
    let lines: String = (0..100).map(|i| format!("line {i}\r\n")).collect();
    let mut rt = runtime(&format!("{lines}\x1b[?1000h"));
    let (x, y) = cell(&rt, 10, 10);
    let travel = rt.state.metrics.cell_h * 4.0;
    let shift = Mods {
        shift: true,
        ..Mods::default()
    };
    rt.wheel_event(
        WheelEvent::new(travel, 0.0)
            .unrouted_dy(Some(travel))
            .mods(shift)
            .at(x, y),
    );
    rt.frame(FRAME);
    assert!(sent(&mut rt).is_empty());
    assert_eq!(with_terminal(&mut rt, |t| t.display_offset()), 4);
}

#[test]
fn the_input_method_stays_on_while_the_cursor_is_hidden_or_scrolled_away() {
    let lines: String = (0..100).map(|i| format!("line {i}\r\n")).collect();
    let mut rt = runtime(&format!("{lines}$ \x1b[?25l"));
    assert!(rt.state.screen.caret.is_none());
    assert!(
        rt.find("ime").is_some(),
        "an application that hides the cursor still gets composed text"
    );
    rt.ime(Ime::Preedit("ka".to_owned(), None, Vec::new()));
    rt.frame(FRAME);
    assert!(rt.find("preedit").is_some(), "and sees the composition");
    rt.ime(Ime::Commit("か".to_owned()));
    rt.frame(FRAME);
    assert_eq!(sent(&mut rt), "か".as_bytes());
    feed(&mut rt, "\x1b[?25h");
    let (x, y) = cell(&rt, 10, 10);
    let dy = rt.state.metrics.cell_h * 30.0;
    rt.wheel_event(WheelEvent::new(0.0, dy).at(x, y));
    rt.frame(FRAME);
    assert!(
        rt.state.screen.caret.is_none(),
        "the cursor is below the view"
    );
    assert!(rt.find("ime").is_some());
}

#[test]
fn copy_and_paste_chords_work_on_a_non_latin_layout() {
    let mut rt = runtime("привет мир");
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    drag(&mut rt, (0, 0), (5, 0));
    let ctrl_shift = Mods {
        shift: true,
        ..ctrl()
    };
    press_physical(
        &mut rt,
        PhysicalKeyCode::KeyC,
        Key::Command('c'),
        ctrl_shift,
        'с',
    );
    assert_eq!(
        clipboard.text().as_deref().map(String::as_str),
        Some("привет")
    );
    press_physical(
        &mut rt,
        PhysicalKeyCode::KeyV,
        Key::Command('v'),
        ctrl_shift,
        'м',
    );
    rt.frame(FRAME);
    assert_eq!(sent(&mut rt), "привет".as_bytes());
}

#[test]
fn releases_of_keys_the_window_kept_are_not_reported() {
    let mut rt = runtime("\x1b[>3u");
    let ctrl_shift = Mods {
        shift: true,
        ..ctrl()
    };
    let copy = |rt: &mut Runtime<Term>, pressed| {
        physical_key(
            rt,
            PhysicalKeyCode::KeyC,
            Key::Command('c'),
            ctrl_shift,
            'c',
            pressed,
        );
    };
    copy(&mut rt, true);
    copy(&mut rt, false);
    assert!(
        sent(&mut rt).is_empty(),
        "the copy chord's release stays with the window"
    );
    let a = |rt: &mut Runtime<Term>, pressed| {
        physical_key(
            rt,
            PhysicalKeyCode::KeyA,
            text("a"),
            Mods::default(),
            'a',
            pressed,
        );
    };
    a(&mut rt, true);
    a(&mut rt, false);
    assert_eq!(
        sent(&mut rt),
        b"a\x1b[97;1:3u",
        "an unbound key reports both"
    );
    let find = Mods {
        shift: true,
        ..ctrl()
    };
    physical_key(
        &mut rt,
        PhysicalKeyCode::KeyF,
        Key::Command('f'),
        find,
        'f',
        true,
    );
    a(&mut rt, true);
    physical_key(
        &mut rt,
        PhysicalKeyCode::KeyF,
        Key::Command('f'),
        find,
        'f',
        false,
    );
    a(&mut rt, false);
    assert!(sent(&mut rt).is_empty(), "keys typed into the search bar");
    assert_eq!(rt.state.search.as_ref().map(|s| s.text.as_str()), Some("a"));
}

#[test]
fn focus_and_mouse_reports_leave_a_scrolled_back_view_where_it_is() {
    let lines: String = (0..100).map(|i| format!("line {i}\r\n")).collect();
    let mut rt = runtime(&format!("{lines}\x1b[?1004h\x1b[?1000h\x1b[?1006h"));
    let (x, y) = cell(&rt, 2, 1);
    let shift = Mods {
        shift: true,
        ..Mods::default()
    };
    let dy = rt.state.metrics.cell_h * 5.0;
    rt.wheel_event(WheelEvent::new(0.0, dy).mods(shift).at(x, y));
    rt.frame(FRAME);
    let offset = |rt: &mut Runtime<Term>| with_terminal(rt, |t| t.display_offset());
    assert_eq!(offset(&mut rt), 5);
    rt.window_focus(false);
    rt.frame(FRAME);
    rt.window_focus(true);
    rt.frame(FRAME);
    rt.pointer_down(x, y);
    rt.frame(FRAME);
    rt.pointer_up(x, y);
    rt.frame(FRAME);
    assert_eq!(sent(&mut rt), b"\x1b[O\x1b[I\x1b[<0;3;2M\x1b[<0;3;2m");
    assert_eq!(offset(&mut rt), 5, "reports don't move the view");
    press(&mut rt, text("x"), Mods::default());
    assert_eq!(offset(&mut rt), 0, "typing does");
}
