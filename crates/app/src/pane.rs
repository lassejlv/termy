//! One terminal in a tab: its shell (or a terminal the app feeds), the rows Rune draws of it,
//! where it sits, and what input to it needs (modes, the hovered link, the pointer, a search).

use std::path::PathBuf;

use termy_engine::config::Theme;
use termy_engine::{Hyperlink, InputModes, PointerShape, Rgb};

use crate::app::View;
use crate::backend::Backend;
use crate::focus::Fade;
use crate::images::Images;
use crate::layout::{PaneId, Rect};
use crate::metrics::Metrics;
use crate::mouse::Pointer;
use crate::screen::{Look, Screen};
use crate::search::{Found, Search};
use crate::status::Work;

pub struct Pane {
    pub id: PaneId,
    pub backend: Backend,
    pub screen: Screen,
    /// Columns and rows of the grid.
    pub size: (u16, u16),
    /// The pane's cells: the window's, or its own at a zoomed font size.
    pub metrics: Metrics,
    /// Points the pane's font is zoomed by from the configured size (the font size actions);
    /// a config change of the size keeps the difference.
    pub zoom: f32,
    /// Last manual zoom, separate from temporary OSC 50 changes.
    pub user_zoom: f32,
    /// The cell size in device pixels the program was last told.
    cell_px: (u16, u16),
    /// Where the pane sits in the window, in points, at the last layout.
    pub rect: Rect,
    /// The terminal's input modes at the last refresh.
    pub modes: InputModes,
    /// The OSC 8 link under the pointer, underlined and opened by Ctrl/⌘+click.
    pub hover: Option<Hyperlink>,
    /// The plain-text URL or path under the pointer while the open modifier is held.
    pub links: crate::links::Hover,
    /// The shell's working directory (OSC 7): new tabs and panes start there.
    pub cwd: Option<PathBuf>,
    /// A program and its arguments to run instead of the shell (the config editor).
    pub command: Vec<String>,
    /// The title the program set (OSC 0/2).
    pub title: String,
    /// The tab title an OSC 0/2 title with `tab_title_explicit_prefix` set.
    pub explicit: Option<String>,
    /// Under OSC 133 marks: whether a command runs (else the shell is at its prompt).
    pub command_running: Option<bool>,
    pub at_prompt: bool,
    /// The command line the shell sent with OSC 133;C (kitty's `cmdline`).
    pub command_line: Option<String>,
    /// What the program reports about its work (OSC 9;4, OSC 7501).
    pub work: Work,
    /// The pointer shape the program asked for (OSC 22).
    pub pointer_shape: Option<PointerShape>,
    /// Lines of history, and how far back the view is, at the last refresh.
    pub scroll: (usize, usize),
    /// The search bar, while it is open.
    pub search: Option<Search>,
    pub pointer: Pointer,
    /// Inline images, as last read from the terminal.
    pub images: Images,
    /// The font family a program chose for the pane (OSC 50); `zoom` holds its size.
    pub family: Option<String>,
    /// The badge a program set (OSC 1337 SetBadgeFormat), shown large in the top right corner.
    pub badge: String,
    /// The colour a program gave its tab (iTerm2's OSC 6).
    pub tab_color: Option<Rgb>,
    pub split_axis: Option<crate::layout::Axis>,
    pub remote_host: String,
    pub program_id: String,
    pub context: String,
    pub user_vars: Vec<(String, String)>,
    pub logging: crate::logging::Logging,
}

impl Pane {
    pub fn new(id: PaneId, cwd: Option<PathBuf>, metrics: &Metrics) -> Pane {
        Pane {
            id,
            backend: Backend::Pending,
            screen: Screen::default(),
            size: (80, 24),
            metrics: *metrics,
            zoom: 0.0,
            user_zoom: 0.0,
            rect: [0.0; 4],
            modes: InputModes::default(),
            hover: None,
            links: Default::default(),
            cwd,
            command: Vec::new(),
            title: String::new(),
            explicit: None,
            command_running: None,
            at_prompt: false,
            command_line: None,
            work: Work::default(),
            pointer_shape: None,
            scroll: (0, 0),
            search: None,
            pointer: Pointer::default(),
            images: Images::default(),
            cell_px: (0, 0),
            family: None,
            badge: String::new(),
            tab_color: None,
            split_axis: None,
            remote_host: String::new(),
            program_id: String::new(),
            context: String::new(),
            user_vars: Vec::new(),
            logging: Default::default(),
        }
    }

    /// Brings the screen up to date with the terminal, moving the view first. Returns whether
    /// anything drawn changed.
    pub fn refresh(
        &mut self,
        theme: &Theme,
        blink_off: bool,
        cell_alpha: f32,
        fade: Option<Fade>,
        view: View,
        full: bool,
    ) -> bool {
        let metrics = self.metrics;
        let Pane {
            backend,
            screen,
            modes,
            hover,
            links,
            search,
            scroll,
            images,
            ..
        } = self;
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
            *scroll = (t.history_len(), t.display_offset());
            *modes = t.input_modes();
            if let Some(search) = search.as_mut() {
                search.find_visible(t);
            }
            let selection = t.selection().copied();
            let mut look = Look {
                metrics: &metrics,
                selection: selection.as_ref(),
                selection_bg: t.palette().selection_background.unwrap_or(theme.selection),
                selection_fg: t.palette().selection_foreground,
                hover: hover.as_ref(),
                link: links.link.as_ref().map(|l| (l.start, l.end)),
                blink_off,
                search: search.as_ref().map(|s| Found {
                    matches: &s.visible,
                    current: s.current,
                    bg: crate::colors::mix(theme.background, theme.palette[3], 0.35),
                    current_bg: theme.palette[3],
                    fg: theme.background,
                }),
                cell_alpha,
                fade,
            };
            let mut synced = screen.sync(t, &look, full);
            if synced.selection_hit {
                t.clear_selection();
                look.selection = None;
                synced = screen.sync(t, &look, true);
                synced.changed = true;
            }
            t.clear_damage();
            images.sync(t, synced.changed) | synced.changed
        });
        synced.unwrap_or(false)
    }

    /// Fits the grid to the pane's rectangle at `scale` device pixels a point, resizing (and
    /// reflowing) the terminal when its size changes. Returns whether it did.
    pub fn regrid(&mut self, metrics: &Metrics, scale: f32) -> bool {
        let size = metrics.grid_size(self.rect[2], self.rect[3]);
        let resized = size != self.size;
        self.size = size;
        self.send_size(metrics, scale, resized);
        resized
    }

    /// Tells the terminal its cell size in device pixels and, when the grid or the cells
    /// changed (or `force`), the program its size in cells and pixels: image programs
    /// (`kitten icat`, chafa) size what they send by the pixels.
    pub fn send_size(&mut self, metrics: &Metrics, scale: f32, force: bool) {
        let cell = |len: f32| (len * scale).round().clamp(1.0, f32::from(u16::MAX)) as u16;
        let cell_px = (cell(metrics.cell_w), cell(metrics.cell_h));
        self.backend
            .with_terminal(|t| t.set_cell_pixel_size(cell_px.0, cell_px.1));
        if !force && cell_px == self.cell_px {
            return;
        }
        self.cell_px = cell_px;
        let size = self.size;
        let px = |cells: u16, cell: u16| {
            (u32::from(cells) * u32::from(cell)).min(u16::MAX.into()) as u16
        };
        self.backend.resize(
            size.0,
            size.1,
            (px(size.0, cell_px.0), px(size.1, cell_px.1)),
        );
    }

    /// The program in the foreground of the terminal when it isn't the shell, by name: what a
    /// close asks about. Nothing while the cursor is at the prompt of a shell that marks its
    /// commands (OSC 133 C and D), however deep it runs (ssh, a nested shell).
    pub fn running(&self) -> Option<String> {
        let Backend::Live(session) = &self.backend else {
            return None;
        };
        if session.with_terminal(|t| t.at_prompt() && t.last_command().is_some()) {
            return None;
        }
        let foreground = session.foreground_pid()?;
        (foreground != session.pid()).then(|| {
            termy_engine::process_name(foreground).unwrap_or_else(|| "A program".to_owned())
        })
    }
}
