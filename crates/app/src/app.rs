//! The app's state and how it meets Rune: a window of tabs, each a tree of panes with a
//! terminal in each; startup, the poll that brings the panes on screen up to date with their
//! terminals on each wake, window focus, the input method, paste and copy.

use std::path::PathBuf;
use std::time::Duration;

use rune::{
    App, AppHandle, AppSpec, Chrome, CloseResponse, Ime, Titlebar, Tx, Waker, WindowHandle,
};
use termy_engine::config::{TabBar, Theme, Watch};
use termy_engine::{
    Config, Direction, Event, InputModes, Point, Selection, SelectionMode, Session, SessionOptions,
    Terminal, encode_focus, encode_paste,
};

use crate::backend::Backend;
use crate::chrome::{BAND, LIGHTS};
use crate::layout::{PaneId, Rect};
use crate::metrics::Metrics;
use crate::pane::Pane;
use crate::reload::Notice;
use crate::tabs::{Closing, Confirm, Tab};
use crate::{keys, scenes, view};

/// Half a blink cycle.
const BLINK: f64 = 0.6;
/// Half a cycle of blinking text (SGR 5): shown, then hidden, as slow as xterm's.
const TEXT_BLINK: f64 = 0.8;
/// A cursor stops blinking (and the window stops drawing) this long after the last input, as
/// GTK's cursor blink timeout does.
const BLINK_STOP: f64 = 15.0;
/// How long the visual bell tints the window.
const BELL: f64 = 0.12;

pub struct Term {
    pub config: Config,
    pub metrics: Metrics,
    /// The font size in use: the configured one, changed by the font size actions.
    /// The system appearance as the view last saw it; picks the light theme when there is one.
    pub dark: bool,
    /// A config reload's problem, shown until it is fixed or times out.
    pub notice: Option<Notice>,
    /// Frame and latency measurements (`TERMY_TRACE`).
    pub trace: Option<crate::trace::Shared>,
    /// Reloads the config when its file changes; none headless.
    pub watch: Option<Watch>,
    /// Reaches this window from other threads; none headless.
    pub handle: Option<AppHandle<Term>>,
    pub tabs: Vec<Tab>,
    /// The tab on screen.
    pub active: usize,
    /// The window has the keyboard.
    pub focused: bool,
    /// The blinking cursor's phase: shown or not.
    pub blink_on: bool,
    /// Blinking text is in its hidden phase.
    pub text_blink_off: bool,
    /// Clock time of the last key, click or focus change: blinking restarts from it.
    pub last_input: f64,
    /// What the input method is composing, drawn at the focused pane's cursor.
    pub preedit: Option<String>,
    /// Keys whose press the window kept for itself, so their releases aren't reported.
    pub taken: keys::Taken,
    /// When the visual bell started, while it shows.
    pub bell: Option<f64>,
    /// A close waiting for the user to confirm it.
    pub confirm: Option<Confirm>,

    /// The tab under the pointer in the tab bar.
    pub tab_hover: Option<usize>,
    /// The tabs show their numbers: the tab switch modifier is held.
    pub tab_hints: bool,
    /// The tab bar shown or hidden by `toggle_tab_bar_visibility`, over `[window] tab_bar`.
    pub tab_bar_shown: Option<bool>,
    /// The tab being dragged along the tab row, and how far it is off its place.
    pub tab_drag: Option<crate::tabs::TabDrag>,
    pub tab_offset: rune::Live<[f32; 2]>,
    /// The panes' area at the last layout, from its own top left, in points.
    pub area: Rect,
    /// Where the panes' area starts down the window: below the band.
    pub area_top: f32,
    local_only: bool,
    /// Device pixels a point at the last layout.
    pub scale: f32,
    /// The window is closing: nothing more to do.
    pub closed: bool,
    /// The pane input goes to for the event being handled, when not the focused one (the
    /// pane under the pointer).
    target: Option<PaneId>,
    pub(crate) next_id: PaneId,
    /// Wakes the window when a shell writes; new panes' sessions take a copy.
    waker: Option<Waker>,
    /// The window title last set.
    pub title: String,
    /// The native window, for the bell's attention request; none headless.
    pub(crate) window: Option<WindowHandle>,
    /// Scratch for encoded input.
    out: Vec<u8>,
    /// The platform features' state: notifications, placement, updates, overlays.
    pub extras: crate::extras::Extras,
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

/// A window of `[window] width` x `height` running a shell (or `command`) in `cwd` (the home
/// directory when none), showing `notice` (a problem with the config file, or its migration)
/// for a while.
pub fn app(
    config: Config,
    cwd: Option<PathBuf>,
    command: Vec<String>,
    notice: Option<Notice>,
) -> App<Term> {
    let scale = rune::displays().first().map_or(1.0, |d| d.scale as f32);
    let metrics = Metrics::measure(&config, scale);
    let os = std::env::consts::OS;
    let transparent = crate::backdrop::transparent(&config.window, os);
    let window_backdrop = crate::backdrop::requested(&config.window, os);
    let scheme = crate::backdrop::scheme(&config);
    let symbols: &'static [&'static [u8]] = if config.font.builtin_symbols {
        SYMBOLS
    } else {
        &[]
    };
    let trace = crate::trace::new();
    let traced = trace.clone();
    let spec = AppSpec {
        fonts: symbols,
        size: (config.window.width, config.window.height),
        ..spec(&metrics)
    };
    let app = hooks(App::new(spec).init(move || {
        let mut term = Term::new(config, &metrics);
        term.tab_mut().panes[0].cwd = cwd;
        term.tab_mut().panes[0].command = command;
        term.notice = notice;
        term.trace = traced;
        term
    }));
    let app = crate::trace::hooks(app, trace.as_ref());
    let handle = app.handle();
    app.transparent(transparent)
        .window_backdrop(window_backdrop)
        .color_scheme(scheme)
        .on_close_request(on_close_request)
        .on_ready(move |window: &WindowHandle| {
            crate::trace::first_frame();
            let window = window.clone();
            let watcher = handle.clone();
            handle.update(move |s: &mut Term, _| {
                s.window = Some(window);
                s.handle = Some(watcher.clone());
                s.watch = crate::reload::watch(watcher);
            });
        })
}

/// The window-wide hooks: keys before focus navigation (lone modifiers too, for the kitty
/// protocol), focus, the input method; and the titlebar the tab row lives in, with the
/// traffic lights in its band on macOS.
pub fn hooks(app: App<Term>) -> App<Term> {
    app.on_key_capture(keys::on_key)
        .on_key_up_capture(keys::on_key_up)
        .modifier_keys()
        .on_focus(on_focus)
        .on_ime(on_ime)
        .chrome(Chrome {
            full_size_content: true,
            traffic_lights: Some(LIGHTS),
            drag_regions: true,
        })
        .titlebar(Titlebar::new(BAND).traffic_lights(LIGHTS.0, LIGHTS.1))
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
    pub fn new(config: Config, metrics: &Metrics) -> Term {
        Term {
            config,
            metrics: *metrics,
            dark: true,
            notice: None,
            trace: None,
            watch: None,
            handle: None,
            tabs: vec![Tab::new(Pane::new(1, None, metrics))],
            active: 0,
            focused: true,
            blink_on: true,
            text_blink_off: false,
            last_input: 0.0,
            preedit: None,
            taken: keys::Taken::default(),
            bell: None,
            confirm: None,

            tab_hover: None,
            tab_hints: false,
            tab_bar_shown: None,
            tab_drag: None,
            tab_offset: rune::Live::new([0.0, 0.0]),
            area: [0.0; 4],
            area_top: 0.0,
            local_only: false,
            scale: metrics.scale,
            closed: false,
            target: None,
            next_id: 2,
            waker: None,
            title: String::new(),
            window: None,
            out: Vec::new(),
            extras: Default::default(),
        }
    }

    pub fn with_defaults() -> Term {
        let config = Config::default();
        let metrics = Metrics::measure(&config, 1.0);
        Term::new(config, &metrics)
    }

    /// The pane input goes to: the one an event is for, else the current tab's focused pane.
    fn current(&self) -> PaneId {
        self.target.unwrap_or(self.tab().focus)
    }

    pub fn pane(&self) -> &Pane {
        let id = self.current();
        let tab = self.tab();
        tab.pane(id).unwrap_or_else(|| tab.focused())
    }

    pub fn pane_mut(&mut self) -> &mut Pane {
        let id = self.current();
        let tab = &mut self.tabs[self.active];
        let at = tab.panes.iter().position(|p| p.id == id).unwrap_or(0);
        &mut tab.panes[at]
    }

    /// Runs `f` with pane `id` taking the input.
    pub fn on_pane<R>(&mut self, id: PaneId, f: impl FnOnce(&mut Term) -> R) -> R {
        let before = self.target.replace(id);
        let out = f(self);
        self.target = before;
        out
    }

    /// Shows `bytes` in the current pane's terminal with no shell (a scene, or a message).
    pub fn show(&mut self, bytes: &[u8]) {
        self.local_only = true;
        self.show_local(bytes);
    }

    fn show_local(&mut self, bytes: &[u8]) {
        let size = self.pane().size;
        self.pane_mut().backend = Backend::local(&self.config, size.0, size.1, bytes);
        self.apply_theme();
        self.refresh(View::Keep, true);
    }

    /// Starts pane `id`'s shell; in a window without shells (headless, a scene, a test), an
    /// empty terminal the app feeds.
    pub fn start(&mut self, id: PaneId) {
        let shells = !rune::is_headless() && !self.local_only;
        self.on_pane(id, |s| match s.waker.clone() {
            Some(waker) if shells => s.spawn(waker),
            _ => s.show_local(b""),
        });
    }

    fn spawn(&mut self, waker: Waker) {
        let pane = self.pane();
        let (cols, rows) = pane.size;
        let mut opts = match pane.command.split_first() {
            Some((program, args)) => {
                let mut config = self.config.clone();
                config.shell.program = Some(program.clone());
                config.shell.args = args.to_vec();
                config.shell.integration = false;
                SessionOptions::from_config(&config, cols, rows)
            }
            None => SessionOptions::from_config(&self.config, cols, rows),
        };
        opts.pty.cwd = pane.cwd.clone();
        opts.terminal.palette = self.theme().terminal_palette();
        match Session::spawn(opts, move || waker()) {
            Ok(session) => {
                let scheme = self.color_scheme();
                session.with_terminal(|t| t.set_color_scheme(scheme));
                let scale = self.scale;
                let pane = self.pane_mut();
                pane.backend = Backend::Live(session);
                let metrics = pane.metrics;
                pane.send_size(&metrics, scale, true);
            }
            Err(err) => {
                eprintln!("termy: could not start the shell: {err}");
                let msg = format!("\x1b[31mtermy: could not start the shell: {err}\x1b[0m\r\n");
                self.show_local(msg.as_bytes());
            }
        }
    }

    /// Brings the input pane's screen up to date with its terminal, moving the view first.
    /// Returns whether anything drawn changed.
    pub fn refresh(&mut self, view: View, full: bool) -> bool {
        let id = self.current();
        let theme = match &self.config.light_theme {
            Some(light) if !self.dark => light,
            _ => &self.config.theme,
        };
        let tab = &mut self.tabs[self.active];
        let window = &self.config.window;
        let stepped_back = id != tab.focus && tab.visible().count() > 1;
        let fade = crate::focus::fade(window).filter(|_| stepped_back);
        let Some(pane) = tab.panes.iter_mut().find(|p| p.id == id) else {
            return false;
        };
        let cell_alpha = if window.opacity_cells {
            window.opacity.clamp(0.0, 1.0)
        } else {
            1.0
        };
        pane.refresh(theme, self.text_blink_off, cell_alpha, fade, view, full)
    }

    /// Encodes with `f`, under the terminal's current input modes, into the scratch buffer and
    /// writes the result to the input pane's shell. Returns whether there was anything to write.
    pub fn send_with(&mut self, f: impl FnOnce(&InputModes, &mut Vec<u8>)) -> bool {
        let mut out = std::mem::take(&mut self.out);
        out.clear();
        let pane = self.pane_mut();
        if let Some(modes) = pane.backend.with_terminal(|t| t.input_modes()) {
            pane.modes = modes;
        }
        f(&pane.modes, &mut out);
        let sent = !out.is_empty();
        if sent {
            pane.backend.write(&out);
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

    /// Writes `key` to the input pane's shell as its terminal encodes it (its modes, and the
    /// strings a program defined for it with DECUDK), bringing the view back to the bottom.
    pub fn type_key(&mut self, key: &termy_engine::KeyEvent<'_>) {
        let mut out = std::mem::take(&mut self.out);
        out.clear();
        let pane = self.pane_mut();
        let modes = pane.backend.with_terminal(|t| {
            t.encode_key(key, &mut out);
            t.input_modes()
        });
        match modes {
            Some(modes) => pane.modes = modes,
            None => termy_engine::encode_key(key, &pane.modes, &mut out),
        }
        let sent = !out.is_empty();
        if sent {
            pane.backend.write(&out);
        }
        self.out = out;
        if sent {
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

    /// `[window] tab_bar`, or what `toggle_tab_bar_visibility` set over it.
    pub fn tab_bar(&self) -> TabBar {
        match self.tab_bar_shown {
            Some(true) => TabBar::Always,
            Some(false) => TabBar::Never,
            None => self.config.window.tab_bar,
        }
    }

    pub fn copy(&mut self, tx: &mut Tx) {
        let text = self.selected_text();
        if !text.is_empty() {
            tx.copy(text);
        }
    }

    pub fn selected_text(&mut self) -> String {
        self.pane_mut()
            .backend
            .with_terminal(|t| t.selection_text())
            .unwrap_or_default()
    }

    /// The input pane's selection.
    pub fn selection(&mut self) -> Option<Selection> {
        self.pane_mut()
            .backend
            .with_terminal(|t| t.selection().copied())
            .flatten()
    }

    /// The absolute point of viewport cell `(col, row)`.
    pub fn point(&mut self, col: u16, row: u16) -> Option<Point> {
        self.pane_mut().backend.with_terminal(|t| Point {
            line: t.viewport_line(row),
            col,
        })
    }

    pub fn select_start(&mut self, at: Point, mode: SelectionMode) {
        self.pane_mut()
            .backend
            .with_terminal(|t| t.select(at, mode));
        self.refresh(View::Keep, false);
    }

    pub fn select_extend(&mut self, to: Point) {
        self.pane_mut().backend.with_terminal(|t| t.select_to(to));
        self.refresh(View::Keep, false);
    }

    /// Steps the cursor's blink, asking for a wake at the next phase. Blinks only while focused,
    /// for a cursor that asks to, and until `BLINK_STOP` after the last input.
    fn blink(&mut self, now: f64, tx: &mut Tx) -> bool {
        let caret = self.tab().focused().screen.caret.as_ref();
        let wants = self.focused && caret.is_some_and(|c| c.blinking);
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
        let blinking = self.tab().visible().any(|p| p.screen.blinking_text());
        let off = if self.focused && blinking {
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
        self.refresh_visible(true);
        true
    }

    /// Hands every pane's terminal events to the window: titles (the tab's label, and the
    /// window's for the current tab), clipboard writes and reads (OSC 52), the working
    /// directory (OSC 7), what programs report (progress, status, pointer shapes), and
    /// requests for attention (the bell, OSC 9/777/99 notifications), which mark their tab
    /// (notify.rs) or, for a bell in the pane being looked at, tint the window. Returns whether
    /// anything drawn changed.
    fn events(&mut self, now: f64, tx: &mut Tx) -> bool {
        let (mut bells, mut notified, mut resize, mut titled) =
            (Vec::new(), Vec::new(), None, false);
        let mut messages = Vec::new();
        let (active, current) = (self.active, self.tab().focus);
        let alone = self.tabs.len() == 1 && self.tabs[0].panes.len() == 1;
        let mut reads = Vec::new();
        let (mut progress, mut statuses) = (Vec::new(), Vec::new());
        let mut notes = Vec::new();
        let mut shaped = false;
        for (t, tab) in self.tabs.iter_mut().enumerate() {
            for pane in &mut tab.panes {
                let (mut cwd, mut title, mut request) = (None, None, None);
                let mut marks = None;
                let mut shape_set = None;
                let id = pane.id;
                pane.backend.with_terminal(|t| {
                    for event in t.drain_events() {
                        match event {
                            Event::Bell => bells.push(id),
                            Event::Cwd(path) => cwd = Some(PathBuf::from(path)),
                            Event::Title(text) => title = Some(text),
                            Event::ClipboardStore {
                                selection: b'c',
                                data,
                            } => tx.copy(String::from_utf8_lossy(&data).into_owned()),
                            Event::ClipboardLoad { selection } => {
                                reads.push((id, selection, false))
                            }
                            Event::Progress(p) => progress.push((id, p)),
                            Event::DesktopNotification(n) => notes.push((id, Note::Show(n))),
                            Event::CloseNotification { .. } => notes.push((id, Note::Close)),
                            Event::NotificationsAliveQuery { id: query } => {
                                notes.push((id, Note::Alive(query)))
                            }
                            Event::ProgramStatus => statuses.push(id),
                            Event::PointerShape(shape) => shape_set = Some(shape),
                            Event::ClipboardReadRequest { selection } => {
                                reads.push((id, selection, true))
                            }
                            Event::ResizeRequest { cols, rows } => request = Some((cols, rows)),
                            Event::Notification { title, body } => {
                                notified.push(id);
                                messages.push((id, title, body));
                            }
                            _ => {}
                        }
                    }
                    if cwd.is_some() || title.is_some() {
                        let line = t
                            .command_line()
                            .map(|c| c.split_whitespace().collect::<Vec<_>>().join(" "));
                        marks = Some((command_running(t), line));
                    }
                });
                if let Some((running, line)) = marks {
                    pane.command_running = running;
                    pane.command_line = line;
                }
                if let Some(shape) = shape_set {
                    pane.pointer_shape = shape;
                    shaped = true;
                }
                if let Some(path) = cwd {
                    if t == active && pane.id == current {
                        tx.set_represented_file(Some(path.clone()));
                    }
                    pane.cwd = Some(path);
                    titled = true;
                }
                if let Some(text) = title {
                    crate::title::set(pane, text, &self.config.tabs);
                    titled = true;
                }
                // Only a window showing one pane follows a program's resize; elsewhere the
                // screen goes back to the pane's grid.
                if let Some(size) = request {
                    if alone {
                        resize = Some(size);
                    } else {
                        let (cols, rows) = pane.size;
                        pane.backend.with_terminal(|t| t.resize(cols, rows));
                    }
                }
            }
        }
        if titled {
            self.update_title(tx);
        }
        for &(id, selection, ask) in &reads {
            self.clipboard_read(id, selection, ask, tx);
        }
        for &(id, p) in &progress {
            self.progress_reported(id, p, now);
        }
        let noted = !notes.is_empty();
        for (id, note) in notes {
            match note {
                Note::Show(n) => self.desktop_notification(id, *n),
                Note::Close => self.close_notification(id),
                Note::Alive(query) => self.notifications_alive(id, &query),
            }
        }
        statuses.dedup();
        for &id in &statuses {
            self.status_changed(id, now);
        }
        if let Some((cols, rows)) = resize {
            self.program_resize(cols, rows, &rune::displays(), tx);
        }
        let shown = |s: &Term, id: PaneId| s.focused && s.tab().visible().any(|p| p.id == id);
        let (here, elsewhere): (Vec<PaneId>, Vec<PaneId>) =
            bells.into_iter().partition(|&id| shown(self, id));
        let noticed = titled
            || !notified.is_empty()
            || !here.is_empty()
            || !elsewhere.is_empty()
            || resize.is_some()
            || !reads.is_empty()
            || !progress.is_empty()
            || !statuses.is_empty()
            || noted
            || shaped;
        for pane in notified.into_iter().chain(elsewhere) {
            self.program_notified(pane);
        }
        for (pane, title, body) in messages {
            self.system_notify(
                pane,
                crate::platform::system_notify::Note::message(title, body),
                false,
            );
        }

        // A bell in a pane on screen tints the window for a moment: one wake to end it, at
        // most one bell per tint.
        if here.is_empty() || self.bell.is_some() {
            return noticed;
        }
        self.bell = Some(now);
        tx.wake_after(Duration::from_secs_f64(BELL));
        true
    }

    /// Titles the window after the current tab.
    pub fn update_title(&mut self, tx: &mut Tx) {
        let mut label = crate::title::tab(self.tab(), &self.config.tabs);
        if self.config.window.show_termy_in_titlebar {
            label.push_str(" — Termy");
        }
        if label != self.title {
            tx.set_title(label.clone());
            self.title = label;
        }
    }

    /// A program resized the screen to `cols` x `rows` (DECCOLM, DECSCPP or XTWINOPS 8, which
    /// the engine allows only under DEC mode 40). The window follows when a window that size fits
    /// on one of `displays` at the current font size, and the next layout resizes the pty to
    /// match; otherwise (or with no display known) the screen goes back to the pane's grid.
    pub fn program_resize(
        &mut self,
        cols: u16,
        rows: u16,
        displays: &[rune::Display],
        tx: &mut Tx,
    ) {
        let (w, h) = self.pane().metrics.window_size(cols, rows);
        let h = h + self.area_top;
        let fits = displays.iter().any(|d| {
            let scale = d.scale.max(1.0) as f32;
            w <= d.size.0 as f32 / scale && h <= d.size.1 as f32 / scale
        });
        if fits {
            tx.resize_window_instant((w, h));
        } else {
            let (cols, rows) = self.pane().size;
            self.pane_mut()
                .backend
                .with_terminal(|t| t.resize(cols, rows));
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

    /// Closes panes whose shell has exited (and their tab with the last, the window with the
    /// last tab). Returns whether any closed.
    fn reap(&mut self, tx: &mut Tx) -> bool {
        let exited: Vec<(usize, PaneId)> = self
            .tabs
            .iter()
            .enumerate()
            .flat_map(|(t, tab)| {
                tab.panes
                    .iter()
                    .filter(|p| p.backend.exited())
                    .map(move |p| (t, p.id))
            })
            .collect();
        for &(_, id) in exited.iter().rev() {
            if self.closed {
                break;
            }
            if let Some(t) = self.tabs.iter().position(|tab| tab.pane(id).is_some()) {
                self.remove_pane(t, id, tx);
            }
        }
        !exited.is_empty()
    }
}

/// A notification request from a pane, read with its other events and acted on after them.
enum Note {
    Show(Box<termy_engine::DesktopNotification>),
    Close,
    Alive(String),
}

/// Under OSC 133 marks, whether a command runs (output started, not finished); none without
/// marks.
fn command_running(t: &Terminal) -> Option<bool> {
    match t.last_command() {
        Some(command) => Some(!command.finished),
        None => t.prompt_line(None, Direction::Backward).map(|_| false),
    }
}

fn setup(s: &mut Term, waker: Waker) {
    s.waker = Some(waker);
    let id = s.tab().focus;
    if !matches!(s.pane().backend, Backend::Pending) {
        return;
    }
    s.start(id);
}

fn poll(s: &mut Term, now: f64, tx: &mut Tx) -> bool {
    tx.instant();
    if let Some(trace) = &s.trace {
        trace.borrow_mut().poll();
    }
    let reaped = s.reap(tx);
    if s.closed {
        if let Some(trace) = &s.trace {
            trace.borrow_mut().write();
        }
        return false;
    }
    let mut changed = reaped
        | s.events(now, tx)
        | s.bell_done(now)
        | s.notice_done(now, tx)
        | s.progress_done(now, tx)
        | s.sync_search();
    s.animate_images(now, tx);
    let ids: Vec<PaneId> = s.tab().visible().map(|p| p.id).collect();
    for id in ids {
        changed |= s.on_pane(id, |s| {
            if let Some(due) = s.pane_mut().backend.commit_due_sync() {
                tx.wake_after(due);
            }
            s.refresh(View::Keep, false)
        });
    }
    changed |= s.poll_extras(now, !changed, tx);
    if changed && let Some(trace) = &s.trace {
        trace.borrow_mut().changed();
    }
    s.text_blink(now, tx) | s.blink(now, tx) || changed
}

/// The panes' area was laid out: fit every pane on screen to it.
pub fn on_area(s: &mut Term, [_, top, w, h]: [f32; 4], tx: &mut Tx) {
    tx.instant();
    if tx.scale() != s.scale {
        s.remeasure(tx.scale());
    }
    let moved = [0.0, 0.0, w, h] != s.area || top != s.area_top;
    s.area = [0.0, 0.0, w, h];
    s.area_top = top;
    let regridded = s.lay_out();
    if regridded {
        s.refresh_visible(true);
    }
    if !moved && !regridded {
        tx.live_only();
    }
}

pub fn on_paste(s: &mut Term, text: &str, tx: &mut Tx) {
    tx.instant();
    if tx.focused() == Some(crate::rename::FIELD)
        && let Some(field) = s.tab_mut().rename.as_mut()
    {
        field.paste(&text.replace(['\r', '\n'], " "));
        return;
    }
    if s.pane().search.is_some() {
        s.search_type(text);
        return;
    }
    s.touch(tx);
    s.type_with(|modes, out| encode_paste(text, modes, out));
}

pub fn on_focus(s: &mut Term, focused: bool, tx: &mut Tx) {
    tx.instant();
    s.focused = focused;
    if focused {
        s.tab_mut().attention = false;
    }
    if !focused {
        s.taken.clear();
        s.tab_hints = false;
    }
    s.touch(tx);
    if focused && let Some(window) = &s.window {
        window.flash(false);
    }
    s.send_with(|modes, out| encode_focus(focused, modes, out));
}

/// The window's close button or the system asked to close: first ask when a program other
/// than a shell runs in a pane, or always under `[general] warn_on_quit`.
pub fn on_close_request(s: &mut Term, tx: &mut Tx) -> CloseResponse {
    tx.instant();
    if s.closed {
        return CloseResponse::Close;
    }
    if s.confirm.is_some() {
        return CloseResponse::Defer;
    }
    let running = s.running();
    if running.is_none() && !s.config.general.warn_on_quit {
        return CloseResponse::Close;
    }
    s.confirm = Some(Confirm::Close(Closing::Window, running));
    CloseResponse::Defer
}

fn on_ime(s: &mut Term, ime: &Ime, tx: &mut Tx) -> bool {
    tx.instant();
    match ime {
        Ime::Commit(text) if s.pane().search.is_some() => {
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
