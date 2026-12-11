//! The pointer over the terminal: selection with the mouse (click-drag, double-click words,
//! triple-click lines), middle-click paste of the primary selection, mouse reports when the
//! application asks for them (Shift forces selection), and the wheel.

use rune::{Drag, Mods as RuneMods, Phase, PointerButton, PointerEvent, Tx, WheelEvent};
use termy_engine::{
    Key, KeyEvent, Mods, MouseAction, MouseButton, MouseEvent, MouseMode, encode_key, encode_mouse,
};

use crate::app::{Term, View, on_paste};
use crate::selection::Unit;

/// Lines one notch of a mouse wheel scrolls.
const NOTCH_LINES: f32 = 3.0;

#[derive(Default)]
pub struct Pointer {
    /// The button whose press the application was sent.
    reported: Option<MouseButton>,
    /// The cell the last report was for.
    last: Option<(u16, u16)>,
    /// Wheel travel short of a whole line, in lines.
    wheel: f32,
}

fn mods(m: RuneMods) -> Mods {
    let mut out = Mods::NONE;
    for (held, bit) in [
        (m.shift, Mods::SHIFT),
        (m.alt, Mods::ALT),
        (m.ctrl, Mods::CTRL),
        (m.logo, Mods::SUPER),
    ] {
        if held {
            out |= bit;
        }
    }
    out
}

impl Term {
    fn cell_at(&self, x: f32, y: f32) -> (u16, u16) {
        self.metrics.cell_at(x, y, self.size.0, self.size.1)
    }

    /// Sends a mouse report if the application asked for this kind; false otherwise.
    fn report(
        &mut self,
        action: MouseAction,
        button: Option<MouseButton>,
        (col, row): (u16, u16),
        mods: Mods,
    ) -> bool {
        if self.modes.mouse == MouseMode::None {
            return false;
        }
        let ev = MouseEvent {
            action,
            button,
            col,
            row,
            mods,
        };
        let mut sent = false;
        self.send_with(|modes, out| sent = encode_mouse(&ev, modes, out));
        sent
    }
}

pub fn on_drag(s: &mut Term, d: &mut Drag, tx: &mut Tx) {
    tx.instant();
    let button = match tx.button() {
        PointerButton::Primary => MouseButton::Left,
        PointerButton::Middle => MouseButton::Middle,
        PointerButton::Secondary => MouseButton::Right,
        _ => return,
    };
    let cell = s.cell_at(d.x, d.y);
    let held = d.press_mods();
    let m = mods(held);
    match d.phase {
        Phase::Down => {
            s.touch(tx);
            s.pointer.reported = None;
            if !held.shift && s.report(MouseAction::Press, Some(button), cell, m) {
                s.pointer.reported = Some(button);
                s.pointer.last = Some(cell);
                return;
            }
            match button {
                MouseButton::Left => {
                    if let Some(at) = s.point(cell.0, cell.1) {
                        s.select_start(at, Unit::from_clicks(d.clicks));
                    }
                }
                MouseButton::Middle => tx.read_primary_selection(|s: &mut Term, text, tx| {
                    if let Some(text) = text {
                        on_paste(s, &text, tx);
                    }
                }),
                _ => {}
            }
        }
        Phase::Move => {
            if let Some(b) = s.pointer.reported {
                if s.pointer.last != Some(cell) {
                    s.pointer.last = Some(cell);
                    s.report(MouseAction::Motion, Some(b), cell, m);
                }
                tx.live_only();
                return;
            }
            if button == MouseButton::Left
                && let Some(at) = s.point(cell.0, cell.1)
            {
                s.select_extend(at);
            }
        }
        Phase::Up => {
            if let Some(b) = s.pointer.reported.take() {
                s.report(MouseAction::Release, Some(b), cell, m);
                tx.live_only();
                return;
            }
            if button == MouseButton::Left && s.selection.is_some_and(|sel| sel.span.is_some()) {
                let text = s.selected_text();
                tx.offer_primary_selection(move |_: &Term| text.clone());
            }
        }
    }
}

/// Pointer motion with no button held, reported in any-event mode (1003).
pub fn on_hover(s: &mut Term, p: PointerEvent, tx: &mut Tx) {
    tx.live_only();
    if p.pressing {
        return;
    }
    let cell = s.cell_at(p.x, p.y);
    if s.pointer.last != Some(cell) {
        s.pointer.last = Some(cell);
        s.report(MouseAction::Motion, None, cell, mods(tx.mods()));
    }
}

/// The wheel: reports to an application that asked for the mouse (Shift scrolls instead),
/// arrow keys on the alternate screen (as xterm's alternate scroll), history otherwise.
pub fn on_wheel(s: &mut Term, ev: WheelEvent, tx: &mut Tx) -> bool {
    tx.instant();
    let lines = match ev.ticks {
        Some(ticks) => ticks * NOTCH_LINES,
        None => ev.dy / s.metrics.cell_h,
    };
    s.pointer.wheel += lines;
    let n = s.pointer.wheel.trunc();
    s.pointer.wheel -= n;
    let n = n as isize;
    if n == 0 {
        tx.live_only();
        return true;
    }
    let cell = s.cell_at(ev.x, ev.y);
    let m = mods(ev.mods);
    if s.modes.mouse != MouseMode::None && !ev.mods.shift {
        let button = if n > 0 {
            MouseButton::WheelUp
        } else {
            MouseButton::WheelDown
        };
        for _ in 0..n.unsigned_abs() {
            s.report(MouseAction::Press, Some(button), cell, m);
        }
    } else if s.modes.alt_screen {
        let key = KeyEvent::new(if n > 0 { Key::Up } else { Key::Down }, Mods::NONE);
        s.send_with(|modes, out| {
            for _ in 0..n.unsigned_abs() {
                encode_key(&key, modes, out);
            }
        });
    } else {
        s.refresh(View::By(n), false);
    }
    true
}
