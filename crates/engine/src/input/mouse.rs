//! Mouse reporting: X10 / normal / button-event / any-event tracking in the default,
//! SGR (1006) and URXVT (1015) encodings.

use super::key::push_num;
use super::{InputModes, Mods, MouseEncoding, MouseMode};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
    WheelLeft,
    WheelRight,
    Back,
    Forward,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MouseAction {
    Press,
    Release,
    /// Pointer moved to another cell; `button` is the held button, if any.
    Motion,
}

/// A mouse event in cell coordinates (0-based). Callers report motion only when the cell
/// under the pointer changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MouseEvent {
    pub action: MouseAction,
    pub button: Option<MouseButton>,
    pub col: u16,
    pub row: u16,
    pub mods: Mods,
}

/// Appends the report for `ev` if the active mouse mode wants it. Returns whether anything
/// was written; `false` means the application did not ask for this event and the caller may
/// handle it itself (selection, scrolling).
pub fn encode_mouse(ev: &MouseEvent, modes: &InputModes, out: &mut Vec<u8>) -> bool {
    let wheel = matches!(
        ev.button,
        Some(
            MouseButton::WheelUp
                | MouseButton::WheelDown
                | MouseButton::WheelLeft
                | MouseButton::WheelRight
        )
    );
    let wanted = match (modes.mouse, ev.action) {
        (MouseMode::None, _) => false,
        (_, MouseAction::Release) if wheel => false,
        (MouseMode::X10, action) => action == MouseAction::Press && ev.button.is_some(),
        (_, MouseAction::Press | MouseAction::Release) => ev.button.is_some(),
        (MouseMode::Normal, MouseAction::Motion) => false,
        (MouseMode::ButtonEvent, MouseAction::Motion) => ev.button.is_some(),
        (MouseMode::AnyEvent, MouseAction::Motion) => true,
    };
    if !wanted {
        return false;
    }

    let mut code = match ev.button {
        None => 3,
        Some(MouseButton::Left) => 0,
        Some(MouseButton::Middle) => 1,
        Some(MouseButton::Right) => 2,
        Some(MouseButton::WheelUp) => 64,
        Some(MouseButton::WheelDown) => 65,
        Some(MouseButton::WheelLeft) => 66,
        Some(MouseButton::WheelRight) => 67,
        Some(MouseButton::Back) => 128,
        Some(MouseButton::Forward) => 129,
    };
    if ev.action == MouseAction::Release && modes.mouse_encoding != MouseEncoding::Sgr {
        code = 3;
    }
    if ev.action == MouseAction::Motion {
        code += 32;
    }
    if modes.mouse != MouseMode::X10 {
        for (mod_, bit) in [(Mods::SHIFT, 4), (Mods::ALT, 8), (Mods::CTRL, 16)] {
            if ev.mods.contains(mod_) {
                code |= bit;
            }
        }
    }
    let (x, y) = (u32::from(ev.col) + 1, u32::from(ev.row) + 1);

    match modes.mouse_encoding {
        MouseEncoding::X10 => {
            if code + 32 > 255 || x + 32 > 255 || y + 32 > 255 {
                return false;
            }
            out.extend_from_slice(b"\x1b[M");
            out.extend_from_slice(&[(code + 32) as u8, (x + 32) as u8, (y + 32) as u8]);
        }
        MouseEncoding::Sgr => {
            out.extend_from_slice(b"\x1b[<");
            push_coords(out, code, x, y);
            out.push(if ev.action == MouseAction::Release {
                b'm'
            } else {
                b'M'
            });
        }
        MouseEncoding::Urxvt => {
            out.extend_from_slice(b"\x1b[");
            push_coords(out, code + 32, x, y);
            out.push(b'M');
        }
    }
    true
}

fn push_coords(out: &mut Vec<u8>, code: u32, x: u32, y: u32) {
    push_num(out, code);
    out.push(b';');
    push_num(out, x);
    out.push(b';');
    push_num(out, y);
}
