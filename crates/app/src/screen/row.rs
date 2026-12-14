//! One row as Rune draws it, read from the terminal's cells into reused buffers: a line of
//! narrow glyphs with colour, weight and italic spans, background fills, cells pinned to their
//! columns (wide characters, clusters, glyphs whose advance isn't one cell), and decorations and
//! box drawing as vector shapes; and the fingerprint that finds a row already built.

use std::collections::HashMap;
use std::ops::Range;

use rune::shape::Shape;
use rune::{Color, GridRow, Span, TextStyle};
use termy_engine::{Attrs, Cell, CellFlags, Color as Ink, Rgb, Terminal, Underline};

use super::Look;
use super::bidi::{self, Visual};
use crate::metrics::Metrics;
use crate::{boxdraw, colors};

/// Kitty's Unicode placeholder for images (shown by the image layer).
const PLACEHOLDER: char = '\u{10EEEE}';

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
    /// A Nerd Font icon: drawn in `Metrics::icons`.
    icon: bool,
    bold: bool,
    italic: bool,
    color: Color,
    /// The font size that fits its ink in its cells.
    size: f32,
}

/// Reusable buffers for one row, and what the font can draw in the shared line.
#[derive(Default)]
pub(super) struct Builder {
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
    /// Pinned text by its width in cells less one, then by the font size that fits its ink in
    /// those cells (a symbol from a fallback font can be wider than the cells it covers).
    sizes: Vec<HashMap<Box<str>, f32>>,
    size_bytes: usize,
    /// The display order of the row being built.
    pub(super) visual: Visual,
}

impl Builder {
    /// Drops what was measured with the fonts in use until now.
    pub(super) fn forget_measures(&mut self) {
        self.fits.clear();
        self.sizes.clear();
        self.size_bytes = 0;
    }

    /// Reads viewport row `y` into the buffers.
    pub(super) fn scan(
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
        let link = look.link_columns(t.viewport_line(y), cols);
        let mut style = None;
        let mut pen = Pen::of(t, termy_engine::StyleId::DEFAULT);
        // `vx` is the column drawn at, `x` the cell drawn there: the same but in right-to-left
        // rows.
        let mut vx = 0;
        while vx < cols {
            let x = self.visual.logical(vx);
            let cell = cells.get(usize::from(x)).copied().unwrap_or(Cell::BLANK);
            let flags = cell.flags();
            if style != Some(cell.style()) {
                style = Some(cell.style());
                pen = Pen::of(t, cell.style());
            }
            if flags.contains(CellFlags::WIDE_SPACER) {
                vx += 1;
                continue;
            }
            let width = if flags.contains(CellFlags::WIDE) {
                2
            } else {
                1
            }
            .min(cols - vx);
            let sel = selected.is_some_and(|(a, b)| x < b && x + width > a);
            let hit = hits.iter().find(|&&(a, b, _)| x <= b && x + width > a);
            let pen = match (hit, &look.search, look.selection_fg) {
                (Some(&(_, _, current)), Some(f), _) => Pen {
                    fg: if current { f.fg } else { pen.fg },
                    bg: if current { f.current_bg } else { f.bg },
                    ..pen
                },
                (None, _, Some(fg)) if sel => Pen { fg, ..pen },
                _ => pen,
            };
            let bg = if sel && hit.is_none() {
                look.selection_bg
            } else {
                pen.bg
            };
            let (pen, bg) = match &look.fade {
                Some(f) => (
                    Pen {
                        fg: f.text(pen.fg, window_bg),
                        underline: f.text(pen.underline, window_bg),
                        ..pen
                    },
                    f.background(bg, window_bg),
                ),
                None => (pen, bg),
            };
            if bg != window_bg {
                match self.fills.last_mut() {
                    Some(last) if last.1 == vx && last.2 == bg => last.1 = vx + width,
                    _ => self.fills.push((vx, vx + width, bg)),
                }
            }
            let hovered = flags.contains(CellFlags::HYPERLINK)
                && look
                    .hover
                    .is_some_and(|link| t.hyperlink(&cell) == Some(link))
                || link.is_some_and(|(a, b)| a <= x && x <= b);
            self.decorate(vx, width, &pen, hovered);
            // Kitty's Unicode placeholders (U+10EEEE) show their image, never a glyph.
            let placeholder = cell.char() == Some(PLACEHOLDER)
                || t.grapheme(&cell)
                    .is_some_and(|g| g.starts_with(PLACEHOLDER));
            let visible = !cell.is_empty()
                && !placeholder
                && !pen.attrs.contains(Attrs::INVISIBLE)
                && !(look.blink_off && pen.attrs.contains(Attrs::BLINK));
            match t.grapheme(&cell) {
                Some(cluster) => {
                    if visible {
                        self.pin(vx, width, cluster, &pen, false);
                    }
                    self.spaces(width);
                }
                None => match cell.char().filter(|c| visible && *c != ' ') {
                    Some(c)
                        if width == 1
                            && (c.is_ascii()
                                || (!drawn(c, cells, x)
                                    && !shapes_across(c)
                                    && !is_pua(c)
                                    && !(self.visual.is_on() && bidi::is_rtl(c))
                                    && self.fits(c, look.metrics))) =>
                    {
                        let start = self.text.len();
                        self.text.push(self.visual.glyph(c, x));
                        self.extend_run(start, &pen);
                    }
                    Some(c) if width == 1 && drawn(c, cells, x) => {
                        self.boxes.push((vx, self.visual.glyph(c, x), pen.ink()));
                        self.spaces(1);
                    }
                    Some(c) => {
                        // A Nerd Font icon followed by a blank cell draws over both, as in kitty
                        // and Ghostty: one cell fits it at little more than half an em.
                        let next = cells.get(usize::from(x) + 1).copied();
                        let span = if width == 1
                            && is_pua(c)
                            && x + 1 < cols
                            && blank(next.unwrap_or(Cell::BLANK))
                        {
                            2
                        } else {
                            width
                        };
                        let mut buf = [0; 4];
                        let c = self.visual.glyph(c, x);
                        self.pin(vx, span, c.encode_utf8(&mut buf), &pen, is_pua(c));
                        self.spaces(width);
                    }
                    None => self.spaces(width),
                },
            }
            vx += width;
        }
        self.close_run();
        self.fit_pins(look.metrics);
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

    fn pin(&mut self, col: u16, width: u16, text: &str, pen: &Pen, icon: bool) {
        let (bold, italic, color) = (
            pen.attrs.contains(Attrs::BOLD),
            pen.attrs.contains(Attrs::ITALIC),
            pen.ink(),
        );
        // In a reordered row a right-to-left word arrives last letter first: each joining letter
        // goes before the pinned letters to its right, so the word is pinned in logical order.
        if self.visual.is_on()
            && text.chars().next().is_some_and(bidi::joins)
            && let Some(last) = self.pins.last_mut()
            && last.col + last.width == col
            && (last.bold, last.italic, last.color) == (bold, italic, color)
            && self.pin_text[last.text.clone()]
                .chars()
                .next()
                .is_some_and(bidi::joins)
        {
            self.pin_text.insert_str(last.text.start, text);
            last.text.end = self.pin_text.len();
            last.width += width;
            return;
        }
        // A letter of a script that shapes across cells joins the pinned letters before it, so a
        // word shapes as one run over all its cells.
        if text.chars().next().is_some_and(shapes_across)
            && let Some(last) = self.pins.last_mut()
            && last.col + last.width == col
            && (last.bold, last.italic, last.color) == (bold, italic, color)
            && self.pin_text[last.text.clone()]
                .chars()
                .next()
                .is_some_and(shapes_across)
        {
            self.pin_text.push_str(text);
            last.text.end = self.pin_text.len();
            last.width += width;
            return;
        }
        let start = self.pin_text.len();
        self.pin_text.push_str(text);
        self.pins.push(Pin {
            col,
            width,
            text: start..self.pin_text.len(),
            icon,
            bold,
            italic,
            color,
            size: 0.0,
        });
    }

    /// The shared line and the pins (column, width, text), for tests.
    #[cfg(test)]
    pub(super) fn contents(&self) -> (&str, Vec<(u16, u16, &str)>) {
        let pins = self.pins.iter();
        let pins = pins.map(|p| (p.col, p.width, &self.pin_text[p.text.clone()]));
        (self.text.as_str(), pins.collect())
    }

    /// Gives each pin the font size that fits its ink in its cells. The ink, not the advance,
    /// decides: a symbol from a CJK font advances a whole em but inks one cell. Colour emoji
    /// have no outlines to measure and go by their advance.
    fn fit_pins(&mut self, m: &Metrics) {
        for p in &mut self.pins {
            let cells = usize::from(p.width.max(1));
            const CACHE_LIMIT: usize = 512 * 1024;
            let cost = p.text.len() + 64;
            if self.size_bytes + cost > CACHE_LIMIT {
                self.sizes.clear();
                self.size_bytes = 0;
            }
            if self.sizes.len() < cells {
                self.sizes.resize_with(cells, HashMap::new);
            }
            let sizes = &mut self.sizes[cells - 1];
            let text = &self.pin_text[p.text.clone()];
            p.size = match sizes.get(text) {
                Some(&size) => size,
                None => {
                    let span = f32::from(p.width) * m.cell_w;
                    let style = if p.icon { m.icons } else { m.style };
                    let right = rune::text::ink(text, style).map_or_else(
                        || rune::text::advance(text, style),
                        |ink| ink.bounds[0] + ink.bounds[2],
                    );
                    let size = if right > span + 0.5 {
                        m.style.size * span / right
                    } else {
                        m.style.size
                    };
                    if cost <= CACHE_LIMIT {
                        self.size_bytes += cost;
                        sizes.insert(Box::from(text), size);
                    }
                    size
                }
            };
        }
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

    /// Extract fills only when an image sits between the fills and glyphs.
    pub(super) fn take_background(&mut self, m: &Metrics, alpha: f32) -> GridRow {
        let mut row = GridRow::new("", Vec::new(), m.line_style());
        for (start, end, bg) in self.fills.drain(..) {
            row = row.fill(start, end, colors::color(bg).alpha(alpha));
        }
        row
    }

    /// Repaint the same shaped runs and geometry in the cursor's text color.
    /// The view clips this row to the block, keeping joined scripts intact.
    pub(super) fn block_row(&mut self, m: &Metrics, ink: Rgb) -> GridRow {
        self.fills.clear();
        let ink = colors::color(ink);
        for span in &mut self.spans {
            *span = span.clone().color(ink);
        }
        for pin in &mut self.pins {
            pin.color = ink;
        }
        for (_, _, color) in &mut self.boxes {
            *color = ink;
        }
        for deco in &mut self.decos {
            deco.color = ink;
        }
        self.grid_row(m, false, 1.0)
    }

    /// The row the buffers hold, as Rune draws it.
    pub(super) fn grid_row(&self, m: &Metrics, wrapped: bool, cell_alpha: f32) -> GridRow {
        let mut row = GridRow::new(self.text.as_str(), self.spans.clone(), m.line_style())
            .byte_order(!self.visual.is_on())
            .wraps(wrapped);
        for &(start, end, bg) in &self.fills {
            row = row.fill(start, end, colors::color(bg).alpha(cell_alpha));
        }
        for p in &self.pins {
            let base = if p.icon { m.icons } else { m.style };
            let style = TextStyle {
                size: p.size,
                weight: if p.bold { 700.0 } else { base.weight },
                italic: p.italic,
                tracking: 0.0,
                ..base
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

/// Whether `c` is a Private Use Area character: Nerd Font icons and other icon fonts.
fn is_pua(c: char) -> bool {
    matches!(c, '\u{E000}'..='\u{F8FF}' | '\u{F0000}'..='\u{FFFFD}' | '\u{100000}'..='\u{10FFFD}')
}

/// Whether `cell` shows nothing: empty or a space, on its own.
fn blank(cell: Cell) -> bool {
    cell.char().is_none_or(|c| c == ' ')
        && !cell
            .flags()
            .intersects(CellFlags::GRAPHEME.union(CellFlags::WIDE))
}

/// Whether `c` belongs to a script whose words shape across their cells: the Brahmic scripts of
/// South and Southeast Asia, where a vowel sign takes a cell of its own but draws on its
/// consonant, and consonants join into conjuncts.
fn shapes_across(c: char) -> bool {
    matches!(
        u32::from(c),
        0x0900..=0x0DFF // Devanagari to Sinhala
            | 0x0E00..=0x0FFF // Thai, Lao, Tibetan
            | 0x1000..=0x109F // Myanmar
            | 0x1780..=0x17FF // Khmer
            | 0x1900..=0x1AAF // Limbu to Tai Tham
            | 0x1B00..=0x1C4F // Balinese to Lepcha
            | 0xA800..=0xA82F // Syloti Nagri
            | 0xA840..=0xA8FF // Phags-pa, Saurashtra, Devanagari Extended
            | 0xA980..=0xAAFF // Javanese to Tai Viet
            | 0xABC0..=0xABFF // Meetei Mayek
            | 0x11000..=0x11FFF // Brahmi and the other historic Indic scripts
    )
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

/// Hash of what viewport row `y` shows apart from the selection: every cell, the resolved
/// colours and attributes of its style, grapheme clusters, the hovered link's cells, whether
/// the row wraps and, when it has blinking text, the blink's phase. Cheap next to building the
/// row, so moved rows are found without building. Also says whether the row blinks.
pub(super) fn fingerprint(t: &Terminal, y: u16, look: &Look<'_>) -> (u64, u64, bool) {
    let row = t.viewport_row(y);
    let cells = row.cells();
    let cols = t.cols();
    let mut h = Hasher::new();
    let mut effects = Hasher::new();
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
            effects.add(u64::from(x) | 1 << 40);
        }
    }
    if blinks {
        effects.add(u64::from(look.blink_off) | 1 << 41);
    }
    (h.finish(), effects.finish(), blinks)
}

/// Whether cell `x` (holding `c`) is drawn as shapes. Braille is, in a run of three cells or
/// more (graphs, plots), so it joins across cells; a spinner of one or two cells keeps the
/// font's dots.
fn drawn(c: char, cells: &[Cell], x: u16) -> bool {
    if !boxdraw::covers(c) {
        return false;
    }
    if !is_braille(c) {
        return true;
    }
    let x = usize::from(x);
    let braille = |cell: &Cell| cell.char().is_some_and(is_braille);
    let before = cells[..x]
        .iter()
        .rev()
        .take(2)
        .take_while(|c| braille(c))
        .count();
    let after = cells[x + 1..]
        .iter()
        .take(2)
        .take_while(|c| braille(c))
        .count();
    before + 1 + after >= 3
}

fn is_braille(c: char) -> bool {
    ('\u{2800}'..='\u{28FF}').contains(&c)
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

pub(super) fn mix(a: u64, b: u64) -> u64 {
    let m = u128::from(a ^ 0xa076_1d64_78bd_642f) * u128::from(b ^ 0xe703_7ed1_a0b4_28db);
    (m as u64) ^ (m >> 64) as u64
}

#[cfg(test)]
#[path = "row_tests.rs"]
mod tests;
