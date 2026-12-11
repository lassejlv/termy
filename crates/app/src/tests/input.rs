//! Keys and the wheel as other terminals send them, on layouts and devices beyond a US
//! keyboard and a notched mouse.

use rune::PhysicalKeyCode;

use super::*;

/// A key press as a native window delivers it: the physical key, the logical key and the
/// character the key types with no modifiers on the active layout.
fn press_physical(rt: &mut Runtime<Term>, code: PhysicalKeyCode, key: Key, mods: Mods, base: char) {
    let physical = PhysicalInput::Key {
        key: code,
        mods,
        pressed: true,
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
