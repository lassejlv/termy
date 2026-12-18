//! The window as programs see it: XTWINOPS (window operations as events, the title stack,
//! reports, resizing), the column modes DECCOLM and DECSCPP, in-band size reports
//! (mode 2048) and the color scheme (`CSI ? 996 n`, mode 2031).
//!
//! Programs may resize the screen only while DEC private mode 40 allows it,
//! as with xterm's "allow 80/132 columns"; otherwise `reset`, which sends
//! DECCOLM, would shrink every window to 80 columns. An allowed request
//! resizes the screen at once, so the output after it lands at the new size,
//! and `Event::ResizeRequest` asks the embedder to resize the window and the
//! PTY to match.

use super::{Event, Margins, Terminal};
use crate::parser::Params;

/// Largest screen dimension a program may ask for.
pub(super) const MAX_REQUESTED: u16 = 1000;

/// A window operation a program asked for (XTWINOPS, OSC 1337 StealFocus). The engine never
/// performs one: the embedder does what its user allows, or nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowOp {
    /// XTWINOPS 1.
    Deiconify,
    /// XTWINOPS 2.
    Iconify,
    /// XTWINOPS 3: the window's top-left corner to screen pixel `x`, `y`.
    Move { x: i32, y: i32 },
    /// XTWINOPS 5, OSC 1337 StealFocus: to the front, focused.
    Raise,
    /// XTWINOPS 6: to the back.
    Lower,
    /// XTWINOPS 9.
    Maximize(Maximize),
    /// XTWINOPS 10.
    FullScreen(FullScreen),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Maximize {
    /// Back to the size before maximizing.
    Restore,
    Both,
    Vertically,
    Horizontally,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FullScreen {
    Exit,
    Enter,
    Toggle,
}

/// What the embedder tells the terminal about its window, for XTWINOPS reports and
/// screen-sized requests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WindowState {
    /// Minimized (XTWINOPS 11).
    pub iconified: bool,
    /// The window's top-left corner on the screen in pixels (XTWINOPS 13); unanswered while
    /// unknown.
    pub position: Option<(i32, i32)>,
    /// The screen's width and height in pixels (XTWINOPS 15, 19 and 4 with a 0).
    pub screen: Option<(u32, u32)>,
}

checkpoint!(WindowState {
    iconified,
    position,
    screen
});

/// A title stack entry (XTWINOPS 22): the icon label and the title, each if pushed.
pub(super) type SavedTitles = (Option<String>, Option<String>);

impl Terminal {
    /// XTWINOPS. Operations on the window become [`Event::WindowOp`]; resizes in cells or
    /// pixels follow DEC mode 40 like DECCOLM; reports answer from what the embedder said.
    pub(super) fn window_op(&mut self, params: &Params) {
        let (rows, cols) = (self.rows(), self.cols());
        let (cell_w, cell_h) = self.cell_pixels;
        // Pixel sizes are answered once the host has told us the cell size.
        let pixels = cell_w > 0 && cell_h > 0;
        let arg = |i| params.get(i).unwrap_or(0);
        match arg(0) {
            1 => self.events.push(Event::WindowOp(WindowOp::Deiconify)),
            2 => self.events.push(Event::WindowOp(WindowOp::Iconify)),
            3 => {
                let (x, y) = (arg(1) as i32, arg(2) as i32);
                self.events.push(Event::WindowOp(WindowOp::Move { x, y }));
            }
            4 if pixels => {
                // Omitted dimensions stay as they are; 0 means the screen's.
                let screen = self.window.screen;
                let size = |i, current: u16, cell: u16, screen: Option<u32>| match params.get(i) {
                    None => Some(current),
                    Some(0) => {
                        screen.map(|s| (s / cell as u32).clamp(1, MAX_REQUESTED as u32) as u16)
                    }
                    Some(n) => Some((n / cell).clamp(1, MAX_REQUESTED)),
                };
                if let (Some(h), Some(w)) = (
                    size(1, rows, cell_h, screen.map(|s| s.1)),
                    size(2, cols, cell_w, screen.map(|s| s.0)),
                ) {
                    self.request_size(w, h);
                }
            }
            5 => self.events.push(Event::WindowOp(WindowOp::Raise)),
            6 => self.events.push(Event::WindowOp(WindowOp::Lower)),
            7 => self.damage.mark_all(),
            8 => {
                // Omitted or zero dimensions stay as they are.
                let size = |i, current| match params.get(i) {
                    None | Some(0) => current,
                    Some(n) => n.min(MAX_REQUESTED),
                };
                self.request_size(size(2, cols), size(1, rows));
            }
            9 => {
                let how = match arg(1) {
                    0 => Maximize::Restore,
                    1 => Maximize::Both,
                    2 => Maximize::Vertically,
                    3 => Maximize::Horizontally,
                    _ => return,
                };
                self.events.push(Event::WindowOp(WindowOp::Maximize(how)));
            }
            10 => {
                let how = match arg(1) {
                    0 => FullScreen::Exit,
                    1 => FullScreen::Enter,
                    2 => FullScreen::Toggle,
                    _ => return,
                };
                self.events.push(Event::WindowOp(WindowOp::FullScreen(how)));
            }
            11 => {
                let state = if self.window.iconified { 2 } else { 1 };
                self.reply(format_args!("\x1b[{state}t"));
            }
            13 => {
                if let Some((x, y)) = self.window.position {
                    self.reply(format_args!("\x1b[3;{x};{y}t"));
                }
            }
            14 if pixels => {
                let (h, w) = (rows as u32 * cell_h as u32, cols as u32 * cell_w as u32);
                self.reply(format_args!("\x1b[4;{h};{w}t"));
            }
            15 => {
                if let Some((w, h)) = self.window.screen {
                    self.reply(format_args!("\x1b[5;{h};{w}t"));
                }
            }
            16 if pixels => self.reply(format_args!("\x1b[6;{cell_h};{cell_w}t")),
            18 => self.reply(format_args!("\x1b[8;{rows};{cols}t")),
            19 => {
                let (screen_rows, screen_cols) = match self.window.screen {
                    Some((w, h)) if pixels => (h / cell_h as u32, w / cell_w as u32),
                    _ => (rows as u32, cols as u32),
                };
                self.reply(format_args!("\x1b[9;{screen_rows};{screen_cols}t"));
            }
            20 => self.report_title(b'L'),
            21 => self.report_title(b'l'),
            22 => {
                let which = arg(1);
                let icon = (which != 2).then(|| self.icon.clone());
                let title = (which != 1).then(|| self.title.clone());
                if which <= 2 {
                    if self.title_stack.len() == super::MAX_TITLE_STACK {
                        self.title_stack.remove(0);
                    }
                    self.title_stack.push((icon, title));
                }
            }
            23 => {
                let which = arg(1);
                if which <= 2
                    && let Some((icon, title)) = self.title_stack.pop()
                {
                    if let Some(icon) = icon.filter(|_| which != 2) {
                        self.icon = icon;
                    }
                    if let Some(title) = title.filter(|_| which != 1) {
                        self.set_title(title);
                    }
                }
            }
            n @ 24.. => self.request_size(cols, n.min(MAX_REQUESTED)),
            _ => {}
        }
    }

    /// XTWINOPS 20 (`OSC L label ST`) and 21 (`OSC l title ST`): empty unless the policy
    /// allows reporting, and never with control characters.
    fn report_title(&mut self, kind: u8) {
        let text = if !self.security.allow_title_report {
            String::new()
        } else if kind == b'L' {
            self.icon.clone()
        } else {
            self.title.clone()
        };
        let text: String = text.chars().filter(|c| !c.is_control()).collect();
        let text = self.title_report(&text);
        self.reply(format_args!("\x1b]{}{text}\x1b\\", kind as char));
    }

    /// The icon label: OSC 0 and 1 set it, XTWINOPS 20 reports it (when allowed).
    pub fn icon_name(&self) -> &str {
        &self.icon
    }

    /// What the embedder knows about its window, for XTWINOPS 11, 13, 15, 19 and 4.
    pub fn set_window_state(&mut self, state: WindowState) {
        self.window = state;
    }

    /// DECCOLM: 132 or 80 columns. As on a VT100 the screen is cleared, the
    /// margins reset and the cursor homed, whether or not the width changes.
    pub(super) fn set_column_mode(&mut self, wide: bool) {
        self.request_size(if wide { 132 } else { 80 }, self.rows());
        self.margins = Margins::full(self.cols(), self.rows());
        // DECNCSM (mode 95) keeps the screen.
        if !self.modes.keep_screen_on_columns {
            self.erase_display(2, false);
        }
        self.goto(0, 0);
    }

    /// DECSCPP: 80 (also for 0) or 132 columns.
    pub(super) fn set_columns_per_page(&mut self, cols: u16) {
        match cols {
            0 | 80 => self.request_size(80, self.rows()),
            132 => self.request_size(132, self.rows()),
            _ => {}
        }
    }

    pub(super) fn request_size(&mut self, cols: u16, rows: u16) {
        let (cols, rows) = Self::bounded_size(cols, rows);
        if !self.modes.allow_resize || (cols, rows) == (self.cols(), self.rows()) {
            return;
        }
        self.resize(cols, rows);
        self.events.push(Event::ResizeRequest { cols, rows });
    }
}

/// Whether the window is dark or light, for `CSI ? 996 n` and mode 2031.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ColorScheme {
    Dark,
    Light,
}

checkpoint_enum!(ColorScheme { 0 => Dark, 1 => Light });

impl Terminal {
    /// The in-band size report (mode 2048): `CSI 48 ; rows ; cols ; height ; width t`, the
    /// text area in cells and pixels (0 until the cell size is set).
    pub(super) fn report_size(&mut self) {
        let (rows, cols) = (self.rows(), self.cols());
        let (cell_w, cell_h) = self.cell_pixels;
        let (h, w) = (rows as u32 * cell_h as u32, cols as u32 * cell_w as u32);
        self.reply(format_args!("\x1b[48;{rows};{cols};{h};{w}t"));
    }

    /// After the size in cells or pixels changed.
    pub(super) fn size_changed(&mut self) {
        if self.modes.in_band_resize {
            self.report_size();
        }
    }

    /// The scheme the embedder set ([`Terminal::set_color_scheme`]), else the one the
    /// background color suggests.
    pub fn color_scheme(&self) -> ColorScheme {
        self.color_scheme.unwrap_or_else(|| {
            let b = self.palette.background;
            let luma = 299 * b.r as u32 + 587 * b.g as u32 + 114 * b.b as u32;
            if luma < 128_000 {
                ColorScheme::Dark
            } else {
                ColorScheme::Light
            }
        })
    }

    /// Tells the terminal whether the window now looks dark or light (a theme or system
    /// appearance change); programs that enabled mode 2031 hear about it.
    pub fn set_color_scheme(&mut self, scheme: ColorScheme) {
        if self.color_scheme != Some(scheme) {
            self.color_scheme = Some(scheme);
            self.color_scheme_changed();
        }
    }

    /// The user's colors changed: report them under mode 2031.
    pub(super) fn color_scheme_changed(&mut self) {
        if self.modes.color_scheme_updates {
            self.report_color_scheme();
        }
    }

    /// `CSI ? 997 ; 1 n` (dark) or `; 2 n` (light).
    pub(super) fn report_color_scheme(&mut self) {
        let n = match self.color_scheme() {
            ColorScheme::Dark => 1,
            ColorScheme::Light => 2,
        };
        self.reply(format_args!("\x1b[?997;{n}n"));
    }
}
