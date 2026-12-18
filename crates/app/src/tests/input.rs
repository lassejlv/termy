//! Keys, pastes, the input method, focus and the wheel, as other terminals send them, on
//! layouts and devices beyond a US keyboard and a notched mouse.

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
    assert!(rt.state.pane().screen.caret.is_none());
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
        rt.state.pane().screen.caret.is_none(),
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
    let ctrl_shift = shortcut();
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
    let ctrl_shift = shortcut();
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
    let find = shortcut();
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
    assert_eq!(
        rt.state.pane().search.as_ref().map(|s| s.text.as_str()),
        Some("a")
    );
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

#[test]
fn typed_keys_reach_the_shell() {
    let mut rt = runtime("$ ");
    press(&mut rt, text("l"), Mods::default());
    press(
        &mut rt,
        text("S"),
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    press(&mut rt, Key::Enter, Mods::default());
    press(&mut rt, Key::Tab, Mods::default());
    press(&mut rt, Key::Backspace, Mods::default());
    assert_eq!(sent(&mut rt), b"lS\r\t\x7f");
}

#[test]
fn control_and_alt_chords_encode_as_xterm_does() {
    let mut rt = runtime("$ ");
    press(&mut rt, Key::Command('c'), ctrl());
    press(
        &mut rt,
        text("b"),
        Mods {
            alt: true,
            ..Mods::default()
        },
    );
    press(
        &mut rt,
        Key::Up,
        Mods {
            ctrl: true,
            ..ctrl()
        },
    );
    assert_eq!(sent(&mut rt), b"\x03\x1bb\x1b[1;5A");
}

#[test]
fn cursor_keys_follow_application_cursor_mode() {
    let mut rt = runtime("$ ");
    press(&mut rt, Key::Up, Mods::default());
    feed(&mut rt, "\x1b[?1h");
    press(&mut rt, Key::Up, Mods::default());
    assert_eq!(sent(&mut rt), b"\x1b[A\x1bOA");
}

#[test]
fn kitty_keyboard_protocol_reports_releases() {
    let mut rt = runtime("\x1b[>3u");
    press(&mut rt, text("a"), Mods::default());
    rt.key_up(KeyEvent {
        key: text("a"),
        mods: Mods::default(),
    });
    rt.frame(FRAME);
    assert_eq!(sent(&mut rt), b"a\x1b[97;1:3u");
}

#[test]
fn paste_is_bracketed_when_the_app_asks() {
    let mut rt = runtime("\x1b[?2004h");
    rt.paste("echo one\necho two");
    rt.frame(FRAME);
    assert_eq!(sent(&mut rt), b"\x1b[200~echo one\recho two\x1b[201~");
}

#[test]
fn the_paste_shortcut_and_middle_click_paste() {
    let mut rt = runtime("$ ");
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    clipboard.set_text("make\n");
    press(&mut rt, Key::Command('v'), shortcut());
    rt.frame(FRAME);
    assert_eq!(sent(&mut rt), b"make\r");
    clipboard.set_primary_text("from primary");
    let (x, y) = cell(&rt, 5, 5);
    rt.button_down(x, y, rune::PointerButton::Middle);
    rt.frame(FRAME);
    rt.button_up(x, y, rune::PointerButton::Middle);
    rt.frame(FRAME);
    rt.frame(FRAME);
    assert_eq!(sent(&mut rt), b"from primary");
}

#[test]
fn input_method_commits_are_typed() {
    let mut rt = runtime("$ ");
    rt.ime(Ime::Preedit("ka".to_owned(), None, Vec::new()));
    rt.frame(FRAME);
    assert_eq!(rt.state.preedit.as_deref(), Some("ka"));
    assert!(
        rt.find("preedit").is_some(),
        "the composition is drawn at the cursor"
    );
    rt.ime(Ime::Commit("か".to_owned()));
    rt.frame(FRAME);
    assert_eq!(sent(&mut rt), "か".as_bytes());
    assert!(rt.state.preedit.is_none());
}

#[test]
fn focus_changes_are_reported_when_asked() {
    let mut rt = runtime("\x1b[?1004h");
    rt.window_focus(false);
    rt.frame(FRAME);
    rt.window_focus(true);
    rt.frame(FRAME);
    assert_eq!(sent(&mut rt), b"\x1b[O\x1b[I");
}

#[test]
fn the_wheel_scrolls_history_on_the_primary_screen() {
    let lines: String = (0..100).map(|i| format!("line {i}\r\n")).collect();
    let mut rt = runtime(&lines);
    let (x, y) = cell(&rt, 10, 10);
    let cell_h = rt.state.metrics.cell_h;
    rt.wheel_event(WheelEvent::new(0.0, cell_h * 5.0).at(x, y));
    rt.frame(FRAME);
    assert_eq!(with_terminal(&mut rt, |t| t.display_offset()), 5);
    press(&mut rt, text("x"), Mods::default());
    assert_eq!(
        with_terminal(&mut rt, |t| t.display_offset()),
        0,
        "typing returns to the bottom"
    );
}

#[test]
fn the_wheel_sends_arrows_on_the_alternate_screen() {
    let mut rt = runtime("\x1b[?1049h");
    let (x, y) = cell(&rt, 10, 10);
    let cell_h = rt.state.metrics.cell_h;
    rt.wheel_event(WheelEvent::new(0.0, cell_h * 2.0).at(x, y));
    rt.frame(FRAME);
    assert_eq!(sent(&mut rt), b"\x1b[A\x1b[A");
}

#[test]
fn shift_page_up_pages_through_history() {
    let lines: String = (0..100).map(|i| format!("line {i}\r\n")).collect();
    let mut rt = runtime(&lines);
    press(
        &mut rt,
        Key::PageUp,
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    assert_eq!(with_terminal(&mut rt, |t| t.display_offset()), 23);
    assert!(sent(&mut rt).is_empty());
}

#[test]
fn lone_modifiers_reach_kittys_report_all_keys() {
    let mut rt = runtime("$ ");
    let shift = |pressed| KeyEvent {
        key: Key::Modifier {
            modifier: Modifier::ShiftLeft,
            pressed,
        },
        mods: Mods {
            shift: pressed,
            ..Mods::default()
        },
    };
    rt.key(shift(true));
    rt.frame(FRAME);
    assert!(
        sent(&mut rt).is_empty(),
        "legacy mode sends nothing for Shift alone"
    );
    feed(&mut rt, "\x1b[>8u");
    rt.key(shift(true));
    rt.frame(FRAME);
    assert_eq!(sent(&mut rt), b"\x1b[57441;2u");
}

#[test]
fn clear_screen_keeps_the_prompt_line_at_the_top() {
    let lines: String = (0..100).map(|i| format!("line {i}\r\n")).collect();
    let mut rt = runtime(&format!("{lines}$ make"));
    let ctrl_shift = shortcut();
    press(&mut rt, Key::Command('k'), ctrl_shift);
    assert_eq!(with_terminal(&mut rt, |t| t.history_len()), 0);
    let top = with_terminal(&mut rt, |t| t.text());
    assert!(top.starts_with("$ make"), "{top:?}");
    assert!(
        sent(&mut rt).is_empty(),
        "ctrl+shift+k stays with the window"
    );
}

#[test]
fn keys_a_program_defined_with_decudk_send_its_strings_when_allowed() {
    let shift = Mods {
        shift: true,
        ..Mods::default()
    };
    let define = "\x1bP0;1|17/6C730D\x1b\\";
    let mut rt = runtime(define);
    sent(&mut rt);
    press(&mut rt, Key::Function(6), shift);
    assert_eq!(sent(&mut rt), b"\x1b[17;2~", "not allowed by default");
    rt.state.config.security.allow_udk = true;
    let policy = rt.state.config.security;
    rt.state
        .pane_mut()
        .backend
        .with_terminal(|t| t.set_security_policy(policy));
    feed(&mut rt, define);
    press(&mut rt, Key::Function(6), shift);
    assert_eq!(sent(&mut rt), b"ls\r");
}

fn option() -> Mods {
    Mods {
        alt: true,
        ..Mods::default()
    }
}

fn command() -> Mods {
    Mods {
        logo: true,
        cmd: true,
        ..Mods::default()
    }
}

fn mac(output: &str) -> Runtime<Term> {
    let mut rt = runtime(output);
    rt.set_key_platform(rune::KeyPlatform::Mac);
    rt
}

#[test]
fn macos_text_editing_chords_send_what_a_shell_binds() {
    let mut rt = mac("$ ");
    press(&mut rt, Key::Left, option());
    press(&mut rt, Key::Right, option());
    assert_eq!(sent(&mut rt), b"\x1bb\x1bf", "Option+←/→ move by word");
    press(&mut rt, Key::Backspace, command());
    assert_eq!(
        sent(&mut rt),
        b"\x15",
        "Cmd+Delete deletes to the line's start"
    );
    press(&mut rt, Key::Left, command());
    press(&mut rt, Key::Right, command());
    assert_eq!(sent(&mut rt), b"\x01\x05", "Cmd+←/→ go to the line's ends");
    press(&mut rt, Key::Backspace, option());
    assert_eq!(sent(&mut rt), b"\x1b\x7f", "Option+Delete deletes a word");
}

#[test]
fn macos_text_editing_leaves_other_chords_alone() {
    let mut rt = mac("$ ");
    let shift_option = Mods {
        shift: true,
        ..option()
    };
    press(&mut rt, Key::Left, shift_option);
    press(&mut rt, Key::Left, Mods::default());
    press(&mut rt, Key::Backspace, Mods::default());
    press(
        &mut rt,
        Key::Right,
        Mods {
            alt: true,
            ..command()
        },
    );
    assert_eq!(sent(&mut rt), b"\x1b[1;4D\x1b[D\x7f\x1b[1;11C");
}

#[test]
fn option_still_types_the_layouts_characters_on_macos() {
    let mut rt = mac("$ ");
    press_physical(&mut rt, PhysicalKeyCode::KeyA, text("å"), option(), 'a');
    assert_eq!(sent(&mut rt), "å".as_bytes(), "Option types å");
    press_physical(&mut rt, PhysicalKeyCode::KeyB, text("b"), option(), 'b');
    assert_eq!(sent(&mut rt), b"\x1bb", "Option as Alt sends Meta+B");
}

#[test]
fn macos_text_editing_chords_reach_kitty_applications_as_the_same_chords() {
    let mut rt = mac("\x1b[>1u");
    press(&mut rt, Key::Left, option());
    press(&mut rt, Key::Backspace, command());
    assert_eq!(sent(&mut rt), b"\x1b[98;3u\x1b[117;5u");
}

#[test]
fn other_platforms_keep_xterm_alt_and_super_keys() {
    let mut rt = runtime("$ ");
    rt.set_key_platform(rune::KeyPlatform::Linux);
    press(&mut rt, Key::Left, option());
    press(
        &mut rt,
        Key::Backspace,
        Mods {
            logo: true,
            ..Mods::default()
        },
    );
    assert_eq!(sent(&mut rt), b"\x1b[1;3D\x7f");
}
