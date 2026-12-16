//! What bound chords do (`[keybindings]`): copy and paste, a new window, the font size,
//! search, scrolling through history and between prompts, selecting the last command's
//! output, clearing the scrollback, and tabs and panes.

use rune::Tx;
use termy_engine::config::Action;
use termy_engine::{Config, Direction, FontRequest, Point, SelectionMode};

use crate::app::{Term, View};
use crate::layout::{Axis, PaneId};
use crate::metrics::Metrics;
use crate::screen::Screen;

/// Font sizes the font size actions stay within, in points.
const FONT_SIZES: std::ops::RangeInclusive<f32> = 4.0..=200.0;

impl Term {
    pub fn run(&mut self, action: Action, tx: &mut Tx) {
        if self.input_paused() {
            match action {
                Action::CloseTab | Action::ClosePane => {
                    self.closed = true;
                    tx.close_window();
                    return;
                }
                Action::Quit
                | Action::MinimizeWindow
                | Action::Copy
                | Action::SelectAll
                | Action::ScrollPageUp
                | Action::ScrollPageDown
                | Action::ScrollToTop
                | Action::ScrollToBottom => {}
                _ => return,
            }
        }
        if self.waiting_for_tab() && (self.remote.is_some() || action != Action::Paste) {
            self.tab_input(crate::tab_input::Input::Action(action));
            return;
        }
        match action {
            Action::Copy => self.copy(tx),
            Action::Paste if self.remote.is_some() => self.remote_paste(None, tx),
            Action::Paste => tx.request_paste(),
            Action::NewWindow => self.new_window(),
            Action::FontSizeUp => self.set_font_size(self.font_size() + 1.0, tx),
            Action::FontSizeDown => self.set_font_size(self.font_size() - 1.0, tx),
            Action::FontSizeReset => self.set_font_size(self.config.font.size, tx),
            Action::ScrollPageUp => self.page(1),
            Action::ScrollPageDown => self.page(-1),
            Action::ScrollToTop => {
                self.refresh(View::Top, false);
            }
            Action::ScrollToBottom => {
                self.refresh(View::Bottom, false);
            }
            Action::ClearScreen => {
                if let crate::backend::Backend::Remote(pane) = &self.pane().backend {
                    pane.clear_screen();
                }
                if self.remote.is_some() {
                    return;
                }
                self.pane_mut()
                    .backend
                    .with_terminal(|t| t.clear_keeping_cursor_line());
                self.refresh(View::Bottom, true);
            }
            Action::ClearScrollback => {
                if let crate::backend::Backend::Remote(pane) = &self.pane().backend {
                    pane.clear_history();
                }
                if self.remote.is_some() {
                    return;
                }
                self.pane_mut().backend.with_terminal(|t| t.clear_history());
                self.refresh(View::Keep, true);
            }
            Action::Search => self.toggle_search(),
            Action::ScrollToPromptPrev => self.jump_prompt(Direction::Backward),
            Action::ScrollToPromptNext => self.jump_prompt(Direction::Forward),
            Action::SelectLastOutput => self.select_last_output(),
            Action::SelectAll => self.select_all(tx),
            Action::SearchNext => self.search_step(Direction::Backward),
            Action::SearchPrevious => self.search_step(Direction::Forward),
            Action::ToggleSearchCaseSensitive => self.toggle_search_case(),
            Action::ToggleSearchRegex => self.toggle_search_regex(),
            Action::CloseSearch => {
                if self.pane().search.is_some() {
                    self.toggle_search();
                }
            }
            Action::NewTab => self.new_tab(),
            Action::CloseTab => self.close_tab(self.active, tx),
            Action::NextTab => self.step_tab(1),
            Action::PrevTab => self.step_tab(-1),
            Action::MoveTabLeft => self.move_tab(-1),
            Action::MoveTabRight => self.move_tab(1),
            Action::SelectTab(n) if n >= 9 => self.select_tab(self.tabs.len() - 1),
            Action::SelectTab(n) => self.select_tab(usize::from(n.max(1)) - 1),
            Action::SplitRight => self.split(Axis::Row),
            Action::SplitDown => self.split(Axis::Column),
            Action::FocusPane(side) => self.focus_side(side),
            Action::FocusPaneAt(place) => self.focus_pane_at(place),
            Action::FocusPaneNext => self.step_pane(1),
            Action::FocusPanePrevious => self.step_pane(-1),
            Action::ResizePane(side) => self.resize_pane(side),
            Action::EqualizePanes => self.equalize(),
            Action::ClosePane => self.close_pane(self.tab().focus, tx),
            Action::ZoomPane => self.toggle_zoom(),
            Action::OpenConfig => self.open_config(tx),
            Action::RenameTab => self.begin_rename(self.active),
            Action::ToggleTabBar => {
                let shown = crate::chrome::shows_tabs(self.tab_bar(), self.tabs.len());
                self.tab_bar_shown = Some(!shown);
            }
            Action::Quit
            | Action::MinimizeWindow
            | Action::RestartApp
            | Action::SwitchTheme
            | Action::PrettifyConfig
            | Action::AppInfo
            | Action::CheckForUpdates
            | Action::ViewReleaseNotes
            | Action::BrowseReleaseNotes
            | Action::SetDefaultTerminal => self.run_app_action(action, tx),
        }
        if !self.closed {
            self.update_title(tx);
        }
    }

    /// Scrolls the view by `pages` screens; positive goes back in history.
    fn page(&mut self, pages: isize) {
        let page = self.pane().size.1.saturating_sub(1).max(1) as isize;
        self.refresh(View::By(pages * page), false);
    }

    /// Puts the previous or next prompt (OSC 133) at the top of the screen; past the newest
    /// one, the view goes back to the bottom.
    fn jump_prompt(&mut self, direction: Direction) {
        let view = self.pane_mut().backend.with_terminal(|t| {
            match t.prompt_line(Some(t.viewport_line(0)), direction) {
                Some(line) => View::Line(line),
                None if direction == Direction::Forward => View::Bottom,
                None => View::Keep,
            }
        });
        self.refresh(view.unwrap_or(View::Keep), false);
    }

    /// Selects every line of the scrollback and the screen, offered as the primary selection.
    fn select_all(&mut self, tx: &mut Tx) {
        let selected = self.pane_mut().backend.with_terminal(|t| {
            let lines = t.lines();
            if lines.is_empty() {
                return false;
            }
            t.select(
                Point {
                    line: lines.start,
                    col: 0,
                },
                SelectionMode::Line,
            );
            t.select_to(Point {
                line: lines.end - 1,
                col: 0,
            });
            true
        });
        if selected == Some(true) {
            self.refresh(View::Keep, true);
            let text = self.selected_text();
            tx.offer_primary_selection(move |_: &Term| text.clone());
        }
    }

    /// Selects the output of the newest command the shell marked (OSC 133), whole lines, and
    /// brings its first line into view.
    fn select_last_output(&mut self) {
        let found = self.pane_mut().backend.with_terminal(|t| {
            let output = t.last_command()?.output;
            if output.is_empty() {
                return None;
            }
            let at = |line: u64| Point { line, col: 0 };
            t.select(at(output.start), SelectionMode::Line);
            t.select_to(at(output.end - 1));
            Some(match t.line_viewport_row(output.start) {
                Some(_) => View::Keep,
                None => View::Line(output.start),
            })
        });
        if let Some(view) = found.flatten() {
            self.refresh(view, false);
        }
    }

    /// The focused pane's font size in points.
    pub fn font_size(&self) -> f32 {
        self.config.font.size + self.pane().zoom
    }

    /// Draws the focused pane's grid at `size` points: its pane keeps its place, its grid gains
    /// or loses columns and rows and its terminal reflows. Other panes keep theirs.
    pub fn set_font_size(&mut self, size: f32, tx: &Tx) {
        let size = size.clamp(*FONT_SIZES.start(), *FONT_SIZES.end());
        if size == self.font_size() {
            return;
        }
        let id = self.pane().id;
        let family = self.pane().family.clone();
        self.set_pane_font(id, family, size - self.config.font.size, tx.scale());
    }

    /// A program in pane `id` asked for another font (OSC 50, allowed by `[security]
    /// allow_font_change`): its pane alone draws in it, as a zoom does, and `#0` goes back to
    /// the configured font.
    pub fn program_font(&mut self, id: PaneId, request: FontRequest, scale: f32) {
        let configured = self.config.font.size;
        let Some(pane) = self.any_pane(id) else {
            return;
        };
        let (family, zoom) = match request {
            FontRequest::Set { family, size } => {
                (Some(family), size.map_or(pane.zoom, |s| s - configured))
            }
            FontRequest::Step(n) => (pane.family.clone(), pane.zoom + n as f32),
            FontRequest::Reset => (None, 0.0),
        };
        self.set_pane_font(id, family, zoom, scale);
    }

    /// Draws pane `id` in `family` (the configured one when none) at `zoom` points over the
    /// configured size, refitting its grid.
    fn set_pane_font(&mut self, id: PaneId, family: Option<String>, zoom: f32, scale: f32) {
        let configured = self.config.font.size;
        let zoom = (configured + zoom).clamp(*FONT_SIZES.start(), *FONT_SIZES.end()) - configured;
        let metrics = pane_metrics(&self.config, &self.metrics, family.as_deref(), zoom, scale);
        let named = family.as_deref().unwrap_or(&self.config.font.family);
        let Some(pane) = self.tabs.iter_mut().find_map(|t| t.pane_mut(id)) else {
            return;
        };
        pane.backend.set_font(named, metrics.style.size);
        pane.family = family;
        pane.zoom = zoom;
        pane.metrics = metrics;
        pane.screen = Screen::default();
        if self.tab().visible().any(|pane| pane.id == id) {
            self.lay_out();
            self.on_pane(id, |s| s.refresh(View::Keep, true));
        }
    }

    /// Measures the cells again (a new font, size or padding, or another scale) and fits every
    /// grid on screen to them: the window's cells, and each pane's own at its size and font.
    /// Panes in other tabs fit theirs when their tab shows.
    pub fn remeasure(&mut self, scale: f32) {
        self.metrics = Metrics::measure(&self.config, scale);
        self.scale = scale;
        let (config, metrics) = (&self.config, &self.metrics);
        for pane in self.tabs.iter_mut().flat_map(|t| &mut t.panes) {
            pane.metrics = pane_metrics(config, metrics, pane.family.as_deref(), pane.zoom, scale);
            pane.screen = Screen::default();
            let family = pane.family.as_deref().unwrap_or(&config.font.family);
            let size = pane.metrics.style.size;
            pane.zoom = size - config.font.size;
            pane.backend.set_font(family, size);
        }
        self.lay_out();
        self.refresh_visible(true);
    }

    /// Opens another window, its shell in this one's working directory (OSC 7).
    fn new_window(&self) {
        if self.remote.is_some() {
            if !self.input_paused()
                && let Some(target) = self.client.as_ref().and_then(|c| c.remote())
            {
                crate::platform::launch::open(
                    self.config.clone(),
                    termy_server::Launch {
                        remote: Some(target.fresh()),
                        ..Default::default()
                    },
                );
            }
            return;
        }
        crate::platform::launch::open_window(
            self.config.clone(),
            self.pane().cwd.clone(),
            Vec::new(),
            None,
        );
    }
}

/// The cells of a pane drawn in `family` (the configured one when none) at `zoom` points over
/// the configured size: the window's own `window` cells when both are the configured ones.
fn pane_metrics(
    config: &Config,
    window: &Metrics,
    family: Option<&str>,
    zoom: f32,
    scale: f32,
) -> Metrics {
    let size = (config.font.size + zoom).clamp(*FONT_SIZES.start(), *FONT_SIZES.end());
    match family {
        None if zoom == 0.0 => *window,
        None => Metrics::measure_at(config, size, scale),
        Some(family) => Metrics::measure_family(config, family, size, scale),
    }
}
