//! The pointer over the terminal: selection with the mouse (click-drag, double-click words,
//! triple-click lines, scrolling history while dragged past an edge), middle-click paste of the
//! primary selection, OSC 8 links (underlined under the pointer, opened by Ctrl/⌘+click), mouse
//! reports when the application asks for them (Shift forces selection), and the wheel.

use std::time::Duration;

use rune::{Drag, Mods as RuneMods, Phase, PointerButton, PointerEvent, Tx, WheelEvent};
use termy_engine::{
    CellFlags, Hyperlink, Key, KeyEvent, LineSize, Mods, MouseAction, MouseButton, MouseEvent,
    MouseMode, SelectionMode, encode_key, encode_mouse,
};

use crate::app::{Term, View, on_paste};

/// Lines one notch of a mouse wheel scrolls through history or sends as arrow keys; an
/// application reading the mouse gets one wheel report per notch instead, as from xterm.
const NOTCH_LINES: f32 = 3.0;
/// How often a selection dragged past the top or bottom scrolls, and its most lines a step.
const AUTOSCROLL_EVERY: Duration = Duration::from_millis(50);
const AUTOSCROLL_MAX: f32 = 8.0;
/// Link schemes a Ctrl/⌘+click hands to the platform's opener.
const OPENABLE: [&str; 5] = ["http://", "https://", "mailto:", "ftp://", "file://"];

#[derive(Default)]
pub struct Pointer {
    /// The button whose press the application was sent.
    reported: Option<MouseButton>,
    /// The cell the last report was for.
    last: Option<(u16, u16)>,
    /// Wheel travel short of a whole line, in lines.
    wheel: f32,
    /// The cell under the pointer while no button is held.
    hovered: Option<(u16, u16)>,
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
    /// The cell under a point; on a double-width or double-height row, the cell drawn there
    /// (every cell of such a row is two columns wide).
    fn cell_at(&mut self, x: f32, y: f32) -> (u16, u16) {
        let (cols, rows) = self.pane().size;
        let (col, row) = self.metrics.cell_at(x, y, cols, rows);
        let double = self.pane_mut().backend.with_terminal(|t| {
            t.try_viewport_row(row)
                .is_some_and(|r| r.line_size() != LineSize::Single)
        });
        (if double == Some(true) { col / 2 } else { col }, row)
    }

    /// The OSC 8 link of viewport cell `(col, row)`.
    fn link_at(&mut self, (col, row): (u16, u16)) -> Option<Hyperlink> {
        self.pane_mut()
            .backend
            .with_terminal(|t| {
                let cell = t.try_viewport_row(row)?.cell(col);
                cell.flags()
                    .contains(CellFlags::HYPERLINK)
                    .then(|| t.hyperlink(&cell).cloned())?
            })
            .flatten()
    }

    /// Lines to scroll a selection dragged to `y`: positive above the grid (back in history),
    /// negative below it, more the further out; 0 inside or when there is nowhere to go.
    fn autoscroll(&mut self, y: f32) -> isize {
        let m = self.metrics;
        let (top, bottom) = (
            m.pad[1],
            m.pad[1] + f32::from(self.pane().size.1) * m.cell_h,
        );
        let lines = if y < top {
            1.0 + ((top - y) / m.cell_h).floor()
        } else if y > bottom {
            -(1.0 + ((y - bottom) / m.cell_h).floor())
        } else {
            return 0;
        };
        let room = self
            .pane_mut()
            .backend
            .with_terminal(|t| (t.display_offset(), t.history_len()));
        match room {
            Some((offset, history))
                if (lines > 0.0 && offset < history) || (lines < 0.0 && offset > 0) =>
            {
                lines.clamp(-AUTOSCROLL_MAX, AUTOSCROLL_MAX) as isize
            }
            _ => 0,
        }
    }

    /// Sends a mouse report if the application asked for this kind; false otherwise.
    fn report(
        &mut self,
        action: MouseAction,
        button: Option<MouseButton>,
        (col, row): (u16, u16),
        mods: Mods,
    ) -> bool {
        if self.pane().modes.mouse == MouseMode::None {
            return false;
        }
        let ev = MouseEvent {
            action,
            button,
            col,
            row,
            mods,
            pixel: None,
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
            let id = s.pane().id;
            s.set_focus(id);
            s.pane_mut().pointer.reported = None;
            if button == MouseButton::Left
                && held.cmd
                && let Some(link) = s.link_at(cell)
            {
                open(&link, tx);
                return;
            }
            if !held.shift && s.report(MouseAction::Press, Some(button), cell, m) {
                let pointer = &mut s.pane_mut().pointer;
                pointer.reported = Some(button);
                pointer.last = Some(cell);
                return;
            }
            match button {
                MouseButton::Left => {
                    let mode = match d.clicks {
                        0 | 1 if held.alt => SelectionMode::Block,
                        0 | 1 => SelectionMode::Simple,
                        2 => SelectionMode::Word,
                        _ => SelectionMode::Line,
                    };
                    if let Some(at) = s.point(cell.0, cell.1) {
                        s.select_start(at, mode);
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
            if let Some(b) = s.pane().pointer.reported {
                if s.pane().pointer.last != Some(cell) {
                    s.pane_mut().pointer.last = Some(cell);
                    s.report(MouseAction::Motion, Some(b), cell, m);
                }
                tx.live_only();
                return;
            }
            if button != MouseButton::Left || s.selection().is_none() {
                return;
            }
            let lines = s.autoscroll(d.y);
            if lines != 0 {
                s.refresh(View::By(lines), false);
                tx.drag_repeat_after(AUTOSCROLL_EVERY);
            }
            if let Some(at) = s.point(cell.0, cell.1) {
                s.select_extend(at);
            }
        }
        Phase::Up => {
            if let Some(b) = s.pane_mut().pointer.reported.take() {
                s.report(MouseAction::Release, Some(b), cell, m);
                tx.live_only();
                return;
            }
            if button == MouseButton::Left && s.selection().is_some_and(|sel| sel.range().is_some())
            {
                let text = s.selected_text();
                tx.offer_primary_selection(move |_: &Term| text.clone());
            }
        }
    }
}

/// Pointer motion with no button held: the link under it, and reports in any-event mode
/// (1003). Only a change of hovered link redraws anything.
pub fn on_move(s: &mut Term, p: PointerEvent, tx: &mut Tx) {
    let cell = s.cell_at(p.x, p.y);
    if p.pressing || s.pane().pointer.hovered == Some(cell) {
        tx.live_only();
        return;
    }
    s.pane_mut().pointer.hovered = Some(cell);
    if s.pane().modes.mouse == MouseMode::AnyEvent {
        s.report(MouseAction::Motion, None, cell, mods(tx.mods()));
    }
    let link = s.link_at(cell);
    if link == s.pane().hover {
        tx.live_only();
        return;
    }
    tx.instant();
    s.pane_mut().hover = link;
    s.refresh(View::Keep, true);
}

/// The pointer left the terminal: nothing is hovered.
pub fn on_leave(s: &mut Term, inside: bool, tx: &mut Tx) {
    let pane = s.pane_mut();
    if inside || (pane.hover.is_none() && pane.pointer.hovered.is_none()) {
        tx.live_only();
        return;
    }
    tx.instant();
    pane.pointer.hovered = None;
    pane.hover = None;
    s.refresh(View::Keep, true);
}

/// Opens a link with the platform's opener, for the schemes in `OPENABLE`.
fn open(link: &Hyperlink, tx: &mut Tx) {
    let uri = link.uri();
    if !OPENABLE
        .iter()
        .any(|scheme| uri.len() > scheme.len() && uri[..scheme.len()].eq_ignore_ascii_case(scheme))
    {
        eprintln!("termy: not opening {uri:?}: unsupported link scheme");
        return;
    }
    if let Err(err) = tx.open_url(uri) {
        eprintln!("termy: could not open {uri:?}: {err}");
    }
}

/// The wheel: reports to an application that asked for the mouse (Shift scrolls instead),
/// arrow keys on the alternate screen (as xterm's alternate scroll), history otherwise. A
/// trackpad moves one line, or one report, per cell of travel.
pub fn on_wheel(s: &mut Term, ev: WheelEvent, tx: &mut Tx) -> bool {
    tx.instant();
    let modes = s.pane().modes;
    let reporting = modes.mouse != MouseMode::None && !ev.mods.shift;
    let lines = match ev.ticks {
        Some(ticks) if reporting => ticks,
        Some(ticks) => ticks * NOTCH_LINES,
        None => ev.unrouted_dy.unwrap_or(ev.dy) / s.metrics.cell_h,
    };
    let pointer = &mut s.pane_mut().pointer;
    pointer.wheel += lines;
    let n = pointer.wheel.trunc();
    pointer.wheel -= n;
    let n = n as isize;
    if n == 0 {
        tx.live_only();
        return true;
    }
    let cell = s.cell_at(ev.x, ev.y);
    let m = mods(ev.mods);
    if reporting {
        let button = if n > 0 {
            MouseButton::WheelUp
        } else {
            MouseButton::WheelDown
        };
        for _ in 0..n.unsigned_abs() {
            s.report(MouseAction::Press, Some(button), cell, m);
        }
    } else if modes.alt_screen {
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
