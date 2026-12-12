//! Mouse protocol details: pixel positions (1016), motion deduplication, the sideways wheel,
//! alternate scroll (1007), Shift under XTSHIFTESCAPE, copy on select, the wheel's lines and
//! clicks a shell prompt takes (OSC 133 click_events).

use super::*;

fn shift() -> Mods {
    Mods {
        shift: true,
        ..Mods::default()
    }
}

#[test]
fn locator_buttons_replace_selection_and_legacy_reports() {
    let mut rt = runtime("\x1b[?1000h\x1b[1'z\x1b[1;3'{");
    click(&mut rt, (4, 2), 1);
    assert_eq!(sent(&mut rt), b"\x1b[2;4;3;5;1&w\x1b[3;0;3;5;1&w");
    assert!(rt.state.selection().is_none());
}

#[test]
fn a_program_can_highlight_the_drag_and_get_the_end_coordinates() {
    let mut rt = runtime("text\x1b[?1001h");
    let (x, y) = cell(&rt, 4, 2);
    rt.pointer_down(x, y);
    rt.frame(FRAME);
    sent(&mut rt);
    feed(&mut rt, "\x1b[1;5;3;1;11T");
    let (x, y) = cell(&rt, 6, 3);
    rt.pointer_move(x, y);
    rt.frame(FRAME);
    assert_eq!(
        with_terminal(&mut rt, |t| t.mouse_highlight_range()),
        Some(((4, 2), (6, 3)))
    );
    rt.pointer_up(x, y);
    rt.frame(FRAME);
    assert_eq!(sent(&mut rt), b"\x1b[T%#'$'$");
    assert_eq!(with_terminal(&mut rt, |t| t.mouse_highlight_range()), None);
}

#[test]
fn sgr_pixel_reports_give_device_pixels_from_the_text_area() {
    let mut rt = runtime("\x1b[?1003h\x1b[?1016h");
    let (x, y) = cell(&rt, 4, 2);
    let m = rt.state.metrics;
    let scale = rt.state.scale;
    let px = |v: f32, pad: f32| ((v - pad) * scale).floor() as i32;
    rt.pointer_move(x, y);
    rt.frame(FRAME);
    rt.pointer_move(x + 1.0, y);
    rt.frame(FRAME);
    let expected = format!(
        "\x1b[<35;{};{}M\x1b[<35;{};{}M",
        px(x, m.pad[0]),
        px(y, m.pad[1] + rt.state.area_top),
        px(x + 1.0, m.pad[0]),
        px(y, m.pad[1] + rt.state.area_top)
    );
    assert_eq!(String::from_utf8(sent(&mut rt)).unwrap(), expected);
}

#[test]
fn motion_within_a_cell_is_reported_once() {
    let mut rt = runtime("\x1b[?1003h\x1b[?1006h");
    let (x, y) = cell(&rt, 4, 2);
    for dx in [0.0, 1.0, 2.0] {
        rt.pointer_move(x + dx, y);
        rt.frame(FRAME);
    }
    assert_eq!(sent(&mut rt), b"\x1b[<35;5;3M");
}

#[test]
fn horizontal_notches_keep_their_count_and_pixel_motion_keeps_its_remainder() {
    let mut rt = runtime("\x1b[?1000h\x1b[?1006h");
    let (x, y) = cell(&rt, 2, 1);
    let half = rt.state.metrics.cell_w / 2.0;
    let pixels = WheelEvent::new(half, 0.0).precise(true).at(x, y);
    rt.wheel_event(pixels);
    rt.frame(FRAME);
    assert!(sent(&mut rt).is_empty());
    for ticks in [-1.0, 1.0] {
        rt.wheel_event(
            WheelEvent::new(120.0 * ticks, 0.0)
                .notch(true)
                .ticks(Some(0.0))
                .ticks_x(Some(ticks))
                .at(x, y),
        );
        rt.frame(FRAME);
    }
    assert_eq!(sent(&mut rt), b"\x1b[<67;3;2M\x1b[<66;3;2M");
    rt.wheel_event(pixels);
    rt.frame(FRAME);
    assert_eq!(sent(&mut rt), b"\x1b[<66;3;2M");
}

#[test]
fn alternate_scroll_scales_only_vertical_notches() {
    let mut rt = runtime("\x1b[?1049h\x1b[?1007h");
    rt.state.config.mouse.scroll_multiplier = 5.0;
    let (x, y) = cell(&rt, 2, 1);
    rt.wheel_event(
        WheelEvent::new(120.0, 0.0)
            .ticks(Some(0.0))
            .ticks_x(Some(1.0))
            .at(x, y),
    );
    rt.frame(FRAME);
    assert!(sent(&mut rt).is_empty());
    rt.wheel_event(
        WheelEvent::new(0.0, 120.0)
            .ticks(Some(1.0))
            .ticks_x(Some(0.0))
            .at(x, y),
    );
    rt.frame(FRAME);
    assert_eq!(sent(&mut rt), b"\x1b[A".repeat(5));
}

#[test]
fn the_sideways_wheel_reports_buttons_6_and_7() {
    let mut rt = runtime("\x1b[?1000h\x1b[?1006h");
    let (x, y) = cell(&rt, 2, 1);
    let w = rt.state.metrics.cell_w;
    rt.wheel_event(WheelEvent::new(w, 0.0).at(x, y));
    rt.frame(FRAME);
    rt.wheel_event(WheelEvent::new(-w, 0.0).at(x, y));
    rt.frame(FRAME);
    assert_eq!(sent(&mut rt), b"\x1b[<66;3;2M\x1b[<67;3;2M");
}

#[test]
fn alternate_scroll_off_leaves_the_wheel_to_the_window() {
    let mut rt = runtime("\x1b[?1049h\x1b[?1007l");
    let (x, y) = cell(&rt, 10, 10);
    let cell_h = rt.state.metrics.cell_h;
    rt.wheel_event(WheelEvent::new(0.0, cell_h * 2.0).at(x, y));
    rt.frame(FRAME);
    assert!(sent(&mut rt).is_empty());
}

#[test]
fn shift_reaches_an_application_that_asked_for_it() {
    let mut rt = runtime("\x1b[?1000h\x1b[?1006h");
    let (x, y) = cell(&rt, 2, 1);
    let wheel = |rt: &mut Runtime<Term>| {
        rt.wheel_event(
            WheelEvent::new(0.0, 40.0)
                .ticks(Some(1.0))
                .mods(shift())
                .at(x, y),
        );
        rt.frame(FRAME);
    };
    wheel(&mut rt);
    assert!(sent(&mut rt).is_empty(), "Shift scrolls by default");
    feed(&mut rt, "\x1b[>1s");
    wheel(&mut rt);
    assert_eq!(sent(&mut rt), b"\x1b[<68;3;2M");
}

#[test]
fn copy_on_select_copies_without_a_toast() {
    let mut rt = runtime_with("hello world\r\n", |s| {
        s.config.selection.copy_on_select = true;
    });
    let board = rune::clipboard::memory();
    rt.use_clipboard(&board);
    drag(&mut rt, (0, 0), (4, 0));
    assert_eq!(board.text().as_deref().map(String::as_str), Some("hello"));
    assert!(rt.state.notice.is_none(), "copying never shows a toast");
}

#[test]
fn a_notch_scrolls_the_configured_lines() {
    let lines: String = (0..100).map(|i| format!("line {i}\r\n")).collect();
    let mut rt = runtime_with(&lines, |s| s.config.mouse.scroll_multiplier = 5.0);
    let (x, y) = cell(&rt, 10, 10);
    rt.wheel_event(WheelEvent::new(0.0, 40.0).ticks(Some(1.0)).at(x, y));
    rt.frame(FRAME);
    assert_eq!(with_terminal(&mut rt, |t| t.display_offset()), 5);
}

#[test]
fn the_scrollbar_shows_while_scrolled_back_and_drags_the_view() {
    let lines: String = (0..200).map(|i| format!("line {i}\r\n")).collect();
    let mut rt = runtime(&lines);
    assert!(rt.find("scrollbar").is_none(), "at the bottom");
    let (x, y) = cell(&rt, 10, 10);
    rt.wheel_event(WheelEvent::new(0.0, rt.state.metrics.cell_h * 5.0).at(x, y));
    rt.frame(FRAME);
    let (bx, by) = rt.find("scrollbar").expect("scrolled back");
    rt.pointer_down(bx, by);
    rt.frame(FRAME);
    rt.pointer_move(bx, 2.0);
    rt.frame(FRAME);
    rt.pointer_up(bx, 2.0);
    rt.frame(FRAME);
    let history = with_terminal(&mut rt, |t| t.history_len());
    assert_eq!(
        with_terminal(&mut rt, |t| t.display_offset()),
        history,
        "the top"
    );
}

#[test]
fn a_plain_click_at_a_prompt_that_takes_clicks_moves_the_shells_cursor() {
    let mut rt = runtime("\x1b]133;A;click_events=1\x07$ echo hi");
    sent(&mut rt);
    click(&mut rt, (3, 0), 1);
    assert_eq!(
        sent(&mut rt),
        b"\x1b[<0;4;1M",
        "an SGR press where the click was"
    );
    assert!(rt.state.selection().is_none(), "the click selects nothing");
    click(&mut rt, (3, 0), 2);
    assert!(
        !String::from_utf8_lossy(&sent(&mut rt)).contains("\x1b[<0;4;1M\x1b[<0;4;1M"),
        "a double click selects a word instead"
    );
    let mut rt = runtime("\x1b]133;A\x07$ echo hi");
    sent(&mut rt);
    click(&mut rt, (3, 0), 1);
    assert!(
        sent(&mut rt).is_empty(),
        "a prompt that didn't ask for clicks gets none"
    );
}
