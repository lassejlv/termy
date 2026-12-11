//! The grid Rune draws, built from the terminal: one `GridRow` per viewport row. Only damaged
//! rows are read again, and a row whose content matches one already built (same line one row
//! up after output scrolled, the same history line after the view scrolled) reuses it, so Rune
//! keeps its shaped text and drawn instances.

mod bidi;
mod row;

use std::rc::Rc;

use rune::GridRow;
use termy_engine::{Hyperlink, LineSize, Point, Rgb, Selection, Terminal};

use crate::caret::{Caret, caret, input_cell};
use crate::colors;
use crate::focus::Fade;
use crate::metrics::Metrics;
use crate::search::Found;
use row::{Builder, fingerprint, mix};

/// What a sync draws with besides the terminal.
pub struct Look<'a> {
    pub metrics: &'a Metrics,
    pub selection: Option<&'a Selection>,
    pub selection_bg: Rgb,
    /// The selected text's colour when the palette sets one (OSC 19), else its own.
    pub selection_fg: Option<Rgb>,
    /// The link under the pointer: its cells are underlined.
    pub hover: Option<&'a Hyperlink>,
    /// The detected link under the pointer (`[links]`), first and last cell: underlined.
    pub link: Option<(Point, Point)>,
    /// Blinking text (SGR 5 and 6) is in its hidden phase.
    pub blink_off: bool,
    /// Search matches to highlight.
    pub search: Option<Found<'a>>,
    /// The alpha of cells' own backgrounds: `[window] opacity` under `opacity_cells`, else 1.
    pub cell_alpha: f32,
    /// How the pane steps back while another pane has the keyboard (`pane_focus_effect`).
    pub fade: Option<Fade>,
}

impl Look<'_> {
    /// The columns of `line` the detected link covers, first and last.
    fn link_columns(&self, line: u64, cols: u16) -> Option<(u16, u16)> {
        let (a, b) = self.link?;
        (a.line..=b.line).contains(&line).then(|| {
            let first = if line == a.line { a.col } else { 0 };
            let last = if line == b.line { b.col } else { cols - 1 };
            (first, last)
        })
    }
}

#[derive(Default)]
pub struct Synced {
    /// Anything the view draws changed.
    pub changed: bool,
    /// A selected line's content changed, so the selection no longer holds what was selected.
    pub selection_hit: bool,
    /// Rows built (shaped) fresh rather than reused.
    pub built: usize,
}

#[derive(Clone)]
struct Row {
    /// Hash of what the row shows apart from the selection.
    content: u64,
    /// `content` with the selected columns.
    key: u64,
    /// The row shows blinking text.
    blinks: bool,
    /// Double-width or double-height rows draw scaled, over the grid.
    size: LineSize,
    grid: Rc<GridRow>,
}

/// A double-width or double-height row (DECDWL, DECDHL): its cells drawn twice as wide (and
/// for DECDHL twice as tall, the top or bottom half) over a blank row of the grid.
pub struct Double {
    pub row: u16,
    pub size: LineSize,
    pub grid: Rc<GridRow>,
}

#[derive(Default)]
pub struct Screen {
    rows: Vec<Row>,
    /// The rows of the previous sync, kept to reuse by content.
    prev: Vec<Row>,
    /// Rows that recently left the screen, newest first, at most a screenful: a screen shown
    /// again (leaving a full-screen program, paging back) reuses them instead of shaping.
    recent: Vec<Row>,
    grid: Vec<Rc<GridRow>>,
    doubles: Vec<Double>,
    reading: bool,
    /// What the grid shows in place of a double row.
    blank: Option<Rc<GridRow>>,
    cols: u16,
    /// Absolute line of viewport row 0 at the last sync.
    top: u64,
    /// The selection the rows were built with.
    selection: Option<Selection>,
    /// The fade the rows were built with.
    fade: Option<Fade>,
    pub window_bg: Rgb,
    pub reverse: bool,
    pub caret: Option<Caret>,
    /// The cell an input method composes at: the cursor's, drawn or not.
    pub input: (u16, u16),
    builder: Builder,
    /// Rune's font epoch the rows were measured and built in.
    font_epoch: u64,
    /// Scratch: the search matches on the row being synced.
    hits: Vec<(u16, u16, bool)>,
}

impl Screen {
    pub fn set_reading(&mut self, active: bool) {
        if active != self.reading {
            self.reading = active;
            if !self.doubles.is_empty() {
                self.grid.clear();
            }
        }
    }

    pub fn reading_caret(&self, c: &Caret) -> (u16, u16) {
        if !self.reading || !c.double {
            return (c.col, c.row);
        }
        let repeated = self.blank.as_ref().is_some_and(|blank| {
            self.grid
                .get(usize::from(c.row))
                .is_some_and(|row| Rc::ptr_eq(blank, row))
        });
        (
            c.col.saturating_mul(2),
            c.row.saturating_sub(u16::from(repeated)),
        )
    }

    /// The rows to hand to `rune::grid`.
    pub fn rows(&self) -> &[Rc<GridRow>] {
        &self.grid
    }

    /// Double-width and double-height rows on screen.
    pub fn doubles(&self) -> &[Double] {
        &self.doubles
    }

    /// Whether a row on screen shows blinking text.
    pub fn blinking_text(&self) -> bool {
        self.rows.iter().any(|r| r.blinks)
    }

    /// Brings the rows up to date with `t`: damaged rows (all of them with `full`) are read
    /// again and rebuilt unless their content matches a row already built. Leaves the damage for
    /// the caller to clear.
    pub fn sync(&mut self, t: &mut Terminal, look: &Look<'_>, full: bool) -> Synced {
        let (cols, rows) = (t.cols(), t.rows());
        let pal = t.palette();
        let reverse = t.reverse_video();
        let window_bg = colors::window_bg(pal, reverse);
        // Fonts registered since (the window's, after a scene built its rows) change what
        // draws a glyph and how big: measure again and build every row again.
        let epoch = rune::text::font_epoch();
        let fonts_changed = epoch != self.font_epoch;
        if fonts_changed {
            self.font_epoch = epoch;
            self.builder.forget_measures();
            self.recent.clear();
        }
        let all = fonts_changed
            || full
            || t.damage().is_all()
            || cols != self.cols
            || usize::from(rows) != self.rows.len()
            || window_bg != self.window_bg
            || reverse != self.reverse
            || look.selection.copied() != self.selection
            || look.fade != self.fade;
        let top = t.viewport_line(0);
        std::mem::swap(&mut self.rows, &mut self.prev);
        self.rows.clear();
        if fonts_changed {
            self.prev.clear();
        }
        let mut out = Synced::default();
        let mut guess = 0isize;
        for y in 0..rows {
            let yi = usize::from(y);
            if !all && !t.damage().is_dirty(y) {
                self.rows.push(self.prev[yi].clone());
                continue;
            }
            let line = top + u64::from(y);
            let selected = look
                .selection
                .and_then(|s| s.columns(line, cols))
                .or_else(|| {
                    let ((x0, y0), (x1, y1)) = t.mouse_highlight_range()?;
                    let row = usize::from(y).checked_sub(t.display_offset())?;
                    let row = u16::try_from(row).ok()?;
                    (y0..=y1).contains(&row).then_some((
                        if row == y0 { x0 } else { 0 },
                        if row == y1 { x1 + 1 } else { cols },
                    ))
                });
            let (content, effects, blinks) = fingerprint(t, y, look);
            // A reordered row's look also depends on the rest of its paragraph.
            let rendering = match self.builder.visual.read(t, y) {
                Some(order) => mix(effects, order),
                None => effects,
            };
            let mut key = mix(
                mix(content, rendering),
                selected.map_or(u64::MAX, |(a, b)| u64::from(a) << 16 | u64::from(b)),
            );
            self.hits.clear();
            if let Some(found) = &look.search {
                found.hits(t.viewport_line(y), cols, &mut self.hits);
            }
            if let Some((a, b)) = look.link_columns(line, cols) {
                key = mix(key, u64::from(a) << 16 | u64::from(b) | 1 << 48);
            }
            if let Some(f) = &look.fade {
                key = mix(key, f.key());
            }
            for &(a, b, current) in &self.hits {
                key = mix(
                    key,
                    u64::from(a) << 32 | u64::from(b) << 1 | u64::from(current),
                );
            }
            let before = line
                .checked_sub(self.top)
                .and_then(|i| self.prev.get(usize::try_from(i).ok()?));
            if before.is_some_and(|b| b.content != content)
                && look
                    .selection
                    .and_then(Selection::range)
                    .is_some_and(|(a, b)| (a.line..=b.line).contains(&line))
            {
                out.selection_hit = true;
            }
            let reused = find(&self.prev, key, yi, &mut guess).or_else(|| {
                let i = self.recent.iter().position(|r| r.key == key)?;
                Some(self.recent.remove(i))
            });
            let row = match reused {
                Some(row) => row,
                None => {
                    out.built += 1;
                    self.builder
                        .scan(t, y, look, window_bg, selected, &self.hits);
                    let view = t.viewport_row(y);
                    let grid = Rc::new(self.builder.grid_row(
                        look.metrics,
                        view.wrapped(),
                        look.cell_alpha,
                    ));
                    Row {
                        content,
                        key,
                        blinks,
                        size: view.line_size(),
                        grid,
                    }
                }
            };
            if self
                .prev
                .get(yi)
                .is_none_or(|p| !Rc::ptr_eq(&p.grid, &row.grid))
            {
                out.changed = true;
            }
            self.rows.push(row);
        }
        out.changed |= self.rows.len() != self.grid.len() || window_bg != self.window_bg;
        if out.changed {
            self.grid.clear();
            self.doubles.clear();
            let style = look.metrics.style;
            for (y, r) in self.rows.iter().enumerate() {
                if r.size == LineSize::Single {
                    self.grid.push(r.grid.clone());
                    continue;
                }
                let reading = self
                    .reading
                    .then(|| crate::a11y::double_row(t, y as u16, style))
                    .flatten();
                self.grid.push(reading.unwrap_or_else(|| {
                    self.blank
                        .get_or_insert_with(|| Rc::new(GridRow::new("", Vec::new(), style)))
                        .clone()
                }));
                self.doubles.push(Double {
                    row: y as u16,
                    size: r.size,
                    grid: r.grid.clone(),
                });
            }
            self.keep_recent(cols != self.cols);
        }
        self.cols = cols;
        self.top = top;
        self.selection = look.selection.copied();
        self.fade = look.fade;
        self.window_bg = window_bg;
        self.reverse = reverse;
        let caret = caret(t).map(|c| bidi::place(t, c));
        if caret != self.caret {
            self.caret = caret;
            out.changed = true;
        }
        let input = input_cell(t);
        if input != self.input {
            self.input = input;
            out.changed = true;
        }
        out
    }
}

impl Screen {
    /// Moves the previous rows that left the screen into `recent`, newest first, keeping at
    /// most a screenful; all of them go when the width changed (no row of the old width fits).
    fn keep_recent(&mut self, resized: bool) {
        if resized {
            self.recent.clear();
        }
        let cap = self.rows.len();
        for row in self.prev.drain(..).rev() {
            let shown = self.rows.iter().any(|r| r.key == row.key);
            if !resized && !shown && !self.recent.iter().any(|r| r.key == row.key) {
                self.recent.insert(0, row);
            }
        }
        self.recent.truncate(cap);
    }
}

/// The previous row with `key`, trying the displacement the last match had first.
fn find(prev: &[Row], key: u64, y: usize, guess: &mut isize) -> Option<Row> {
    if let Some(row) = y
        .checked_add_signed(*guess)
        .and_then(|i| prev.get(i))
        .filter(|r| r.key == key)
    {
        return Some(row.clone());
    }
    let i = prev.iter().position(|r| r.key == key)?;
    *guess = i as isize - y as isize;
    Some(prev[i].clone())
}
