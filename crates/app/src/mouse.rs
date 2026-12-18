//! The pointer over the terminal: selection with the mouse (click-drag, double-click words,
//! triple-click lines, scrolling history while dragged past an edge), middle-click paste of the
//! primary selection, OSC 8 links (underlined under the pointer, opened by a click with
//! `[links] open_modifier`; plain-text URLs and paths in `links`), mouse
//! reports when the application asks for them (cell or pixel positions; Shift forces selection
//! unless the application asked for it too), copy on select, the wheel (both directions), and a
//! right-click the application doesn't take opening the context menu (`menus`).

use std::time::Duration;

use rune::{Drag, Mods as RuneMods, Phase, PointerButton, PointerEvent, Tx, WheelEvent};
use termy_engine::{
    CellFlags, Hyperlink, LineSize, Mods, MouseAction, MouseButton, MouseEvent, MouseMode,
    MouseTracker, SelectionMode, encode_scroll,
};

use crate::app::{Term, View, on_paste};
use crate::links;
/// How often a selection dragged past the top or bottom scrolls, and its most lines a step.
const AUTOSCROLL_EVERY: Duration = Duration::from_millis(50);
const AUTOSCROLL_MAX: f32 = 8.0;
/// Link schemes a Ctrl/⌘+click hands to the platform's opener.
const OPENABLE: [&str; 5] = ["http://", "https://", "mailto:", "ftp://", "file://"];

#[derive(Default)]
pub struct Pointer {
    pub hidden: bool,
    report: Vec<u8>,
    /// The button whose press the application was sent.
    reported: Option<MouseButton>,
    /// Drops motion reports that stay in the cell (or pixel) last reported.
    tracker: MouseTracker,
    /// Wheel travel short of a whole line or column, in lines and columns.
    wheel: f32,
    wheel_x: f32,
    /// The cell under the pointer while no button is held.
    pub hovered: Option<(u16, u16)>,
    /// The cell a right-click the application didn't take went down on: its release opens
    /// the context menu.
    pub menu: Option<(u16, u16)>,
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
    /// (every cell of such a row is two columns wide); in a row shown right to left, the logical
    /// cell drawn there.
    pub fn cell_at(&mut self, x: f32, y: f32) -> (u16, u16) {
        let (cols, rows) = self.pane().size;
        let (col, row) = self.pane().metrics.cell_at(x, y, cols, rows);
        let mapped = self.pane_mut().backend.with_terminal(|t| {
            let double = t
                .try_viewport_row(row)
                .is_some_and(|r| r.line_size() != LineSize::Single);
            let col = if double { col / 2 } else { col };
            t.visual_row(row).map_or(col, |v| v.logical(col))
        });
        (mapped.unwrap_or(col), row)
    }

    /// The OSC 8 link of viewport cell `(col, row)`.
    pub fn link_at(&mut self, (col, row): (u16, u16)) -> Option<Hyperlink> {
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
        let m = self.pane().metrics;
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

    /// Sends a mouse report for the point `(x, y)` if the application asked for this kind;
    /// false otherwise. Motion within the cell (or pixel, under 1016) last reported is dropped.
    fn report(
        &mut self,
        action: MouseAction,
        button: Option<MouseButton>,
        (x, y): (f32, f32),
        mods: Mods,
    ) -> bool {
        let (col, row) = self.cell_at(x, y);
        let pad = self.pane().metrics.pad;
        let px = |v: f32, pad: f32| ((v - pad) * self.scale).floor() as i32;
        let ev = MouseEvent {
            action,
            button,
            col,
            row,
            mods,
            pixel: Some((px(x, pad[0]), px(y, pad[1]))),
        };
        let pane = self.pane_mut();
        let out = &mut pane.pointer.report;
        out.clear();
        let mut changed = false;
        let sent = pane.backend.with_terminal(|t| {
            if t.locator_event(&ev) {
                return true;
            }
            if t.mouse_highlight(&ev) {
                changed = true;
                return true;
            }
            pane.pointer.tracker.encode(&ev, &t.input_modes(), out)
        });
        if !out.is_empty() {
            pane.backend.write(out);
        }
        if changed {
            self.refresh(View::Keep, false);
        }
        sent == Some(true)
    }

    /// Shift selects instead of reporting, unless the application asked for Shift+mouse
    /// (XTSHIFTESCAPE).
    fn shift_selects(&self, shift: bool) -> bool {
        shift && !self.pane().modes.mouse_shift
    }

    /// A plain click on `cell` at a shell prompt that takes clicks (OSC 133;A `click_events`):
    /// the shell moves its cursor there, and the click selects nothing. Returns whether it did.
    fn click_prompt(&mut self, cell: (u16, u16)) -> bool {
        let Some(at) = self.point(cell.0, cell.1) else {
            return false;
        };
        let moved = self.pane_mut().backend.with_reply(|t| {
            let moved = t.click_prompt(at.line, at.col);
            if moved {
                t.clear_selection();
            }
            moved
        });
        moved == Some(true)
    }
}

pub fn on_drag(s: &mut Term, d: &mut Drag, tx: &mut Tx) {
    tx.instant();
    let button = match tx.button() {
        PointerButton::Primary => MouseButton::Left,
        PointerButton::Middle => MouseButton::Middle,
        PointerButton::Secondary => MouseButton::Right,
        PointerButton::Back => MouseButton::Back,
        PointerButton::Forward => MouseButton::Forward,
        _ => return,
    };
    let at = (d.x, d.y);
    let cell = s.cell_at(d.x, d.y);
    let held = d.press_mods();
    let m = mods(held);
    match d.phase {
        Phase::Down => {
            s.touch(tx);
            s.pane_mut().pointer.hidden = false;
            let id = s.pane().id;
            s.set_focus(id);
            s.pane_mut().pointer.reported = None;
            s.pane_mut().pointer.menu = None;
            if button == MouseButton::Left && links::held(s.config.links.open_modifier, &held, None)
            {
                if let Some(link) = s.link_at(cell) {
                    open(link.uri(), tx);
                    return;
                }
                if s.open_link_at(cell, tx) {
                    return;
                }
            }
            if !s.shift_selects(held.shift) && s.report(MouseAction::Press, Some(button), at, m) {
                s.pane_mut().pointer.reported = Some(button);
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
                MouseButton::Right => s.pane_mut().pointer.menu = Some(cell),
                MouseButton::Middle => tx.read_primary_selection(move |s: &mut Term, text, tx| {
                    if let Some(text) = text
                        && s.tab().visible().any(|pane| pane.id == id)
                    {
                        s.on_pane(id, |s| on_paste(s, &text, tx));
                    }
                }),
                _ => {}
            }
        }
        Phase::Move => {
            if let Some(b) = s.pane().pointer.reported {
                s.report(MouseAction::Motion, Some(b), at, m);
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
                s.report(MouseAction::Release, Some(b), at, m);
                return;
            }
            let plain = !(held.shift || held.alt || held.ctrl || held.logo);
            if button == MouseButton::Left
                && plain
                && !d.cancelled()
                && d.clicks <= 1
                && s.cell_at(d.start_x, d.start_y) == cell
                && s.click_prompt(cell)
            {
                s.refresh(View::Keep, true);
                return;
            }
            if button == MouseButton::Left && s.selection().is_some_and(|sel| sel.range().is_some())
            {
                let text = s.selected_text();
                if s.config.selection.copy_on_select {
                    tx.copy(text.clone());
                }
                tx.offer_primary_selection(move |_: &Term| text.clone());
            }
        }
    }
}

/// Pointer motion with no button held: the link under it, and reports in any-event mode
/// (1003). Only a change of hovered link redraws anything.
pub fn on_move(s: &mut Term, p: PointerEvent, tx: &mut Tx) {
    if p.pressing {
        tx.live_only();
        return;
    }
    let revealed = std::mem::take(&mut s.pane_mut().pointer.hidden);
    if revealed {
        tx.instant();
    }
    s.report(MouseAction::Motion, None, (p.x, p.y), mods(tx.mods()));
    let cell = s.cell_at(p.x, p.y);
    if !revealed && s.pane().pointer.hovered == Some(cell) {
        tx.live_only();
        return;
    }
    s.pane_mut().pointer.hovered = Some(cell);
    let held = links::held(s.config.links.open_modifier, &tx.mods(), None);
    let relinked = s.detect_hover(Some(cell), held);
    let link = s.link_at(cell);
    if link == s.pane().hover {
        if relinked || revealed {
            tx.instant();
        } else {
            tx.live_only();
        }
        return;
    }
    tx.instant();
    s.pane_mut().hover = link;
    s.refresh(View::Keep, true);
}

/// The pointer left the terminal: nothing is hovered.
pub fn on_leave(s: &mut Term, inside: bool, tx: &mut Tx) {
    if !inside && s.detect_hover(None, false) {
        tx.instant();
    }
    let pane = s.pane_mut();
    if !inside
        && pane.pointer.hidden
        && pane.backend.with_terminal(|t| t.pointer_mode())
            != Some(termy_engine::PointerMode::Hidden)
    {
        pane.pointer.hidden = false;
        tx.instant();
    }
    if inside || (pane.hover.is_none() && pane.pointer.hovered.is_none()) {
        tx.live_only();
        return;
    }
    tx.instant();
    pane.pointer.hovered = None;
    pane.hover = None;
    s.refresh(View::Keep, true);
}

/// Opens an OSC 8 link with the platform's opener, for the schemes in `OPENABLE`.
pub fn open(uri: &str, tx: &mut Tx) {
    if !OPENABLE.iter().any(|scheme| {
        uri.len() > scheme.len()
            && uri.as_bytes()[..scheme.len()].eq_ignore_ascii_case(scheme.as_bytes())
    }) {
        eprintln!("termy: not opening {uri:?}: unsupported link scheme");
        return;
    }
    if let Err(err) = tx.open_url(uri) {
        eprintln!("termy: could not open {uri:?}: {err}");
    }
}

/// The wheel: reports to an application that asked for the mouse (Shift scrolls instead,
/// unless it asked for Shift too), cursor keys on the alternate screen under alternate scroll
/// (1007), history otherwise. A notch moves `[mouse] scroll_multiplier` lines, or one report; a
/// trackpad one line, or one report, per cell of travel. Sideways travel is reported only.
pub fn on_wheel(s: &mut Term, ev: WheelEvent, tx: &mut Tx) -> bool {
    tx.instant();
    let modes = s.pane().modes;
    let reporting = modes.mouse != MouseMode::None && !s.shift_selects(ev.mods.shift);
    let lines = match ev.ticks {
        Some(ticks) if reporting => ticks,
        Some(ticks) => ticks * s.config.mouse.scroll_multiplier,
        None => ev.unrouted_dy.unwrap_or(ev.dy) / s.pane().metrics.cell_h,
    };
    let columns = if reporting {
        ev.dx / s.pane().metrics.cell_w
    } else {
        0.0
    };
    let pointer = &mut s.pane_mut().pointer;
    let [n, sideways] =
        [(&mut pointer.wheel, lines), (&mut pointer.wheel_x, columns)].map(|(travel, by)| {
            *travel += by;
            let whole = travel.trunc();
            *travel -= whole;
            whole as isize
        });
    if n == 0 && sideways == 0 {
        tx.live_only();
        return true;
    }
    let at = (ev.x, ev.y);
    let m = mods(ev.mods);
    if reporting {
        let up = if n > 0 {
            MouseButton::WheelUp
        } else {
            MouseButton::WheelDown
        };
        let left = if sideways > 0 {
            MouseButton::WheelLeft
        } else {
            MouseButton::WheelRight
        };
        for (button, times) in [(up, n), (left, sideways)] {
            for _ in 0..times.unsigned_abs() {
                s.report(MouseAction::Press, Some(button), at, m);
            }
        }
        return true;
    }
    let mut keys = false;
    s.send_with(|modes, out| keys = encode_scroll(n as i32, modes, out));
    if !keys {
        s.refresh(View::By(n), false);
    }
    true
}
