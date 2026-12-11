//! DEC locator input (VT330 and up, xterm's "DEC Locator mode"): DECELR turns reports on (or
//! on for one report) in cells or pixels, DECSLE picks the button transitions reported, DECEFR
//! sets a one-shot filter rectangle, and DECRQLP asks where the locator is. Every report is
//! DECLRP `CSI Pe ; Pb ; Pr ; Pc ; Pp & w`. It is a mouse mode of its own: turning it on turns
//! mouse tracking off, and turning tracking on turns it off.

use super::Terminal;
use crate::input::{MouseAction, MouseButton, MouseEvent};
use crate::parser::Params;

/// DECLRP events.
const UNAVAILABLE: u16 = 0;
const REQUEST: u16 = 1;
const OUTSIDE_FILTER: u16 = 10;

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Locator {
    on: bool,
    one_shot: bool,
    pixels: bool,
    report_down: bool,
    report_up: bool,
    /// Top, left, bottom, right, inclusive, in report units.
    filter: Option<[u32; 4]>,
    /// Row and column (1-based, in report units) of the last event inside the text area.
    at: Option<(u32, u32)>,
    /// Buttons held: right 1, middle 2, left 4, M4 8.
    buttons: u8,
}

impl Locator {
    pub(super) fn off(&mut self) {
        self.on = false;
        self.filter = None;
        self.buttons = 0;
    }
}

impl Terminal {
    /// DECELR `CSI Ps ; Pu ' z`: 0 off, 1 on, 2 on for one report; Pu 1 reports pixels,
    /// 0 and 2 cells. Always drops the filter rectangle.
    pub(super) fn enable_locator(&mut self, params: &Params) {
        let loc = &mut self.locator;
        loc.filter = None;
        match params.get(0).unwrap_or(0) {
            ps @ (1 | 2) => {
                loc.on = true;
                loc.one_shot = ps == 2;
                loc.pixels = params.get(1) == Some(1);
                loc.at = None;
                self.modes.mouse_tracking = 0;
                self.end_highlight();
            }
            _ => loc.off(),
        }
    }

    /// DECSLE `CSI Pm ' {`: 1 / 2 report button presses or not, 3 / 4 releases; 0 (or none)
    /// reports only on request and drops the filter rectangle.
    pub(super) fn select_locator_events(&mut self, params: &Params) {
        let loc = &mut self.locator;
        if params.is_empty() {
            (loc.report_down, loc.report_up, loc.filter) = (false, false, None);
        }
        for group in params.iter() {
            match group[0] {
                0 => (loc.report_down, loc.report_up, loc.filter) = (false, false, None),
                1 | 2 => loc.report_down = group[0] == 1,
                3 | 4 => loc.report_up = group[0] == 3,
                _ => {}
            }
        }
    }

    /// DECEFR `CSI Pt ; Pl ; Pb ; Pr ' w`: report once the locator leaves the rectangle.
    /// Omitted edges are the locator's position; without a position the locator is reported
    /// unavailable instead.
    pub(super) fn set_locator_filter(&mut self, params: &Params) {
        if !self.locator.on {
            return;
        }
        let Some((row, col)) = self.locator.at else {
            return self.locator_report(UNAVAILABLE);
        };
        let edge = |i: usize, here: u32| match params.get(i) {
            Some(v) if v > 0 => u32::from(v),
            _ => here,
        };
        let [top, bottom] = [edge(0, row), edge(2, row)];
        let [left, right] = [edge(1, col), edge(3, col)];
        self.locator.filter = Some([
            top.min(bottom),
            left.min(right),
            top.max(bottom),
            left.max(right),
        ]);
        self.check_locator_filter();
    }

    /// DECRQLP `CSI Ps ' |`: one report of where the locator is.
    pub(super) fn request_locator(&mut self) {
        let event = if self.locator.on {
            REQUEST
        } else {
            UNAVAILABLE
        };
        self.locator_report(event);
    }

    /// Hands a mouse event to the DEC locator. Call it with every mouse event (presses,
    /// releases and motion) before encoding it; it keeps the locator's position and buttons
    /// and queues the reports the program asked for. Returns whether the locator is on: then
    /// the program reads the mouse this way, so neither encode the event nor select with it.
    pub fn locator_event(&mut self, ev: &MouseEvent) -> bool {
        if !self.locator.on {
            return false;
        }
        let (cols, rows) = (self.cols(), self.rows());
        let (cw, ch) = self.cell_pixels;
        let pixel = ev.pixels(self.cell_pixels);
        let inside_px = pixel.0 >= 0
            && pixel.1 >= 0
            && (cw == 0 || pixel.0 < i32::from(cols) * i32::from(cw))
            && (ch == 0 || pixel.1 < i32::from(rows) * i32::from(ch));
        self.locator.at = (inside_px && ev.col < cols && ev.row < rows).then(|| {
            if self.locator.pixels {
                (pixel.1 as u32 + 1, pixel.0 as u32 + 1)
            } else {
                (u32::from(ev.row) + 1, u32::from(ev.col) + 1)
            }
        });
        let bit = match ev.button {
            Some(MouseButton::Right) => 1,
            Some(MouseButton::Middle) => 2,
            Some(MouseButton::Left) => 4,
            Some(MouseButton::Back) => 8,
            _ => 0,
        };
        let event = 2 * match bit {
            4 => 1,
            2 => 2,
            1 => 3,
            _ => 4,
        };
        match ev.action {
            MouseAction::Press if bit != 0 => {
                self.locator.buttons |= bit;
                if self.locator.report_down {
                    self.locator_report(event);
                }
            }
            MouseAction::Release if bit != 0 => {
                self.locator.buttons &= !bit;
                if self.locator.report_up {
                    self.locator_report(event + 1);
                }
            }
            _ => {}
        }
        self.check_locator_filter();
        true
    }

    /// Reports the locator leaving the filter rectangle (or the window), once.
    fn check_locator_filter(&mut self) {
        let Some([top, left, bottom, right]) = self.locator.filter else {
            return;
        };
        let inside = self
            .locator
            .at
            .is_some_and(|(r, c)| (top..=bottom).contains(&r) && (left..=right).contains(&c));
        if !inside {
            self.locator.filter = None;
            self.locator_report(OUTSIDE_FILTER);
        }
    }

    /// DECLRP; without a position, or for event 0, `CSI 0 & w` (locator unavailable). A
    /// one-shot locator turns off after it.
    fn locator_report(&mut self, event: u16) {
        let loc = &mut self.locator;
        match loc.at.filter(|_| event != UNAVAILABLE) {
            Some((row, col)) => {
                let buttons = loc.buttons;
                self.reply(format_args!("\x1b[{event};{buttons};{row};{col};1&w"));
            }
            None => self.reply(format_args!("\x1b[0&w")),
        }
        if self.locator.one_shot {
            self.locator.off();
        }
    }
}

crate::snapshot::record!(
    Locator {
        on,
        one_shot,
        pixels,
        report_down,
        report_up,
        filter,
        at,
        buttons
    },
    |v| v.buttons <= 15
);
