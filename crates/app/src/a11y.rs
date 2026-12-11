//! Screen readers (VoiceOver, Orca, Narrator through Rune's AccessKit adapters).
//!
//! Rune builds the accessibility tree only while a client reads it, and its `grid` already
//! reads each row as a line of text with the cursor as the caret. This module adds what a
//! terminal needs on top, all of it skipped while no client is connected:
//!
//! - New output is announced politely. Complete lines, the ones above the cursor that are new
//!   or changed (output, or a clear or redraw rewriting them), are collected; the line the user
//!   typed on and shell prompts (OSC 133 marks) are left out, since the reader echoed them. They
//!   are said once output pauses, at a new prompt, or every few seconds while it trickles. A
//!   burst says how many lines came and reads the last few; while output outruns speech nothing
//!   is said until it stops. A full-screen program (the alternate screen) is never read out.
//! - The lines above the screen, a bounded window of the scrollback, are a text node before
//!   the terminal, refreshed at most once a second.
//! - Panes, tabs and the find panel's controls get names, roles and states.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

use rune::{Color, El, GridRow, LiveRegion, TextEdit, TextStyle, Tx};
use termy_engine::{Attrs, CellFlags, LineSize, RowView, Selection, ShellMarks, Terminal};

use crate::app::Term;
use crate::layout::PaneId;
use crate::pane::Pane;

/// Lines of scrollback above the screen a reader can read.
const HISTORY: u64 = 200;
/// How often the scrollback text follows the output.
const HISTORY_EVERY: f64 = 1.0;
/// Output is read once it has paused this long...
const QUIET: f64 = 0.35;
/// ...or this long after its first unread line, while it trickles in.
const MAX_WAIT: f64 = 2.0;
/// Faster than this (lines a second) output outruns speech: it is read when it stops.
const FLOOD_RATE: f64 = 20.0;
/// Most lines one announcement reads; a longer burst is counted and its last lines read.
const MAX_LINES: usize = 6;
/// Lines kept from a longer burst.
const TAIL: usize = 2;

/// What a screen reader is told about the pane with the keyboard.
#[derive(Default)]
pub struct Speech {
    /// A client reads the accessibility tree.
    pub active: bool,
    #[cfg(test)]
    pub reader: bool,
    selection: Option<(Selection, std::ops::Range<u64>, Box<TextEdit>)>,
    /// The pane being followed.
    pane: Option<PaneId>,
    /// The first absolute line not looked at yet.
    next: Option<u64>,
    /// A hash of the text last seen on each line of the screen, by line: a line is read again
    /// only if it changed.
    seen: Vec<(u64, u64)>,
    /// A line's text, kept for its buffer.
    text: String,
    /// The terminal's size when it was looked at: a resize reflows the lines.
    size: (u16, u16),
    /// The line the user last typed on (its first row): its echo isn't read back.
    typed: Option<u64>,
    /// Lines waiting to be read, the last `MAX_LINES` of them.
    pending: Vec<String>,
    /// Lines counted but not kept.
    dropped: usize,
    /// When the first pending line arrived, and the last.
    first_at: f64,
    last_at: f64,
    /// The scrollback a reader can read, the line above the screen it was taken at, and when.
    pub history: Rc<str>,
    history_top: Option<u64>,
    history_at: f64,
}

impl Speech {
    fn reset(&mut self) {
        *self = Speech {
            active: self.active,
            #[cfg(test)]
            reader: self.reader,
            ..Speech::default()
        };
    }

    fn sync_selection(&mut self, t: &Terminal) -> bool {
        let Some(sel) = t.selection().filter(|s| s.range().is_some()) else {
            return self.selection.take().is_some();
        };
        let top = t.viewport_line(0);
        let rows = top.saturating_sub(HISTORY)..top + u64::from(t.rows());
        if matches!(&self.selection, Some((old, at, _)) if old == sel && *at == rows) {
            return false;
        }
        let mut edit = TextEdit::new(t.selection_text_in(rows.clone()));
        edit.set_selection(0, edit.text.len());
        self.selection = Some((*sel, rows, Box::new(edit)));
        true
    }

    pub fn selection(&self, style: rune::TextStyle) -> Option<El> {
        let (_, _, edit) = self.selection.as_ref()?;
        (!edit.text.is_empty()).then(|| {
            rune::text_input(edit, style)
                .key("selected-text")
                .label_static("Selected text")
                .read_only(true)
                .focusable(false)
                .absolute(0.0, 0.0)
                .size(0.0, 0.0)
                .clip_rounded(0.0)
        })
    }

    /// Looks at `t` (the followed pane's terminal) at clock time `now`: queues the lines
    /// output completed and refreshes the scrollback text when it is due. Returns what to say
    /// now, whether the scrollback text changed, and when to look again.
    pub fn look(&mut self, t: &Terminal, now: f64) -> Look {
        let mut look = Look {
            selection: self.sync_selection(t),
            ..Look::default()
        };
        if t.is_alt_screen() {
            self.next = None;
            self.typed = None;
            self.pending.clear();
            self.dropped = 0;
            if self.history_top.take().is_some() && !self.history.is_empty() {
                self.history = Rc::default();
                look.history = true;
            }
            return look;
        }
        let lines = t.lines();
        let top = lines.end - u64::from(t.rows());
        let floor = top.saturating_sub(HISTORY).max(lines.start);
        let first = line_start(t, top, floor);
        let current = line_start(t, top + u64::from(t.cursor().y), floor);
        let size = (t.cols(), t.rows());
        if self.size != size {
            self.size = size;
            self.next = None;
            self.typed = None;
            if !self.history.is_empty() {
                self.history_top = None;
            }
        }
        // What is on the screen when reading starts (or the lines reflow) isn't news.
        let news = self.next.is_some();
        if news {
            self.seen.retain(|&(line, _)| line >= first);
        } else {
            self.seen.clear();
        }
        // Lines that scrolled off since the last look, then every line on the screen above the
        // cursor that changed: new output, or a clear or redraw rewriting lines.
        let mut line = self.next.unwrap_or(first).min(first);
        if line < floor {
            let echo = self
                .typed
                .is_some_and(|typed| (line..floor).contains(&typed));
            let skipped = floor - line - u64::from(echo);
            if skipped > 0 {
                self.lost(skipped, now);
            }
            line = floor;
        }
        let mut text = std::mem::take(&mut self.text);
        while line < current {
            let (marks, after) = logical_line(t, line, current, &mut text);
            let changed = line < first || self.changed(line, &text);
            let prompt = marks.contains(ShellMarks::PROMPT)
                || marks.contains(ShellMarks::INPUT)
                || marks.contains(ShellMarks::CONTINUATION);
            if news
                && changed
                && Some(line) != self.typed
                && !prompt
                && !text.is_empty()
                && !repeated_bottom(t, line, lines.start)
            {
                self.queue(&text, now);
            }
            line = after;
        }
        self.text = text;
        self.next = Some(current);
        if self.typed.is_some_and(|typed| typed < current) {
            self.typed = None;
        }
        let at_prompt = t
            .line_row(current)
            .is_some_and(|row| row.marks().contains(ShellMarks::PROMPT));
        look.say = self.due(now, at_prompt, &mut look.wake);
        let top = t.viewport_line(0);
        if self.history_top != Some(top) {
            let wait = self.history_at + HISTORY_EVERY - now;
            if self.history_top.is_none() || wait <= 0.0 {
                self.history = history(t, top).into();
                self.history_top = Some(top);
                self.history_at = now;
                look.history = true;
            } else {
                look.wake = Some(look.wake.map_or(wait, |w: f64| w.min(wait)));
            }
        }
        look
    }

    /// Records the text on `line`; returns whether it differs from what was there.
    fn changed(&mut self, line: u64, text: &str) -> bool {
        let mut hasher = DefaultHasher::new();
        text.hash(&mut hasher);
        let hash = hasher.finish();
        match self.seen.binary_search_by_key(&line, |&(l, _)| l) {
            Ok(i) => std::mem::replace(&mut self.seen[i].1, hash) != hash,
            Err(i) => {
                self.seen.insert(i, (line, hash));
                true
            }
        }
    }

    /// `count` lines left the scrollback before they were looked at: counted, and what was
    /// pending isn't the last of the output any more.
    fn lost(&mut self, count: u64, now: f64) {
        if self.pending.is_empty() && self.dropped == 0 {
            self.first_at = now;
        }
        self.last_at = now;
        let count = usize::try_from(count).unwrap_or(usize::MAX);
        self.dropped = self
            .dropped
            .saturating_add(self.pending.len())
            .saturating_add(count);
        self.pending.clear();
    }

    fn queue(&mut self, text: &str, now: f64) {
        if self.pending.is_empty() && self.dropped == 0 {
            self.first_at = now;
        }
        self.last_at = now;
        if self.pending.len() == MAX_LINES {
            self.pending.remove(0);
            self.dropped = self.dropped.saturating_add(1);
        }
        self.pending.push(text.to_owned());
    }

    /// The announcement that is due, or when one will be.
    fn due(&mut self, now: f64, at_prompt: bool, wake: &mut Option<f64>) -> Option<String> {
        let count = self.pending.len().saturating_add(self.dropped);
        if count == 0 {
            return None;
        }
        let quiet = now - self.last_at;
        let span = (self.last_at - self.first_at).max(0.25);
        let trickle = count as f64 / span < FLOOD_RATE;
        let ready = at_prompt || quiet >= QUIET || (trickle && now - self.first_at >= MAX_WAIT);
        if !ready {
            let mut next = QUIET - quiet;
            if trickle {
                next = next.min(self.first_at + MAX_WAIT - now);
            }
            *wake = Some(next.max(0.01));
            return None;
        }
        let say = if count > MAX_LINES {
            let tail = &self.pending[self.pending.len().saturating_sub(TAIL)..];
            format!("{count} lines of output. {}", tail.join("\n"))
                .trim_end()
                .to_owned()
        } else {
            self.pending.join("\n")
        };
        self.pending.clear();
        self.dropped = 0;
        Some(say)
    }

    /// The user typed into `t`: the line under the cursor is theirs, not output.
    pub fn typed(&mut self, t: &Terminal) {
        let lines = t.lines();
        let cursor = lines.end - u64::from(t.rows()) + u64::from(t.cursor().y);
        let floor = (lines.end - u64::from(t.rows())).saturating_sub(HISTORY);
        self.typed = Some(line_start(t, cursor, floor.max(lines.start)));
    }
}

/// What [`Speech::look`] found.
#[derive(Default, Debug, PartialEq)]
pub struct Look {
    pub say: Option<String>,
    pub history: bool,
    pub selection: bool,
    /// Seconds until it should look again.
    pub wake: Option<f64>,
}

/// The first row of the logical line row `line` is on.
fn line_start(t: &Terminal, mut line: u64, first: u64) -> u64 {
    while line > first && t.line_row(line - 1).is_some_and(|row| row.wrapped()) {
        line -= 1;
    }
    line
}

/// The text of the logical line starting at row `line` into `text` (soft-wrapped rows joined,
/// trailing blanks dropped); returns the shell marks on its rows and the row after it.
fn logical_line(t: &Terminal, mut line: u64, end: u64, text: &mut String) -> (ShellMarks, u64) {
    text.clear();
    let mut marks = ShellMarks::NONE;
    while line < end
        && let Some(row) = t.line_row(line)
    {
        marks = marks.union(row.marks());
        for cell in row.cells() {
            if cell
                .flags()
                .intersects(CellFlags::WIDE_SPACER.union(CellFlags::WRAP_SPACER))
            {
                continue;
            }
            match t.grapheme(cell) {
                Some(cluster) => text.push_str(cluster),
                None => text.push(cell.char().unwrap_or(' ')),
            }
        }
        line += 1;
        if !row.wrapped() {
            break;
        }
    }
    text.truncate(text.trim_end().len());
    (marks, line)
}

/// Up to `HISTORY` lines above `top`, one per line.
fn history(t: &Terminal, top: u64) -> String {
    let mut line = top.saturating_sub(HISTORY).max(t.lines().start);
    let first = line;
    let mut out = String::new();
    let mut text = String::new();
    while line < top {
        let (_, after) = logical_line(t, line, top, &mut text);
        if !repeated_bottom(t, line, first) {
            out.push_str(&text);
            out.push('\n');
        }
        line = after;
    }
    out.truncate(out.trim_end_matches('\n').len());
    out
}

fn repeated_bottom(t: &Terminal, line: u64, first: u64) -> bool {
    line > first
        && t.line_row(line).is_some_and(|bottom| {
            bottom.line_size() == LineSize::DoubleHeightBottom
                && t.line_row(line - 1).is_some_and(|top| {
                    top.line_size() == LineSize::DoubleHeightTop && same_text(t, top, bottom)
                })
        })
}

fn same_text(t: &Terminal, a: RowView<'_>, b: RowView<'_>) -> bool {
    let visible = |cell: termy_engine::Cell| {
        if cell.is_empty() || t.style(cell.style()).attrs.contains(Attrs::INVISIBLE) {
            (u32::from(' '), false)
        } else {
            (cell.content(), cell.flags().contains(CellFlags::GRAPHEME))
        }
    };
    let end = a.cells().len().max(b.cells().len()) as u16;
    (0..end).all(|x| visible(a.cell(x)) == visible(b.cell(x)))
}

pub fn double_row(t: &Terminal, y: u16, style: TextStyle) -> Option<Rc<GridRow>> {
    if repeated_bottom(t, t.viewport_line(y), t.viewport_line(0)) {
        return None;
    }
    let row = t.viewport_row(y);
    let mut reading = GridRow::new("", Vec::new(), style).wraps(row.wrapped());
    for (x, cell) in row.cells().iter().enumerate() {
        if cell
            .flags()
            .intersects(CellFlags::WIDE_SPACER.union(CellFlags::WRAP_SPACER))
        {
            continue;
        }
        let mut buf = [0; 4];
        let text = if t.style(cell.style()).attrs.contains(Attrs::INVISIBLE) {
            " "
        } else {
            match t.grapheme(cell) {
                Some(cluster) => cluster,
                None => cell.char().unwrap_or(' ').encode_utf8(&mut buf),
            }
        };
        let width = if cell.flags().contains(CellFlags::WIDE) {
            4
        } else {
            2
        };
        reading = reading.cell(x as u16 * 2, width, text, style, Color::TRANSPARENT);
    }
    Some(Rc::new(reading))
}

/// The keyed element whose mounting tells the app a reader connected or left (the view
/// rebuilds when it does).
pub fn watch(root: El, speech: &Speech, readers: bool) -> El {
    #[cfg(test)]
    let readers = readers || speech.reader;
    if speech.active == readers {
        return root;
    }
    root.child(
        rune::el()
            .key(if readers { "readers-on" } else { "readers-off" })
            .a11y_hidden()
            .on_mount(move |s: &mut Term, tx: &mut Tx| {
                tx.instant();
                s.speech.active = readers;
                s.speech.reset();
                s.refresh_visible(false);
                if readers {
                    poll(s, tx.clock(), tx);
                }
            }),
    )
}

/// Reads output for a connected reader; returns whether the view changed.
pub fn poll(s: &mut Term, now: f64, tx: &mut Tx) -> bool {
    if !s.speech.active {
        return false;
    }
    let id = s.tab().focus;
    if s.speech.pane != Some(id) {
        s.speech.reset();
        s.speech.pane = Some(id);
    }
    let Term {
        tabs,
        active,
        speech,
        ..
    } = s;
    let Some(pane) = tabs[*active].pane_mut(id) else {
        return false;
    };
    let Some(look) = pane.backend.with_terminal(|t| speech.look(t, now)) else {
        return false;
    };
    if s.focused
        && let Some(say) = look.say
    {
        tx.announce(say, LiveRegion::Polite);
    }
    if let Some(wake) = look.wake {
        tx.wake_after(std::time::Duration::from_secs_f64(wake));
    }
    look.history || look.selection
}

/// The user typed into the pane with the keyboard.
pub fn typed(s: &mut Term) {
    if !s.speech.active {
        return;
    }
    let id = s.tab().focus;
    let Term {
        tabs,
        active,
        speech,
        ..
    } = s;
    if let Some(pane) = tabs[*active].pane_mut(id) {
        pane.backend.with_terminal(|t| speech.typed(t));
    }
}

/// A finished mouse selection, read out for a connected reader.
pub fn selected(tx: &mut Tx, text: &str) {
    if !tx.assistive_technology() || text.trim().is_empty() {
        return;
    }
    let mut said: String = text.chars().take(200).collect();
    if said.len() < text.len() {
        said.push('…');
    }
    tx.announce(format!("Selected {said}"), LiveRegion::Polite);
}

/// A pane's name for a reader: its tab's name, or among several panes its own title and where
/// it is.
pub fn pane_name(s: &Term, p: &Pane) -> String {
    let tab = s.tab();
    match tab.panes.iter().position(|q| q.id == p.id) {
        Some(i) if tab.panes.len() > 1 => format!(
            "{}, pane {} of {}",
            crate::title::pane(p, &s.config.tabs),
            i + 1,
            tab.panes.len()
        ),
        _ => crate::title::tab(tab, &s.config.tabs),
    }
}

/// The scrollback above a pane's screen, one text node a line, before the terminal in reading
/// order. It draws nothing (text clipped away is left out of the tree, so it has no size
/// instead), and is built again only when the text changes.
pub fn scrollback(text: &Rc<str>) -> El {
    rune::memo("scrollback", &**text, || {
        rune::col()
            .key("scrollback")
            .role("document")
            .label_static("Scrollback")
            .size(0.0, 0.0)
            .clip_rounded(0.0)
            .children(
                text.lines()
                    .filter(|line| !line.is_empty())
                    .map(|line| rune::text(line.to_owned())),
            )
    })
}

/// An icon-only button's name.
pub fn icon_button(button: El, name: &'static str) -> El {
    button.role("button").label_static(name)
}

pub fn tab_action(s: &mut Term, key: &str, action: rune::accesskit::Action, tx: &mut Tx) -> bool {
    if action != rune::accesskit::Action::Click {
        return false;
    }
    let Some(index) = key
        .strip_prefix("session-")
        .and_then(|n| n.parse::<PaneId>().ok())
        .and_then(|id| s.tabs.iter().position(|tab| tab.id == id))
    else {
        return false;
    };
    tx.instant();
    s.select_tab(index);
    s.update_title(tx);
    true
}
