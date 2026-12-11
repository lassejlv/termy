//! What bound chords do (`[keybindings]`): copy and paste, a new window, the font size,
//! search, scrolling through history and between prompts, selecting the last command's
//! output, clearing the scrollback.

use std::sync::atomic::{AtomicU32, Ordering};

use rune::{Tx, WindowSpec, open_window};
use termy_engine::Direction;
use termy_engine::config::Action;

use crate::app::{self, Term, View};
use crate::metrics::Metrics;
use crate::screen::Screen;
use crate::selection::{Point, Selection, Unit};

/// Font sizes the font size actions stay within, in points.
const FONT_SIZES: std::ops::RangeInclusive<f32> = 4.0..=200.0;

impl Term {
    pub fn run(&mut self, action: Action, tx: &mut Tx) {
        match action {
            Action::Copy => self.copy(tx),
            Action::Paste => tx.request_paste(),
            Action::NewWindow => self.new_window(),
            Action::FontSizeUp => self.set_font_size(self.font_size + 1.0, tx),
            Action::FontSizeDown => self.set_font_size(self.font_size - 1.0, tx),
            Action::FontSizeReset => self.set_font_size(self.config.font.size, tx),
            Action::ScrollPageUp => self.page(1),
            Action::ScrollPageDown => self.page(-1),
            Action::ScrollToTop => {
                self.refresh(View::Top, false);
            }
            Action::ScrollToBottom => {
                self.refresh(View::Bottom, false);
            }
            Action::ClearScrollback => {
                self.backend.with_terminal(|t| t.clear_history());
                self.selection = None;
                self.refresh(View::Keep, true);
            }
            Action::Search => self.toggle_search(),
            Action::ScrollToPromptPrev => self.jump_prompt(Direction::Backward),
            Action::ScrollToPromptNext => self.jump_prompt(Direction::Forward),
            Action::SelectLastOutput => self.select_last_output(),
        }
    }

    /// Scrolls the view by `pages` screens; positive goes back in history.
    fn page(&mut self, pages: isize) {
        let page = self.size.1.saturating_sub(1).max(1) as isize;
        self.refresh(View::By(pages * page), false);
    }

    /// Puts the previous or next prompt (OSC 133) at the top of the screen; past the newest
    /// one, the view goes back to the bottom.
    fn jump_prompt(&mut self, direction: Direction) {
        let view = self.backend.with_terminal(|t| {
            match t.prompt_line(Some(t.viewport_line(0)), direction) {
                Some(line) => View::Line(line),
                None if direction == Direction::Forward => View::Bottom,
                None => View::Keep,
            }
        });
        self.refresh(view.unwrap_or(View::Keep), false);
    }

    /// Selects the output of the newest command the shell marked (OSC 133), whole lines, and
    /// brings its first line into view.
    fn select_last_output(&mut self) {
        let found = self.backend.with_terminal(|t| {
            let output = t.last_command()?.output;
            if output.is_empty() {
                return None;
            }
            let first = t.lines().start;
            let at = |line: u64| Point {
                line: (line - first) as usize,
                col: 0,
            };
            let mut selection = Selection::start(t, at(output.start), Unit::Line);
            selection.extend(t, at(output.end - 1));
            let view = match t.line_viewport_row(output.start) {
                Some(_) => View::Keep,
                None => View::Line(output.start),
            };
            Some((selection, view))
        });
        if let Some((selection, view)) = found.flatten() {
            self.selection = Some(selection);
            self.refresh(view, true);
        }
    }

    /// Draws the grid at `size` points: the window keeps its size, the grid gains or loses
    /// columns and rows, and the terminal reflows.
    pub fn set_font_size(&mut self, size: f32, tx: &Tx) {
        let size = size.clamp(*FONT_SIZES.start(), *FONT_SIZES.end());
        if size == self.font_size {
            return;
        }
        self.font_size = size;
        self.remeasure(tx.scale());
    }

    /// Measures the cells again (a new font or padding) and fits the grid to them.
    pub fn remeasure(&mut self, scale: f32) {
        self.metrics = Metrics::measure_at(&self.config, self.font_size);
        self.screen = Screen::default();
        if !self.regrid(scale) {
            self.refresh(View::Keep, true);
        }
    }

    /// Opens another window, its shell in this one's working directory (OSC 7).
    fn new_window(&self) {
        static NEXT: AtomicU32 = AtomicU32::new(2);
        let key = format!("termy-{}", NEXT.fetch_add(1, Ordering::Relaxed));
        open_window(WindowSpec::from_app(
            key,
            app::app(self.config.clone(), self.cwd.clone(), None),
        ));
    }
}
