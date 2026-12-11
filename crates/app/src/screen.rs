//! The grid Rune draws, built from the terminal: one `GridRow` per viewport row. Only damaged
//! rows are read again, and a row whose content matches one already built (same line one row
//! up after output scrolled, the same history line after the view scrolled) reuses it, so Rune
//! keeps its shaped text and drawn instances.

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use rune::shape::Shape;
use rune::{Color, GridRow, Span, TextStyle};
use termy_engine::{
    Attrs, Cell, CellFlags, Color as Ink, Hyperlink, LineSize, Rgb, Selection, Terminal, Underline,
};

use crate::caret::{Caret, caret, input_cell};
use crate::metrics::Metrics;
use crate::search::Found;
use crate::{boxdraw, colors};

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

/// A cell's look, resolved once per style change along a row.
#[derive(Clone, Copy)]
struct Pen {
    fg: Rgb,
    bg: Rgb,
    underline: Rgb,
    attrs: Attrs,
}

impl Pen {
    /// The look of cells with style `id`.
    fn of(t: &Terminal, id: termy_engine::StyleId) -> Pen {
        let pal = t.palette();
        let s = t.style(id);
        let (fg, bg) = colors::resolve(s, pal, t.reverse_video());
        let underline = match s.underline_color {
            Ink::Default => fg,
            c => colors::ink(pal, c, fg),
        };
        Pen {
            fg,
            bg,
            underline,
            attrs: s.attrs,
        }
    }

    fn ink(&self) -> Color {
        let c = colors::color(self.fg);
        if self.attrs.contains(Attrs::FAINT) {
            c.alpha(0.5)
        } else {
            c
        }
    }

    fn words(&self) -> [u64; 2] {
        let rgb = |c: Rgb| u64::from(c.r) << 16 | u64::from(c.g) << 8 | u64::from(c.b);
        [
            rgb(self.fg) << 24 | rgb(self.bg),
            rgb(self.underline) << 16 | u64::from(self.attrs.bits()),
        ]
    }
}

/// Identity of a span: glyphs that share it draw in one run.
#[derive(Clone, Copy, PartialEq)]
struct SpanKey {
    fg: Rgb,
    faint: bool,
    bold: bool,
    italic: bool,
}

struct Run {
    start: usize,
    end: usize,
    key: SpanKey,
    color: Color,
}

#[derive(Clone, Copy, PartialEq)]
enum Line {
    Under(Underline),
    Strike,
    Over,
}

#[derive(Clone, Copy)]
struct Deco {
    kind: Line,
    start: u16,
    end: u16,
    color: Color,
}

struct Pin {
    col: u16,
    width: u16,
    text: Range<usize>,
    bold: bool,
    italic: bool,
    color: Color,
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

/// Reusable buffers for one row, and what the font can draw in the shared line.
#[derive(Default)]
struct Builder {
    text: String,
    spans: Vec<Span>,
    run: Option<Run>,
    fills: Vec<(u16, u16, Rgb)>,
    pins: Vec<Pin>,
    pin_text: String,
    decos: Vec<Deco>,
    open: [Option<Deco>; 3],
    boxes: Vec<(u16, char, Color)>,
    /// Non-ASCII characters by whether the font draws them one cell wide.
    fits: HashMap<char, bool>,
}

impl Builder {
    /// Reads viewport row `y` into the buffers.
    fn scan(
        &mut self,
        t: &Terminal,
        y: u16,
        look: &Look<'_>,
        window_bg: Rgb,
        selected: Option<(u16, u16)>,
        hits: &[(u16, u16, bool)],
    ) {
        self.text.clear();
        self.spans.clear();
        self.run = None;
        self.fills.clear();
        self.pins.clear();
        self.pin_text.clear();
        self.decos.clear();
        self.open = [None; 3];
        self.boxes.clear();
        let row = t.viewport_row(y);
        let cells = row.cells();
        let cols = t.cols();
        let mut style = None;
        let mut pen = Pen::of(t, termy_engine::StyleId::DEFAULT);
        let mut x = 0;
        while x < cols {
            let cell = cells.get(usize::from(x)).copied().unwrap_or(Cell::BLANK);
            let flags = cell.flags();
            if style != Some(cell.style()) {
                style = Some(cell.style());
                pen = Pen::of(t, cell.style());
            }
            if flags.contains(CellFlags::WIDE_SPACER) {
                x += 1;
                continue;
            }
            let width = if flags.contains(CellFlags::WIDE) {
                2
            } else {
                1
            }
            .min(cols - x);
            let sel = selected.is_some_and(|(a, b)| x < b && x + width > a);
            let hit = hits.iter().find(|&&(a, b, _)| x <= b && x + width > a);
            let pen = match (hit, &look.search) {
                (Some(&(_, _, current)), Some(f)) => Pen {
                    fg: f.fg,
                    bg: if current { f.current_bg } else { f.bg },
                    ..pen
                },
                _ => pen,
            };
            let bg = if sel && hit.is_none() {
                look.selection_bg
            } else {
                pen.bg
            };
            if bg != window_bg {
                match self.fills.last_mut() {
                    Some(last) if last.1 == x && last.2 == bg => last.1 = x + width,
                    _ => self.fills.push((x, x + width, bg)),
                }
            }
            let hovered = flags.contains(CellFlags::HYPERLINK)
                && look
                    .hover
                    .is_some_and(|link| t.hyperlink(&cell) == Some(link));
            self.decorate(x, width, &pen, hovered);
            let visible = !cell.is_empty()
                && !pen.attrs.contains(Attrs::INVISIBLE)
                && !(look.blink_off && pen.attrs.contains(Attrs::BLINK));
            match t.grapheme(&cell) {
                Some(cluster) => {
                    if visible {
                        self.pin(x, width, cluster, &pen);
                    }
                    self.spaces(width);
                }
                None => match cell.char().filter(|c| visible && *c != ' ') {
                    Some(c)
                        if width == 1
                            && (c.is_ascii()
                                || (!boxdraw::covers(c) && self.fits(c, look.metrics))) =>
                    {
                        let start = self.text.len();
                        self.text.push(c);
                        self.extend_run(start, &pen);
                    }
                    Some(c) if width == 1 && boxdraw::covers(c) => {
                        self.boxes.push((x, c, pen.ink()));
                        self.spaces(1);
                    }
                    Some(c) => {
                        let mut buf = [0; 4];
                        self.pin(x, width, c.encode_utf8(&mut buf), &pen);
                        self.spaces(width);
                    }
                    None => self.spaces(width),
                },
            }
            x += width;
        }
        self.close_run();
        for slot in 0..3 {
            if let Some(d) = self.open[slot].take() {
                self.decos.push(d);
            }
        }
    }

    fn spaces(&mut self, n: u16) {
        for _ in 0..n {
            self.text.push(' ');
        }
    }

    fn pin(&mut self, col: u16, width: u16, text: &str, pen: &Pen) {
        let start = self.pin_text.len();
        self.pin_text.push_str(text);
        self.pins.push(Pin {
            col,
            width,
            text: start..self.pin_text.len(),
            bold: pen.attrs.contains(Attrs::BOLD),
            italic: pen.attrs.contains(Attrs::ITALIC),
            color: pen.ink(),
        });
    }

    /// Extends the open span over the glyph just pushed at `start`, or opens a new one.
    fn extend_run(&mut self, start: usize, pen: &Pen) {
        let key = SpanKey {
            fg: pen.fg,
            faint: pen.attrs.contains(Attrs::FAINT),
            bold: pen.attrs.contains(Attrs::BOLD),
            italic: pen.attrs.contains(Attrs::ITALIC),
        };
        let end = self.text.len();
        if let Some(run) = &mut self.run
            && run.key == key
        {
            run.end = end;
            return;
        }
        self.close_run();
        self.run = Some(Run {
            start,
            end,
            key,
            color: pen.ink(),
        });
    }

    fn close_run(&mut self) {
        let Some(run) = self.run.take() else { return };
        let mut span = Span::new(run.start, run.end).color(run.color);
        if run.key.bold {
            span = span.weight(700.0);
        }
        if run.key.italic {
            span = span.italic();
        }
        self.spans.push(span);
    }

    /// Underline (also under a hovered link), strikethrough and overline runs over columns
    /// `x..x + width`.
    fn decorate(&mut self, x: u16, width: u16, pen: &Pen, hovered_link: bool) {
        let under = match pen.attrs.underline() {
            Underline::None if hovered_link => Underline::Single,
            under => under,
        };
        let faint = pen.attrs.contains(Attrs::FAINT);
        let paint = |c: Rgb| {
            if faint {
                colors::color(c).alpha(0.5)
            } else {
                colors::color(c)
            }
        };
        let wanted = [
            (under != Underline::None).then(|| (Line::Under(under), paint(pen.underline))),
            pen.attrs
                .contains(Attrs::STRIKE)
                .then(|| (Line::Strike, paint(pen.fg))),
            pen.attrs
                .contains(Attrs::OVERLINE)
                .then(|| (Line::Over, paint(pen.fg))),
        ];
        for (slot, want) in wanted.into_iter().enumerate() {
            match (self.open[slot].as_mut(), want) {
                (Some(d), Some((kind, color)))
                    if d.kind == kind && d.color == color && d.end == x =>
                {
                    d.end = x + width
                }
                (open, want) => {
                    if let Some(d) = open.copied() {
                        self.decos.push(d);
                    }
                    self.open[slot] = want.map(|(kind, color)| Deco {
                        kind,
                        start: x,
                        end: x + width,
                        color,
                    });
                }
            }
        }
    }

    /// Whether the font draws `c` exactly one cell wide, so it can sit in the shared line.
    fn fits(&mut self, c: char, m: &Metrics) -> bool {
        if self.fits.len() > 4096 {
            self.fits.clear();
        }
        *self.fits.entry(c).or_insert_with(|| {
            let mut buf = [0; 4];
            (rune::text::advance(c.encode_utf8(&mut buf), m.style) - m.cell_w).abs() < 0.01
        })
    }

    /// The row the buffers hold, as Rune draws it.
    fn grid_row(&self, m: &Metrics, wrapped: bool) -> GridRow {
        let mut row = GridRow::new(self.text.as_str(), self.spans.clone(), m.style)
            .byte_order(true)
            .wraps(wrapped);
        for &(start, end, bg) in &self.fills {
            row = row.fill(start, end, colors::color(bg));
        }
        for p in &self.pins {
            let style = TextStyle {
                weight: if p.bold { 700.0 } else { m.style.weight },
                italic: p.italic,
                ..m.style
            };
            row = row.cell(
                p.col,
                p.width,
                &self.pin_text[p.text.clone()],
                style,
                p.color,
            );
        }
        let mut shape = Shape::new();
        for &(col, c, color) in &self.boxes {
            shape = boxdraw::draw(
                shape,
                c,
                f32::from(col) * m.cell_w,
                m.cell_w,
                m.cell_h,
                m.stroke,
                color,
            );
        }
        for d in &self.decos {
            shape = decoration(shape, d, m);
        }
        if !shape.is_empty() {
            row = row.shape(shape);
        }
        row
    }
}

/// Draws one decoration run in row points.
fn decoration(shape: Shape, d: &Deco, m: &Metrics) -> Shape {
    let (x0, x1) = (f32::from(d.start) * m.cell_w, f32::from(d.end) * m.cell_w);
    let t = m.stroke;
    let line = |s: Shape, y: f32| s.rect([x0, y, x1 - x0, t], d.color);
    match d.kind {
        Line::Strike => line(shape, m.strike),
        Line::Over => line(shape, m.overline),
        Line::Under(Underline::Double) => {
            let y = m.underline.min(m.cell_h - 3.0 * t);
            line(line(shape, y), y + 2.0 * t)
        }
        Line::Under(Underline::Curly) => {
            let amp = t * 1.5;
            let y = m.underline.min(m.cell_h - amp - t);
            let step = (m.cell_w / 2.0).max(1.0);
            let n = ((x1 - x0) / step).ceil() as usize;
            let points: Vec<[f32; 2]> = (0..=n)
                .map(|i| {
                    [
                        (x0 + i as f32 * step).min(x1),
                        if i % 2 == 0 { y } else { y + amp },
                    ]
                })
                .collect();
            shape.stroke(points, t, d.color)
        }
        Line::Under(style @ (Underline::Dotted | Underline::Dashed)) => {
            let (on, gap) = if style == Underline::Dotted {
                (t, t)
            } else {
                (m.cell_w * 0.5, m.cell_w * 0.25)
            };
            let mut s = shape;
            let mut x = x0;
            while x < x1 {
                s = s.rect([x, m.underline, on.min(x1 - x), t], d.color);
                x += on + gap;
            }
            s
        }
        Line::Under(_) => line(shape, m.underline),
    }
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
