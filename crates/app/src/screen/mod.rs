//! The grid Rune draws, built from the terminal: one `GridRow` per viewport row. Only damaged
//! rows are read again, and a row whose content matches one already built (same line one row
//! up after output scrolled, the same history line after the view scrolled) reuses it, so Rune
//! keeps its shaped text and drawn instances.

mod row;

use std::rc::Rc;

use rune::GridRow;
use termy_engine::{Attrs, Cell, CellFlags, Hyperlink, LineSize, Rgb, Selection, Terminal};

use crate::caret::{Caret, caret, input_cell};
use crate::colors;
use crate::metrics::Metrics;
use crate::search::Found;
use row::{Builder, Pen};

/// What a sync draws with besides the terminal.
pub struct Look<'a> {
    pub metrics: &'a Metrics,
    pub selection: Option<&'a Selection>,
    pub selection_bg: Rgb,
    /// The link under the pointer: its cells are underlined.
    pub hover: Option<&'a Hyperlink>,
    /// Blinking text (SGR 5 and 6) is in its hidden phase.
    pub blink_off: bool,
    /// Search matches to highlight.
    pub search: Option<Found<'a>>,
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
    /// What the grid shows in place of a double row.
    blank: Option<Rc<GridRow>>,
    cols: u16,
    /// Absolute line of viewport row 0 at the last sync.
    top: u64,
    /// The selection the rows were built with.
    selection: Option<Selection>,
    pub window_bg: Rgb,
    pub reverse: bool,
    pub caret: Option<Caret>,
    /// The cell an input method composes at: the cursor's, drawn or not.
    pub input: (u16, u16),
    builder: Builder,
    /// Scratch: the search matches on the row being synced.
    hits: Vec<(u16, u16, bool)>,
}

impl Screen {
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
    pub fn sync(&mut self, t: &Terminal, look: &Look<'_>, full: bool) -> Synced {
        let (cols, rows) = (t.cols(), t.rows());
        let pal = t.palette();
        let reverse = t.reverse_video();
        let window_bg = colors::window_bg(pal, reverse);
        let all = full
            || t.damage().is_all()
            || cols != self.cols
            || usize::from(rows) != self.rows.len()
            || window_bg != self.window_bg
            || reverse != self.reverse
            || look.selection.copied() != self.selection;
        let top = t.viewport_line(0);
        std::mem::swap(&mut self.rows, &mut self.prev);
        self.rows.clear();
        let mut out = Synced::default();
        let mut guess = 0isize;
        for y in 0..rows {
            let yi = usize::from(y);
            if !all && !t.damage().is_dirty(y) {
                self.rows.push(self.prev[yi].clone());
                continue;
            }
            let line = top + u64::from(y);
            let selected = look.selection.and_then(|s| s.columns(line, cols));
            let (content, blinks) = fingerprint(t, y, look);
            let mut key = mix(
                content,
                selected.map_or(u64::MAX, |(a, b)| u64::from(a) << 16 | u64::from(b)),
            );
            self.hits.clear();
            if let Some(found) = &look.search {
                found.hits(t.viewport_line(y), cols, &mut self.hits);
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
                    let grid = Rc::new(self.builder.grid_row(look.metrics, view.wrapped()));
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
        out.changed |= self.rows.len() != self.prev.len() || window_bg != self.window_bg;
        if out.changed {
            self.grid.clear();
            self.doubles.clear();
            let style = look.metrics.style;
            for (y, r) in self.rows.iter().enumerate() {
                if r.size == LineSize::Single {
                    self.grid.push(r.grid.clone());
                    continue;
                }
                let blank = self
                    .blank
                    .get_or_insert_with(|| Rc::new(GridRow::new("", Vec::new(), style)));
                self.grid.push(blank.clone());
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
        self.window_bg = window_bg;
        self.reverse = reverse;
        let caret = caret(t);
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

/// Hash of what viewport row `y` shows apart from the selection: every cell, the resolved
/// colours and attributes of its style, grapheme clusters, the hovered link's cells, whether
/// the row wraps and, when it has blinking text, the blink's phase. Cheap next to building the
/// row, so moved rows are found without building. Also says whether the row blinks.
fn fingerprint(t: &Terminal, y: u16, look: &Look<'_>) -> (u64, bool) {
    let row = t.viewport_row(y);
    let cells = row.cells();
    let cols = t.cols();
    let mut h = Hasher::new();
    h.add(u64::from(row.wrapped()) << 32 | u64::from(cols) | (row.line_size() as u64) << 40);
    let (mut style, mut blink, mut blinks) = (None, false, false);
    for x in 0..cols {
        let cell = cells.get(usize::from(x)).copied().unwrap_or(Cell::BLANK);
        let flags = cell.flags();
        h.add(
            u64::from(cell.content()) | u64::from(flags.0) << 32 | u64::from(cell.style().0) << 46,
        );
        if style != Some(cell.style()) {
            style = Some(cell.style());
            let pen = Pen::of(t, cell.style());
            blink = pen.attrs.contains(Attrs::BLINK) && !pen.attrs.contains(Attrs::INVISIBLE);
            let [a, b] = pen.words();
            h.add(a);
            h.add(b);
        }
        blinks |= blink && !cell.is_empty();
        if flags.contains(CellFlags::GRAPHEME)
            && let Some(cluster) = t.grapheme(&cell)
        {
            for b in cluster.bytes() {
                h.add(u64::from(b));
            }
        }
        if flags.contains(CellFlags::HYPERLINK)
            && look
                .hover
                .is_some_and(|link| t.hyperlink(&cell) == Some(link))
        {
            h.add(u64::from(x) | 1 << 40);
        }
    }
    if blinks {
        h.add(u64::from(look.blink_off) | 1 << 41);
    }
    (h.finish(), blinks)
}

/// 64-bit hash of a row's words (wyhash's folded multiply).
struct Hasher(u64);

impl Hasher {
    fn new() -> Hasher {
        Hasher(0x243f_6a88_85a3_08d3)
    }

    fn add(&mut self, w: u64) {
        self.0 = mix(self.0, w);
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

fn mix(a: u64, b: u64) -> u64 {
    let m = u128::from(a ^ 0xa076_1d64_78bd_642f) * u128::from(b ^ 0xe703_7ed1_a0b4_28db);
    (m as u64) ^ (m >> 64) as u64
}
