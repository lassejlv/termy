//! Search through the scrollback: a find panel in the top right corner (`find`) that takes the
//! keyboard while it is open, every match on screen highlighted, and the current match
//! scrolled into view.
//! Enter goes to the next older match, Shift+Enter (or Down) to the next newer one, both
//! wrapping around; Escape closes the bar.

use rune::{Key, KeyEvent, TextEdit, Tx};
use termy_engine::{Case, Direction, Match, Point, Query, RegexError, Rgb, Terminal};

use crate::app::{Term, View};

/// Most matches counted; more show as "9999+".
pub const COUNT_CAP: usize = 9999;
/// Most matches highlighted on one screen.
const VISIBLE_CAP: usize = 4096;

#[derive(Default)]
pub struct Search {
    /// The query as typed: Rune's text field, with its own selection, editing and undo.
    pub field: TextEdit,
    /// The text last searched for.
    pub text: String,
    query: Option<Query>,
    pub current: Option<Match>,
    /// The current match's place counting from the newest, and how many there are (at most
    /// [`COUNT_CAP`]).
    pub count: (usize, usize),
    /// The matches on screen, oldest first.
    pub visible: Vec<Match>,
    /// Upper and lower case differ; otherwise smart case (sensitive once the text has an
    /// upper case letter).
    pub case_sensitive: bool,
    /// The text is a regular expression.
    pub regex: bool,
    /// Why the text isn't a regular expression, while it isn't.
    pub error: Option<RegexError>,
}

/// What a sync needs to highlight matches.
#[derive(Clone, Copy)]
pub struct Found<'a> {
    pub matches: &'a [Match],
    pub current: Option<Match>,
    pub bg: Rgb,
    pub current_bg: Rgb,
    /// The current match's text colour; other matches keep their own.
    pub fg: Rgb,
}

impl Found<'_> {
    /// The columns matches cover on absolute `line` (first and last, inclusive), and whether
    /// each is the current match.
    pub fn hits(&self, line: u64, cols: u16, out: &mut Vec<(u16, u16, bool)>) {
        out.clear();
        let last = cols.saturating_sub(1);
        for m in self
            .matches
            .iter()
            .filter(|m| (m.start.line..=m.end.line).contains(&line))
        {
            let a = if m.start.line == line { m.start.col } else { 0 };
            let b = if m.end.line == line {
                m.end.col.min(last)
            } else {
                last
            };
            out.push((a, b, Some(*m) == self.current));
        }
    }
}

impl Search {
    fn set_text(&mut self, text: String, t: &Terminal) {
        let case = if self.case_sensitive {
            Case::Sensitive
        } else {
            Case::Smart
        };
        (self.query, self.error) = match self.regex {
            _ if text.is_empty() => (None, None),
            true => match Query::regex(&text, case) {
                Ok(q) => (Some(q), None),
                Err(e) => (None, Some(e)),
            },
            false => (Query::new(&text, case), None),
        };
        self.text = text;
        self.current = self
            .query
            .as_ref()
            .and_then(|q| t.search(q, None, Direction::Backward));
        self.recount(t);
    }

    /// Moves to the next match in `direction`, wrapping around at the end of the scrollback.
    fn step(&mut self, direction: Direction, t: &Terminal) {
        let Some(q) = &self.query else { return };
        let from = self.current.map(|m| m.start);
        self.current = t
            .search(q, from, direction)
            .or_else(|| t.search(q, None, direction));
        self.recount(t);
    }

    /// The current match's place counting from the newest, and how many there are: one pass
    /// over everything (a regular expression's matches depend on where the last one ended).
    fn recount(&mut self, t: &Terminal) {
        let (Some(q), Some(current)) = (&self.query, self.current) else {
            self.count = (0, 0);
            return;
        };
        let all = t.search_all(q);
        let newer = all.iter().filter(|m| m.start > current.start).count();
        self.count = (newer + 1, all.len().min(COUNT_CAP));
    }

    /// Finds the matches on screen.
    pub fn find_visible(&mut self, t: &Terminal) {
        self.visible.clear();
        let Some(q) = &self.query else { return };
        let top = t.viewport_line(0);
        let bottom = top + u64::from(t.rows());
        // From the line above, for a match that wraps onto the screen.
        let mut from = top.checked_sub(1).map(|line| Point { line, col: 0 });
        while self.visible.len() < VISIBLE_CAP {
            let found = match from {
                Some(p) => t.search(q, Some(p), Direction::Forward),
                None => t.search(q, None, Direction::Forward),
            };
            let Some(m) = found.filter(|m| m.start.line < bottom) else {
                break;
            };
            if m.end.line >= top {
                self.visible.push(m);
            }
            from = Some(m.start);
        }
    }
}

impl Term {
    /// Opens the find panel with its field focused, or closes it when open.
    pub fn toggle_search(&mut self) {
        let pane = self.pane_mut();
        if pane.search.take().is_none() {
            let mut search = Search::default();
            search.field.focused = true;
            pane.search = Some(search);
        }
        self.refresh(View::Keep, true);
    }

    /// A key for the find panel the field didn't take: Escape closes it, Enter and Up go to the
    /// next older match, Shift+Enter and Down to the next newer one. With the field not focused
    /// (a click went to the terminal), typing focuses it again and goes into it.
    pub fn search_key(&mut self, ev: &KeyEvent, tx: &mut Tx) {
        let m = &ev.mods;
        let plain = !m.ctrl && !m.alt && !m.logo;
        match &ev.key {
            Key::Escape => {
                self.pane_mut().search = None;
                self.refresh(View::Keep, true);
            }
            Key::Enter | Key::Up if !m.shift => self.search_step(Direction::Backward),
            Key::Enter | Key::Down => self.search_step(Direction::Forward),
            Key::Text(t) if plain => self.search_type(t),
            _ => {}
        }
        tx.instant();
    }

    /// Puts typed or pasted text (its first line) into the field at its caret, focusing it.
    pub fn search_type(&mut self, typed: &str) {
        if let Some(search) = self.pane_mut().search.as_mut() {
            search.field.insert(typed.lines().next().unwrap_or(""));
            search.field.focused = true;
        }
        self.sync_search();
    }

    /// Selects all of the field's text (\`select_all\` while the field has the keyboard).
    pub fn search_select_all(&mut self) {
        if let Some(search) = self.pane_mut().search.as_mut() {
            search.field.anchor = 0;
            search.field.focus = search.field.text.len();
        }
    }

    /// The text selected in the field, for \`copy\` while the field has the keyboard.
    pub fn search_selected(&self) -> String {
        let Some(field) = self.pane().search.as_ref().map(|s| &s.field) else {
            return String::new();
        };
        let (a, b) = (field.anchor.min(field.focus), field.anchor.max(field.focus));
        field.text.get(a..b).unwrap_or_default().to_owned()
    }

    /// Searches again when the field's text changed (an edit the field made itself). Returns
    /// whether it did.
    pub fn sync_search(&mut self) -> bool {
        let pane = self.pane_mut();
        let Some(mut search) = pane.search.take() else {
            return false;
        };
        let changed = search.field.text != search.text;
        if changed {
            let text = search.field.text.clone();
            pane.backend.with_terminal(|t| search.set_text(text, t));
        }
        pane.search = Some(search);
        if changed {
            self.show_current();
        }
        changed
    }

    /// Turns regular expressions on or off and searches again.
    pub fn toggle_search_regex(&mut self) {
        let pane = self.pane_mut();
        let Some(mut search) = pane.search.take() else {
            return;
        };
        search.regex = !search.regex;
        let text = search.text.clone();
        pane.backend.with_terminal(|t| search.set_text(text, t));
        pane.search = Some(search);
        self.show_current();
    }

    /// Turns case sensitivity on or off and searches again.
    pub fn toggle_search_case(&mut self) {
        let pane = self.pane_mut();
        let Some(mut search) = pane.search.take() else {
            return;
        };
        search.case_sensitive = !search.case_sensitive;
        let text = search.text.clone();
        pane.backend.with_terminal(|t| search.set_text(text, t));
        pane.search = Some(search);
        self.show_current();
    }

    pub fn search_step(&mut self, direction: Direction) {
        let pane = self.pane_mut();
        let Some(mut search) = pane.search.take() else {
            return;
        };
        pane.backend.with_terminal(|t| search.step(direction, t));
        pane.search = Some(search);
        self.show_current();
    }

    /// Scrolls the current match to the middle of the screen when it is off screen or under
    /// the bar (the top two rows), and redraws the highlights.
    fn show_current(&mut self) {
        let line = self
            .pane()
            .search
            .as_ref()
            .and_then(|s| s.current)
            .map(|m| m.start.line);
        let view = line
            .and_then(|line| {
                self.pane_mut().backend.with_terminal(|t| {
                    let hidden = t.line_viewport_row(line).is_none_or(|row| row < 2);
                    hidden.then(|| View::Line(line.saturating_sub(u64::from(t.rows() / 2))))
                })
            })
            .flatten();
        self.refresh(view.unwrap_or(View::Keep), true);
    }
}
