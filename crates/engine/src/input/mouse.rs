//! Mouse reporting as xterm documents it (ctlseqs, "Mouse Tracking") and Ghostty encodes
//! it: X10 (9), normal (1000), button-event (1002) and any-event (1003) tracking in the
//! default, UTF-8 (1005), SGR (1006), URXVT (1015) and SGR-pixel (1016) encodings, wheels
//! (buttons 4-7) and extra buttons 8-11, plus the wheel's alternate scroll (1007).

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
    /// Button 8.
    Back,
    /// Button 9.
    Forward,
    Button10,
    Button11,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MouseAction {
    Press,
    Release,
    /// The pointer moved; `button` is the held button, if any.
    Motion,
}

/// A mouse event at a cell (0-based) of the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MouseEvent {
    pub action: MouseAction,
    pub button: Option<MouseButton>,
    pub col: u16,
    pub row: u16,
    pub mods: Mods,
    /// Position in device pixels from the top-left corner of the text area (padding
    /// excluded; negative or past the end outside it), for SGR-pixel reports (1016). `None`
    /// reports the cell's top-left pixel from [`InputModes::cell_size`].
    pub pixel: Option<(i32, i32)>,
}

impl MouseEvent {
    /// The position SGR-pixel reports give.
    pub(crate) fn pixels(&self, cell_size: (u16, u16)) -> (i32, i32) {
        self.pixel.unwrap_or_else(|| {
            (
                i32::from(self.col).saturating_mul(i32::from(cell_size.0)),
                i32::from(self.row).saturating_mul(i32::from(cell_size.1)),
            )
        })
    }
}

/// Appends the report for `ev` if the active mouse mode wants it. Returns whether anything
/// was written; `false` means the application did not ask for this event and the caller may
/// handle it itself (selection, scrolling). Report motion when the cell changes, or use
/// [`MouseTracker`], which also handles SGR-pixel motion.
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
        // Wheels have no release.
        (_, MouseAction::Release) if wheel => false,
        (MouseMode::X10, action) => {
            action == MouseAction::Press
                && matches!(
                    ev.button,
                    Some(MouseButton::Left | MouseButton::Middle | MouseButton::Right)
                )
        }
        (_, MouseAction::Press | MouseAction::Release) => ev.button.is_some(),
        (MouseMode::Normal, MouseAction::Motion) => false,
        (MouseMode::ButtonEvent, MouseAction::Motion) => ev.button.is_some(),
        (MouseMode::AnyEvent, MouseAction::Motion) => true,
    };
    if !wanted {
        return false;
    }

    let sgr = matches!(
        modes.mouse_encoding,
        MouseEncoding::Sgr | MouseEncoding::SgrPixels
    );
    let mut code = match ev.button {
        // Only SGR says which button was released.
        _ if ev.action == MouseAction::Release && !sgr => 3,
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
        Some(MouseButton::Button10) => 130,
        Some(MouseButton::Button11) => 131,
    };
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
    let final_byte = if ev.action == MouseAction::Release {
        b'm'
    } else {
        b'M'
    };

    match modes.mouse_encoding {
        MouseEncoding::X10 => {
            if code + 32 > 255 || x + 32 > 255 || y + 32 > 255 {
                return false;
            }
            out.extend_from_slice(b"\x1b[M");
            out.extend_from_slice(&[(code + 32) as u8, (x + 32) as u8, (y + 32) as u8]);
        }
        MouseEncoding::Utf8 => {
            // Each value is one character of up to two bytes: positions up to 2015.
            let values = [code + 32, x + 32, y + 32];
            if values.iter().any(|&v| v > 0x7ff) {
                return false;
            }
            out.extend_from_slice(b"\x1b[M");
            for v in values {
                let c = char::from_u32(v).expect("below the surrogates");
                out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
            }
        }
        MouseEncoding::Sgr => {
            out.extend_from_slice(b"\x1b[<");
            push_coords(out, code, x, y);
            out.push(final_byte);
        }
        MouseEncoding::SgrPixels => {
            let (px, py) = ev.pixels(modes.cell_size);
            out.extend_from_slice(b"\x1b[<");
            push_num(out, code);
            for v in [px, py] {
                out.push(b';');
                if v < 0 {
                    out.push(b'-');
                }
                push_num(out, v.unsigned_abs());
            }
            out.push(final_byte);
        }
        MouseEncoding::Urxvt => {
            out.extend_from_slice(b"\x1b[");
            push_coords(out, code + 32, x, y);
            out.push(b'M');
        }
    }
    true
}

/// [`encode_mouse`] with motion deduplicated: motion is reported only when it reaches
/// another cell, or another pixel under SGR-pixel reporting (1016).
#[derive(Clone, Copy, Debug, Default)]
pub struct MouseTracker {
    /// The last position reported: its cell, or its pixel under SGR-pixel reporting.
    pub last: Option<(i32, i32)>,
}

impl MouseTracker {
    pub fn encode(&mut self, ev: &MouseEvent, modes: &InputModes, out: &mut Vec<u8>) -> bool {
        let at = if modes.mouse_encoding == MouseEncoding::SgrPixels {
            ev.pixels(modes.cell_size)
        } else {
            (i32::from(ev.col), i32::from(ev.row))
        };
        if ev.action == MouseAction::Motion && self.last == Some(at) {
            return false;
        }
        self.last = Some(at);
        encode_mouse(ev, modes, out)
    }
}

/// The wheel when the application reads no mouse reports: under alternate scroll (1007, on
/// by default) on the alternate screen, `lines` up (positive) or down become cursor keys.
/// Returns false when the caller should scroll its own history instead.
pub fn encode_scroll(lines: i32, modes: &InputModes, out: &mut Vec<u8>) -> bool {
    if modes.mouse != MouseMode::None || !modes.alt_screen || !modes.alternate_scroll {
        return false;
    }
    let key = if lines > 0 { b'A' } else { b'B' };
    let intro: &[u8] = if modes.app_cursor { b"\x1bO" } else { b"\x1b[" };
    for _ in 0..lines.unsigned_abs() {
        out.extend_from_slice(intro);
        out.push(key);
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
