//! The app's state and how it meets Rune: startup, the poll that brings the screen up to date
//! with the terminal on each wake, window focus, the input method, paste and copy.

use std::path::PathBuf;
use std::time::Duration;

use rune::{App, AppSpec, Ime, Tx, Waker, WindowHandle};
use termy_engine::config::{Theme, Watch};
use termy_engine::{
    Config, Event, Hyperlink, InputModes, Point, Selection, SelectionMode, Session, SessionOptions,
    encode_focus, encode_paste,
};

use crate::backend::Backend;
use crate::metrics::Metrics;
use crate::mouse::Pointer;
use crate::reload::Notice;
use crate::screen::{Look, Screen};
use crate::search::{Found, Search};
use crate::{keys, scenes, view};

/// Half a blink cycle.
const BLINK: f64 = 0.6;
/// Half a cycle of blinking text (SGR 5): shown, then hidden, as slow as xterm's.
const TEXT_BLINK: f64 = 0.8;
/// A cursor stops blinking (and the window stops drawing) this long after the last input, as
/// GTK's cursor blink timeout does.
const BLINK_STOP: f64 = 15.0;
/// Longest a frame waits for an application to end a synchronized update (mode 2026).
const SYNC_HOLD: f64 = 0.15;
/// How long the visual bell tints the window.
const BELL: f64 = 0.12;

pub struct Term {
    pub config: Config,
    pub backend: Backend,
    pub metrics: Metrics,
    /// The font size in use: the configured one, changed by the font size actions.
    pub font_size: f32,
    /// The system appearance as the view last saw it; picks the light theme when there is one.
    pub dark: bool,
    /// A config reload's problem, shown until it is fixed or times out.
    pub notice: Option<Notice>,
    /// The search bar, while it is open.
    pub search: Option<Search>,
    /// Frame and latency measurements (`TERMY_TRACE`).
    pub trace: Option<crate::trace::Shared>,
    /// The terminal surface's size in points, which the grid fills.
    pub surface: (f32, f32),
    /// Reloads the config when its file changes; none headless.
    pub watch: Option<Watch>,
    pub screen: Screen,
    /// Columns and rows of the grid.
    pub size: (u16, u16),
    pub focused: bool,
    /// The blinking cursor's phase: shown or not.
    pub blink_on: bool,
    /// Blinking text is in its hidden phase.
    pub text_blink_off: bool,
    /// Clock time of the last key, click or focus change: blinking restarts from it.
    pub last_input: f64,
    /// The terminal's input modes at the last refresh.
    pub modes: InputModes,
    /// What the input method is composing, drawn at the cursor.
    pub preedit: Option<String>,
    pub pointer: Pointer,
    /// Keys whose press the window kept for itself, so their releases aren't reported.
    pub taken: keys::Taken,
    /// The OSC 8 link under the pointer, underlined and opened by Ctrl/⌘+click.
    pub hover: Option<Hyperlink>,
    /// The shell's working directory (OSC 7), for windows opened from this one.
    pub cwd: Option<PathBuf>,
    /// When the visual bell started, while it shows.
    pub bell: Option<f64>,
    /// When the frame started waiting for a synchronized update to end.
    hold_since: Option<f64>,
    /// The native window, for the bell's attention request; none headless.
    window: Option<WindowHandle>,
    /// Scratch for encoded input.
    out: Vec<u8>,
}

/// How a refresh moves the view through history.
#[derive(Clone, Copy, PartialEq)]
pub enum View {
    Keep,
    /// The oldest line of history.
    Top,
    /// Absolute line (the engine's numbering) at the top of the screen, as near as it goes.
    Line(u64),
    /// Lines towards older output (negative: towards the bottom).
    By(isize),
    Bottom,
}

/// Symbols Nerd Font Mono 3.5.1 (MIT; its icon sets keep their own licenses, see
/// `assets/SymbolsNerdFontMono-LICENSE.txt`), family `metrics::SYMBOLS_FAMILY`: Nerd Font
/// icons when the configured font lacks them. Only icons (`Metrics::icons`) name it, after the
/// cell's own families, so a configured Nerd Font draws its own icons. It takes the place of
/// Rune's built-in Inter, which nothing in the window uses.
static SYMBOLS: &[&[u8]] = &[include_bytes!("../assets/SymbolsNerdFontMono-Regular.ttf")];

/// A window running a shell in `cwd` (the home directory when none), showing `notice` (a
/// problem with the config file) for a while.
pub fn app(config: Config, cwd: Option<PathBuf>, notice: Option<String>) -> App<Term> {
    let metrics = Metrics::measure(&config);
    let transparent = config.window.opacity < 1.0;
    let symbols: &'static [&'static [u8]] = if config.font.builtin_symbols {
        SYMBOLS
    } else {
        &[]
    };
    let trace = crate::trace::new();
    let traced = trace.clone();
    let spec = AppSpec {
        fonts: symbols,
        ..spec(&metrics)
    };
    let app = hooks(App::new(spec).init(move || {
        let mut term = Term::new(config, metrics);
        term.cwd = cwd;
        term.notice = notice.map(|text| Notice {
            text,
            since: 0.0,
            alert: true,
        });
        term.trace = traced;
        term
    }));
    let app = crate::trace::hooks(app, trace.as_ref());
    let handle = app.handle();
    app.transparent(transparent)
        .on_ready(move |window: &WindowHandle| {
            let window = window.clone();
            let watcher = handle.clone();
            handle.update(move |s: &mut Term, _| {
                s.window = Some(window);
                s.watch = crate::reload::watch(watcher);
            });
        })
}

/// The window-wide hooks: keys before focus navigation (lone modifiers too, for the kitty
/// protocol), focus, the input method.
pub fn hooks(app: App<Term>) -> App<Term> {
    app.on_key_capture(keys::on_key)
        .on_key_up_capture(keys::on_key_up)
        .modifier_keys()
        .on_focus(on_focus)
        .on_ime(on_ime)
}

pub fn spec(metrics: &Metrics) -> AppSpec<Term> {
    AppSpec {
        min_size: Some(metrics.window_size(20, 4)),
        scenes: scenes::SCENES,
        setup: Some(setup),
        poll: Some(poll),
        on_key: Some(keys::on_key),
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
            font_size: config.font.size,
            config,
            backend: Backend::Pending,
            metrics,
            dark: true,
            notice: None,
            search: None,
            trace: None,
            surface: (0.0, 0.0),
            watch: None,
            screen: Screen::default(),
            size: (80, 24),
            focused: true,
            blink_on: true,
            text_blink_off: false,
            last_input: 0.0,
            modes: InputModes::default(),
            preedit: None,
            pointer: Pointer::default(),
            taken: keys::Taken::default(),
            hover: None,
            cwd: None,
            bell: None,
            hold_since: None,
            window: None,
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
        self.apply_theme();
        self.refresh(View::Keep, true);
    }

    fn spawn(&mut self, waker: Waker) {
        let (cols, rows) = self.size;
        let mut opts = SessionOptions::from_config(&self.config, cols, rows);
        opts.pty.cwd = self.cwd.clone();
        opts.terminal.palette = self.theme().terminal_palette();
        match Session::spawn(opts, move || waker()) {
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
            config,
            modes,
            hover,
            dark,
            text_blink_off,
            search,
            ..
        } = self;
        let theme = match &config.light_theme {
            Some(light) if !*dark => light,
            _ => &config.theme,
        };
        let synced = backend.with_terminal(|t| {
            let delta = match view {
                View::Keep => 0,
                View::Top => (t.history_len() - t.display_offset()) as isize,
                View::Line(line) => t.viewport_line(0) as isize - line as isize,
                View::By(n) => n,
                View::Bottom => -(t.display_offset() as isize),
            };
            if delta != 0 {
                t.scroll_display(delta);
            }
            *modes = t.input_modes();
            if let Some(search) = search.as_mut() {
                search.find_visible(t);
            }
            let selection = t.selection().copied();
            let mut look = Look {
                metrics,
                selection: selection.as_ref(),
                selection_bg: theme.selection,
                hover: hover.as_ref(),
                blink_off: *text_blink_off,
                search: search.as_ref().map(|s| Found {
                    matches: &s.visible,
                    current: s.current,
                    bg: theme.palette[3],
                    current_bg: theme.palette[1],
                    fg: theme.background,
                }),
            };
            let mut synced = screen.sync(t, &look, full);
            if synced.selection_hit {
                t.clear_selection();
                look.selection = None;
                synced = screen.sync(t, &look, true);
                synced.changed = true;
            }
            t.clear_damage();
            synced.changed
        });
        synced.unwrap_or(false)
    }

    /// Encodes with `f`, under the terminal's current input modes, into the scratch buffer and
    /// writes the result to the shell. Returns whether there was anything to write.
    pub fn send_with(&mut self, f: impl FnOnce(&InputModes, &mut Vec<u8>)) -> bool {
        if let Some(modes) = self.backend.with_terminal(|t| t.input_modes()) {
            self.modes = modes;
        }
        let mut out = std::mem::take(&mut self.out);
        out.clear();
        f(&self.modes, &mut out);
        let sent = !out.is_empty();
        if sent {
            self.backend.write(&out);
        }
        self.out = out;
        sent
    }

    /// [`Term::send_with`] for typed input (a key, a paste, an input method's text), which
    /// brings the view back to the bottom as in other terminals. Reports (focus, mouse) leave
    /// a scrolled-back view where it is.
    pub fn type_with(&mut self, f: impl FnOnce(&InputModes, &mut Vec<u8>)) {
        if self.send_with(f) {
            self.refresh(View::Bottom, false);
        }
    }

    /// Restarts the cursor's blink, shown.
    pub fn touch(&mut self, tx: &Tx) {
        self.last_input = tx.clock();
        self.blink_on = true;
    }

    /// The theme in use: the light one under a light system appearance, when configured.
    pub fn theme(&self) -> &Theme {
        match &self.config.light_theme {
            Some(light) if !self.dark => light,
            _ => &self.config.theme,
        }
    }

    pub fn copy(&mut self, tx: &mut Tx) {
        let text = self.selected_text();
        if !text.is_empty() {
            tx.copy(text);
        }
    }

    pub fn selected_text(&mut self) -> String {
        self.backend
            .with_terminal(|t| t.selection_text())
            .unwrap_or_default()
    }

    /// The terminal's selection.
    pub fn selection(&mut self) -> Option<Selection> {
        self.backend
            .with_terminal(|t| t.selection().copied())
            .flatten()
    }

    /// The absolute point of viewport cell `(col, row)`.
    pub fn point(&mut self, col: u16, row: u16) -> Option<Point> {
        self.backend.with_terminal(|t| Point {
            line: t.viewport_line(row),
            col,
        })
    }

    pub fn select_start(&mut self, at: Point, mode: SelectionMode) {
        self.backend.with_terminal(|t| t.select(at, mode));
        self.refresh(View::Keep, false);
    }

    pub fn select_extend(&mut self, to: Point) {
        self.backend.with_terminal(|t| t.select_to(to));
        self.refresh(View::Keep, false);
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

    /// Steps blinking text (SGR 5) on the clock, asking for a wake at the next phase. It blinks
    /// only while some is on screen and the window is focused; otherwise it shows.
    fn text_blink(&mut self, now: f64, tx: &mut Tx) -> bool {
        let off = if self.focused && self.screen.blinking_text() {
            let phase = (now / TEXT_BLINK).floor();
            tx.wake_after(Duration::from_secs_f64((phase + 1.0) * TEXT_BLINK - now));
            !(phase as u64).is_multiple_of(2)
        } else {
            false
        };
        if off == self.text_blink_off {
            return false;
        }
        self.text_blink_off = off;
        self.refresh(View::Keep, true);
        true
    }

    /// Hands the terminal's events to the window: its title, clipboard writes (OSC 52), the
    /// bell, the working directory (OSC 7) and notifications (OSC 9/777, shown as a notice and,
    /// in a window without focus, an attention request: Rune has no desktop notifications at
    /// the pin). Clipboard reads are refused. Returns whether anything drawn changed.
    fn events(&mut self, now: f64, tx: &mut Tx) -> bool {
        let (mut bell, mut cwd, mut notification, mut resize) = (false, None, None, None);
        self.backend.with_terminal(|t| {
            for event in t.drain_events() {
                match event {
                    Event::Bell => bell = true,
                    Event::Cwd(path) => cwd = Some(PathBuf::from(path)),
                    Event::Title(title) => tx.set_title(if title.is_empty() {
                        "Termy".to_owned()
                    } else {
                        title
                    }),
                    Event::ClipboardStore {
                        selection: b'c',
                        data,
                    } => tx.copy(String::from_utf8_lossy(&data).into_owned()),
                    Event::ResizeRequest { cols, rows } => resize = Some((cols, rows)),
                    Event::Notification { title, body } => {
                        notification = Some(match (title.is_empty(), body.is_empty()) {
                            (true, _) => body,
                            (false, true) => title,
                            (false, false) => format!("{title}: {body}"),
                        });
                    }
                    _ => {}
                }
            }
        });
        if let Some(path) = cwd {
            tx.set_represented_file(Some(path.clone()));
            self.cwd = Some(path);
        }
        if let Some((cols, rows)) = resize {
            self.program_resize(cols, rows, &rune::displays(), tx);
        }
        let noticed = notification.is_some() || resize.is_some();
        if let Some(text) = notification {
            self.notice = Some(Notice {
                text,
                since: now,
                alert: false,
            });
            if !self.focused
                && let Some(window) = &self.window
            {
                window.flash(true);
            }
        }
        if !bell {
            return noticed;
        }
        if !self.focused {
            if let Some(window) = &self.window {
                window.flash(true);
            }
            return noticed;
        }
        // A focused window tints for a moment: one wake to end it, at most one bell per tint.
        if self.bell.is_some() {
            return noticed;
        }
        self.bell = Some(now);
        tx.wake_after(Duration::from_secs_f64(BELL));
        true
    }

    /// A program resized the screen to `cols` x `rows` (DECCOLM, DECSCPP or XTWINOPS 8, which
    /// the engine allows only under DEC mode 40). The window follows when a window that size fits
    /// on one of `displays` at the current font size, and the next layout resizes the pty to
    /// match; otherwise (or with no display known) the screen goes back to the window's grid.
    pub fn program_resize(
        &mut self,
        cols: u16,
        rows: u16,
        displays: &[rune::Display],
        tx: &mut Tx,
    ) {
        let (w, h) = self.metrics.window_size(cols, rows);
        let fits = displays.iter().any(|d| {
            let scale = d.scale.max(1.0) as f32;
            w <= d.size.0 as f32 / scale && h <= d.size.1 as f32 / scale
        });
        if fits {
            tx.resize_window_instant((w, h));
        } else {
            let (cols, rows) = self.size;
            self.backend.with_terminal(|t| t.resize(cols, rows));
        }
        self.refresh(View::Keep, true);
    }

    /// Ends the visual bell once its time is up.
    fn bell_done(&mut self, now: f64) -> bool {
        match self.bell {
            Some(since) if now - since >= BELL => {
                self.bell = None;
                true
            }
            _ => false,
        }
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
    s.spawn(waker);
}

fn poll(s: &mut Term, now: f64, tx: &mut Tx) -> bool {
    tx.instant();
    if let Some(trace) = &s.trace {
        trace.borrow_mut().poll();
    }
    if s.backend.exited() {
        if let Some(trace) = &s.trace {
            trace.borrow_mut().write();
        }
        tx.close_window();
        return false;
    }
    let mut changed = s.events(now, tx) | s.bell_done(now) | s.notice_done(now, tx);
    if s.holding(now, tx) {
        return changed;
    }
    changed |= s.refresh(View::Keep, false);
    if changed && let Some(trace) = &s.trace {
        trace.borrow_mut().changed();
    }
    s.text_blink(now, tx) | s.blink(now, tx) || changed
}

/// The terminal surface was laid out: fit the grid to it.
pub fn on_layout(s: &mut Term, [_, _, w, h]: [f32; 4], tx: &mut Tx) {
    tx.instant();
    s.surface = (w, h);
    if !s.regrid(tx.scale()) {
        tx.live_only();
    }
}

impl Term {
    /// Fits the grid to the surface with the current metrics, resizing (and reflowing) the
    /// terminal when its size changes. Returns whether it did.
    pub fn regrid(&mut self, scale: f32) -> bool {
        let size = self.metrics.grid_size(self.surface.0, self.surface.1);
        let cell = |len: f32| (len * scale).round().clamp(1.0, f32::from(u16::MAX)) as u16;
        let cell_px = (cell(self.metrics.cell_w), cell(self.metrics.cell_h));
        self.backend
            .with_terminal(|t| t.set_cell_pixel_size(cell_px.0, cell_px.1));
        if size == self.size {
            return false;
        }
        self.size = size;
        let px = |cells: u16, cell: f32| {
            (f32::from(cells) * cell * scale).min(f32::from(u16::MAX)) as u16
        };
        let (cell_w, cell_h) = (self.metrics.cell_w, self.metrics.cell_h);
        self.backend
            .resize(size.0, size.1, (px(size.0, cell_w), px(size.1, cell_h)));
        self.refresh(View::Keep, true);
        true
    }
}

pub fn on_paste(s: &mut Term, text: &str, tx: &mut Tx) {
    tx.instant();
    if s.search.is_some() {
        s.search_type(text);
        return;
    }
    s.touch(tx);
    s.type_with(|modes, out| encode_paste(text, modes, out));
}

fn on_focus(s: &mut Term, focused: bool, tx: &mut Tx) {
    tx.instant();
    s.focused = focused;
    if !focused {
        s.taken.clear();
    }
    s.touch(tx);
    if focused && let Some(window) = &s.window {
        window.flash(false);
    }
    s.send_with(|modes, out| encode_focus(focused, modes, out));
}

fn on_ime(s: &mut Term, ime: &Ime, tx: &mut Tx) -> bool {
    tx.instant();
    match ime {
        Ime::Commit(text) if s.search.is_some() => {
            s.search_type(text);
            true
        }
        Ime::Commit(text) => {
            s.preedit = None;
            s.touch(tx);
            s.type_with(|_, out| out.extend_from_slice(text.as_bytes()));
            true
        }
        Ime::Preedit(text, ..) => {
            s.preedit = (!text.is_empty()).then(|| text.clone());
            true
        }
        _ => false,
    }
}
