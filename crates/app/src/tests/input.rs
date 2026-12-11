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
