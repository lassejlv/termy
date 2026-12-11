//! The app's state and how it meets Rune: startup, the poll that brings the screen up to date
//! with the terminal on each wake, window focus, the input method, paste and copy.

use std::time::Duration;

use rune::{App, AppSpec, Ime, Tx, Waker};
use termy_engine::{Config, Event, InputModes, Session, encode_focus, encode_paste};

use crate::backend::Backend;
use crate::metrics::Metrics;
use crate::mouse::Pointer;
use crate::screen::{Look, Screen};
use crate::selection::{self, Point, Selection, Unit};
use crate::{keys, scenes, view};

/// Half a blink cycle.
const BLINK: f64 = 0.6;
/// A cursor stops blinking (and the window stops drawing) this long after the last input, as
/// GTK's cursor blink timeout does.
const BLINK_STOP: f64 = 15.0;
/// Longest a frame waits for an application to end a synchronized update (mode 2026).
const SYNC_HOLD: f64 = 0.15;

pub struct Term {
    pub config: Config,
    pub backend: Backend,
    pub metrics: Metrics,
    pub screen: Screen,
    pub selection: Option<Selection>,
    /// Columns and rows of the grid.
    pub size: (u16, u16),
    pub focused: bool,
    /// The blinking cursor's phase: shown or not.
    pub blink_on: bool,
    /// Clock time of the last key, click or focus change: blinking restarts from it.
    pub last_input: f64,
    /// The terminal's input modes at the last refresh.
    pub modes: InputModes,
    /// What the input method is composing, drawn at the cursor.
    pub preedit: Option<String>,
    pub pointer: Pointer,
    /// When the frame started waiting for a synchronized update to end.
    hold_since: Option<f64>,
    /// History length, view offset and alternate screen at the last refresh, to keep the
    /// selection on its text while output moves lines.
    last_view: (usize, usize, bool),
    waker: Option<Waker>,
    /// Scratch for encoded input.
    out: Vec<u8>,
}

/// How a refresh moves the view through history.
#[derive(Clone, Copy, PartialEq)]
pub enum View {
    Keep,
    /// Lines towards older output (negative: towards the bottom).
    By(isize),
    Bottom,
}

/// Window shortcuts the terminal handles itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shortcut {
    Copy,
    Paste,
    /// Scroll the view by pages; positive goes back in history.
    Page(isize),
}

pub fn app(config: Config) -> App<Term> {
    let metrics = Metrics::measure(&config);
    let transparent = config.window.opacity < 1.0;
    hooks(App::new(spec(&metrics)).init(move || Term::new(config, metrics)))
        .transparent(transparent)
}

/// The window-wide hooks: keys before focus navigation, focus, the input method.
pub fn hooks(app: App<Term>) -> App<Term> {
    app.on_key_capture(keys::on_key)
        .on_key_up_capture(keys::on_key_up)
        .on_focus(on_focus)
        .on_ime(on_ime)
}

pub fn spec(metrics: &Metrics) -> AppSpec<Term> {
    AppSpec {
        min_size: Some(metrics.window_size(20, 4)),
        scenes: scenes::SCENES,
        setup: Some(setup),
        poll: Some(poll),
        ..AppSpec::new(
            "Termy",
            metrics.window_size(80, 24),
            Term::with_defaults,
            view::view,
        )
    }
}

impl Term {
    pub fn new(config: Config, metrics: Metrics) -> Term {
        Term {
            config,
            backend: Backend::Pending,
            metrics,
            screen: Screen::default(),
            selection: None,
            size: (80, 24),
            focused: true,
            blink_on: true,
            last_input: 0.0,
            modes: InputModes::default(),
            preedit: None,
            pointer: Pointer::default(),
            hold_since: None,
            last_view: (0, 0, false),
            waker: None,
            out: Vec::new(),
        }
    }

    pub fn with_defaults() -> Term {
        let config = Config::default();
        let metrics = Metrics::measure(&config);
        Term::new(config, metrics)
    }

    /// Shows `bytes` in a terminal with no shell (a scene, or a message).
    pub fn show(&mut self, bytes: &[u8]) {
        self.backend = Backend::local(&self.config, self.size.0, self.size.1, bytes);
        self.selection = None;
        self.refresh(View::Keep, true);
    }

    fn spawn(&mut self, waker: Waker) {
        let (cols, rows) = self.size;
        match Session::from_config(&self.config, cols, rows, move || waker()) {
            Ok(session) => self.backend = Backend::Live(session),
            Err(err) => {
                eprintln!("termy: could not start the shell: {err}");
                let msg = format!("\x1b[31mtermy: could not start the shell: {err}\x1b[0m\r\n");
                self.show(msg.as_bytes());
            }
        }
    }

    /// Brings the screen up to date with the terminal, moving the view first. Returns whether
    /// anything drawn changed.
    pub fn refresh(&mut self, view: View, full: bool) -> bool {
        let Term {
            backend,
            screen,
            metrics,
            selection,
            config,
            modes,
            last_view,
            ..
        } = self;
        let selection_bg = config.theme.selection;
        let synced = backend.with_terminal(|t| {
            let now = (t.history_len(), t.display_offset(), t.is_alt_screen());
            if let Some(sel) = selection.as_mut() {
                let (history, offset, alt) = *last_view;
                let moved = now.0 == history && now.1 > offset;
                if now.2 != alt
                    || now.0 < history
                    || (moved && !sel.shift(offset as isize - now.1 as isize))
                {
                    *selection = None;
                }
            }
            let delta = match view {
                View::Keep => 0,
                View::By(n) => n,
                View::Bottom => -(t.display_offset() as isize),
            };
            if delta != 0 {
                t.scroll_display(delta);
            }
            *last_view = (t.history_len(), t.display_offset(), t.is_alt_screen());
            *modes = t.input_modes();
            let look = Look {
                metrics,
                selection: selection.as_ref(),
                selection_bg,
            };
            let synced = screen.sync(t, &look, full);
            t.clear_damage();
            synced
        });
        let Some(synced) = synced else { return false };
        if synced.selection_hit {
            self.selection = None;
            self.refresh(View::Keep, true);
            return true;
        }
        synced.changed
    }

    /// Writes input to the shell and brings the view back to the bottom, as typing does.
    pub fn send(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        self.backend.write(bytes);
        self.refresh(View::Bottom, false);
    }

    /// Encodes with `f`, under the terminal's current input modes, into the scratch buffer and
    /// sends the result.
    pub fn send_with(&mut self, f: impl FnOnce(&InputModes, &mut Vec<u8>)) {
        if let Some(modes) = self.backend.with_terminal(|t| t.input_modes()) {
            self.modes = modes;
        }
        let mut out = std::mem::take(&mut self.out);
        out.clear();
        f(&self.modes, &mut out);
        self.send(&out);
        self.out = out;
    }

    /// Restarts the cursor's blink, shown.
    pub fn touch(&mut self, tx: &Tx) {
        self.last_input = tx.clock();
        self.blink_on = true;
    }

    pub fn run(&mut self, shortcut: Shortcut, tx: &mut Tx) {
        match shortcut {
            Shortcut::Copy => self.copy(tx),
            Shortcut::Paste => tx.request_paste(),
            Shortcut::Page(n) => {
                let page = self.size.1.saturating_sub(1).max(1) as isize;
                self.refresh(View::By(n * page), false);
            }
        }
    }

    pub fn copy(&mut self, tx: &mut Tx) {
        let text = self.selected_text();
        if !text.is_empty() {
            tx.copy(text);
        }
    }

    pub fn selected_text(&mut self) -> String {
        let Some(sel) = self.selection else {
            return String::new();
        };
        self.backend
            .with_terminal(|t| sel.text(t))
            .unwrap_or_default()
    }

    /// The absolute point of viewport cell `(col, row)`.
    pub fn point(&mut self, col: u16, row: u16) -> Option<Point> {
        self.backend.with_terminal(|t| Point {
            line: selection::line_of(t, row),
            col,
        })
    }

    pub fn select_start(&mut self, at: Point, unit: Unit) {
        self.selection = self
            .backend
            .with_terminal(|t| Selection::start(t, at, unit));
        self.refresh(View::Keep, true);
    }

    pub fn select_extend(&mut self, to: Point) {
        let Some(mut sel) = self.selection else {
            return;
        };
        self.backend.with_terminal(|t| sel.extend(t, to));
        if Some(sel) != self.selection {
            self.selection = Some(sel);
            self.refresh(View::Keep, true);
        }
    }

    /// Mode 2026: whether this frame keeps the previous one while the application is mid-update,
    /// for at most `SYNC_HOLD`.
    fn holding(&mut self, now: f64, tx: &mut Tx) -> bool {
        let pending = self
            .backend
            .with_terminal(|t| t.synchronized_output())
            .unwrap_or(false);
        if !pending {
            self.hold_since = None;
            return false;
        }
        let since = *self.hold_since.get_or_insert(now);
        let left = SYNC_HOLD - (now - since);
        if left > 0.0 {
            tx.wake_after(Duration::from_secs_f64(left));
            return true;
        }
        false
    }

    /// Steps the cursor's blink, asking for a wake at the next phase. Blinks only while focused,
    /// for a cursor that asks to, and until `BLINK_STOP` after the last input.
    fn blink(&mut self, now: f64, tx: &mut Tx) -> bool {
        let wants = self.focused && self.screen.caret.as_ref().is_some_and(|c| c.blinking);
        let idle = (now - self.last_input).max(0.0);
        let on = if wants && idle < BLINK_STOP {
            let phase = (idle / BLINK).floor();
            tx.wake_after(Duration::from_secs_f64((phase + 1.0) * BLINK - idle));
            (phase as u64).is_multiple_of(2)
        } else {
            true
        };
        let changed = on != self.blink_on;
        self.blink_on = on;
        changed
    }

    /// Hands the terminal's events to the window: its title and clipboard writes (OSC 52).
    /// Clipboard reads are refused.
    fn events(&mut self, tx: &mut Tx) {
        self.backend.with_terminal(|t| {
            for event in t.drain_events() {
                match event {
                    Event::Title(title) => tx.set_title(if title.is_empty() {
                        "Termy".to_owned()
                    } else {
                        title
                    }),
                    Event::ClipboardStore {
                        selection: b'c',
                        data,
                    } => tx.copy(String::from_utf8_lossy(&data).into_owned()),
                    _ => {}
                }
            }
        });
    }
}

fn setup(s: &mut Term, waker: Waker) {
    if !matches!(s.backend, Backend::Pending) {
        return;
    }
    if rune::is_headless() {
        s.show(b"");
        return;
    }
    s.waker = Some(waker.clone());
    s.spawn(waker);
}

fn poll(s: &mut Term, now: f64, tx: &mut Tx) -> bool {
    tx.instant();
    if s.backend.exited() {
        tx.close_window();
        return false;
    }
    s.events(tx);
    if s.holding(now, tx) {
        return false;
    }
    let changed = s.refresh(View::Keep, false);
    s.blink(now, tx) || changed
}

/// The terminal surface was laid out: fit the grid to it.
pub fn on_layout(s: &mut Term, [_, _, w, h]: [f32; 4], tx: &mut Tx) {
    tx.instant();
    let size = s.metrics.grid_size(w, h);
    if size == s.size {
        tx.live_only();
        return;
    }
    s.size = size;
    s.selection = None;
    let scale = tx.scale();
    let px =
        |cells: u16, cell: f32| (f32::from(cells) * cell * scale).min(f32::from(u16::MAX)) as u16;
    s.backend.resize(
        size.0,
        size.1,
        (px(size.0, s.metrics.cell_w), px(size.1, s.metrics.cell_h)),
    );
    s.refresh(View::Keep, true);
}

pub fn on_paste(s: &mut Term, text: &str, tx: &mut Tx) {
    tx.instant();
    s.touch(tx);
    s.send_with(|modes, out| encode_paste(text, modes, out));
}

fn on_focus(s: &mut Term, focused: bool, tx: &mut Tx) {
    tx.instant();
    s.focused = focused;
    s.touch(tx);
    s.send_with(|modes, out| encode_focus(focused, modes, out));
}

fn on_ime(s: &mut Term, ime: &Ime, tx: &mut Tx) -> bool {
    tx.instant();
    match ime {
        Ime::Commit(text) => {
            s.preedit = None;
            s.touch(tx);
            s.send(text.as_bytes());
            true
        }
        Ime::Preedit(text, ..) => {
            s.preedit = (!text.is_empty()).then(|| text.clone());
            true
        }
        _ => false,
    }
}
