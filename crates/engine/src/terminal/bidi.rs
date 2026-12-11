//! Right-to-left text on screen, after "BiDi in Terminal Emulators" (terminal-wg): the data
//! stays in logical order and only its display is reordered, a paragraph (soft-wrapped rows
//! joined) at a time. Each paragraph keeps the modes it was written under, stored on its first
//! row: a line feed into a new paragraph gives it the current modes, and so does a mode change
//! while the cursor is at a paragraph's first position, as the spec says. In implicit mode (the default) each paragraph runs through the bidi
//! algorithm, left-to-right unless SCP or autodetection (DECSET 2501) says otherwise; in
//! explicit mode (BDSM reset) a row shows as written, reversed whole when the direction is
//! right-to-left. The alternate screen is no exception: a full-screen program that lays out its
//! own BiDi switches to explicit mode, as the spec asks.
//! Rows with nothing right-to-left in them cost one scan of their cells; others are cached by
//! content, so a cached row is never stale whatever the renderer does with damage.

use super::Terminal;
use crate::bidi::{Bidi, BidiClass, Direction, bidi_class, is_mirrored};
use crate::cell::{Cell, CellFlags};

/// Paragraphs longer than this many rows show as in explicit mode (the spec's DoS cap).
const MAX_ROWS: usize = 500;

/// Rows reordered for display: which logical column each visual column shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VisualRow {
    rtl: bool,
    to_logical: Vec<u16>,
    to_visual: Vec<u16>,
    /// Per logical column: the embedding level, and `MIRRORED`.
    flags: Vec<u8>,
}

const MIRRORED: u8 = 0x80;

impl VisualRow {
    /// The paragraph runs right to left: its text aligns to the right edge.
    pub fn is_rtl_paragraph(&self) -> bool {
        self.rtl
    }

    /// The logical column drawn at visual column `x`. A wide character takes two visual
    /// columns: its cell at the left one, its spacer at the right.
    pub fn logical(&self, x: u16) -> u16 {
        self.to_logical.get(usize::from(x)).copied().unwrap_or(x)
    }

    /// The visual column logical column `col` is drawn at.
    pub fn visual(&self, col: u16) -> u16 {
        self.to_visual.get(usize::from(col)).copied().unwrap_or(col)
    }

    /// The embedding level of logical column `col`.
    pub fn level(&self, col: u16) -> u8 {
        self.flags
            .get(usize::from(col))
            .map_or(0, |f| f & !MIRRORED)
    }

    /// Logical column `col` reads right to left: an I-beam cursor goes on its right side.
    pub fn is_rtl(&self, col: u16) -> bool {
        self.level(col) & 1 == 1
    }

    /// Logical column `col` is drawn mirrored: as [`crate::bidi::mirror`] of its character
    /// when there is one, else as its own glyph flipped.
    pub fn is_mirrored(&self, col: u16) -> bool {
        self.flags
            .get(usize::from(col))
            .is_some_and(|f| f & MIRRORED != 0)
    }
}

/// SCP's paragraph direction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Path {
    #[default]
    Default,
    Ltr,
    Rtl,
}

/// The modes as a paragraph's first row stores them.
const EXPLICIT: u8 = 1;
const RTL: u8 = 2;
const AUTODETECT: u8 = 4;
const BOXES: u8 = 8;

/// The current BiDi modes and the layout cache.
#[derive(Default)]
pub(super) struct BidiState {
    /// `[terminal] bidi = "implicit"`: reorder at all.
    pub enabled: bool,
    /// BDSM (ANSI mode 8) reset.
    pub explicit: bool,
    /// SCP.
    pub path: Path,
    /// DECSET 2501: implicit paragraphs take the direction of their first strong character.
    pub autodetect: bool,
    /// DECSET 2500: box drawing (U+2500..U+257F) mirrors at right-to-left levels.
    pub mirror_boxes: bool,
    /// A mode is set, or some row holds one: line feeds must stamp paragraphs. Until then a line
    /// feed costs one test of this flag.
    stamping: bool,
    bidi: Bidi,
    cache: Vec<Entry>,
    cached_bytes: usize,
    /// Wrapped paragraphs read since the last possible grid mutation.
    scans: Vec<(usize, usize, Scan)>,
    clock: u64,
    /// Scratch: the paragraph's characters and where each sits.
    chars: Vec<char>,
    units: Vec<Unit>,
    levels: Vec<u8>,
    order: Vec<usize>,
    /// The last row laid out in explicit right-to-left mode.
    explicit_row: VisualRow,
}

/// One character of a paragraph: its row (relative to the paragraph's first), column and
/// width in cells.
#[derive(Clone, Copy)]
struct Unit {
    row: u32,
    col: u16,
    width: u8,
}

struct Entry {
    bytes: usize,
    first_line: u64,
    key: u64,
    used: u64,
    rows: Vec<VisualRow>,
}

impl BidiState {
    pub(super) fn invalidate(&mut self) {
        self.scans.clear();
    }

    pub fn new(enabled: bool) -> Self {
        BidiState {
            enabled,
            ..BidiState::default()
        }
    }

    fn modes(&self) -> u8 {
        let bit = |on, bit| if on { bit } else { 0 };
        bit(self.explicit, EXPLICIT)
            | bit(self.path == Path::Rtl, RTL)
            | bit(self.autodetect, AUTODETECT)
            | bit(self.mirror_boxes, BOXES)
    }
}

/// Paragraph facts found in one pass over its cells.
#[derive(Clone, Copy)]
struct Scan {
    key: u64,
    /// The first strong character is right-to-left (None: there is none).
    first_rtl: Option<bool>,
    any_rtl: bool,
}

impl Terminal {
    /// SCP `CSI Ps SP k`: the paragraph direction, 0 the default (left to right), 1 left to
    /// right, 2 right to left.
    pub(super) fn set_character_path(&mut self, path: u16) {
        let path = match path {
            0 => Path::Default,
            1 => Path::Ltr,
            2 => Path::Rtl,
            _ => return,
        };
        self.bidi.path = path;
        self.bidi_mode_changed();
    }

    /// A BiDi mode changed: the paragraph whose first position the cursor is at takes it.
    pub(super) fn bidi_mode_changed(&mut self) {
        self.bidi.stamping |= self.bidi.modes() != 0;
        if self.cursor.x == 0 {
            self.enter_paragraph();
        }
    }

    /// The cursor's row takes the current modes when it starts a paragraph (a line feed moved
    /// the cursor there, or a mode changed at its start).
    #[inline]
    pub(super) fn enter_paragraph(&mut self) {
        if !self.bidi.stamping {
            return;
        }
        let y = self.cursor.y;
        let index = self.grid.history_len() + usize::from(y);
        if index > 0 && self.grid.line(index - 1).wrapped() {
            return;
        }
        let modes = self.bidi.modes();
        if self.grid.row(y).bidi() != modes {
            self.grid.row_mut(y).set_bidi(modes);
            self.damage.mark(y);
        }
    }

    /// Viewport row `y` as it is displayed: `None` when it shows in logical order (nothing
    /// right-to-left in its paragraph, or BiDi off), else the column maps, levels and
    /// mirroring. See [`VisualRow`].
    pub fn visual_row(&mut self, y: u16) -> Option<&VisualRow> {
        if !self.bidi.enabled || y >= self.rows() {
            return None;
        }
        let index = self.grid.history_len() - self.display_offset + usize::from(y);
        let cached = self
            .bidi
            .scans
            .iter()
            .rev()
            .find(|&&(a, b, _)| a <= index && index <= b)
            .copied();
        let (first, last) = cached.map_or_else(|| self.paragraph(index), |(a, b, _)| (a, b));
        let modes = self.grid.line(first).bidi();
        let explicit = modes & EXPLICIT != 0;
        let model_rtl = modes & RTL != 0;
        let boxes = modes & BOXES != 0;
        let too_long = last - first + 1 > MAX_ROWS;
        if explicit || too_long {
            if !model_rtl {
                return None;
            }
            return Some(self.mirrored_row(index, boxes));
        }
        let scan = if let Some((_, _, scan)) = cached {
            scan
        } else {
            let scan = self.scan(first, last);
            if first != last {
                if self.bidi.scans.len() >= 128 {
                    self.bidi.scans.clear();
                }
                self.bidi.scans.push((first, last, scan));
            }
            scan
        };
        let rtl = match scan.first_rtl {
            Some(rtl) if modes & AUTODETECT != 0 => rtl,
            _ => model_rtl,
        };
        if !rtl && !scan.any_rtl {
            return None;
        }
        let key = scan.key ^ u64::from(rtl) << 63 ^ u64::from(boxes) << 62;
        let first_line = self.grid.first_line() + first as u64;
        self.bidi.clock += 1;
        let clock = self.bidi.clock;
        let hit = self
            .bidi
            .cache
            .iter()
            .position(|e| e.first_line == first_line && e.key == key);
        let at = match hit {
            Some(at) => at,
            None => {
                let rows = self.layout(first, last, rtl, boxes);
                let bytes = rows.capacity() * size_of::<VisualRow>()
                    + rows
                        .iter()
                        .map(|r| {
                            2 * (r.to_logical.capacity() + r.to_visual.capacity())
                                + r.flags.capacity()
                        })
                        .sum::<usize>();
                let entry = Entry {
                    bytes,
                    first_line,
                    key,
                    used: clock,
                    rows,
                };
                let cap = usize::from(self.rows()) * 2 + 8;
                while !self.bidi.cache.is_empty()
                    && (self.bidi.cache.len() >= cap || self.bidi.cached_bytes + bytes > 12 << 20)
                {
                    let oldest = (0..self.bidi.cache.len())
                        .min_by_key(|&i| self.bidi.cache[i].used)
                        .unwrap_or(0);
                    self.bidi.cached_bytes -= self.bidi.cache.swap_remove(oldest).bytes;
                }
                self.bidi.cached_bytes += bytes;
                self.bidi.cache.push(entry);
                self.bidi.cache.len() - 1
            }
        };
        let entry = &mut self.bidi.cache[at];
        entry.used = clock;
        entry.rows.get(index - first)
    }

    /// The grid rows of the paragraph holding row `index`, first and last.
    fn paragraph(&self, index: usize) -> (usize, usize) {
        let total = self.grid.total_lines();
        let mut first = index;
        while first > 0 && index - first <= MAX_ROWS && self.grid.meta(first - 1).wrapped() {
            first -= 1;
        }
        let mut last = index;
        while last + 1 < total && last - first <= MAX_ROWS && self.grid.meta(last).wrapped() {
            last += 1;
        }
        (first, last)
    }

    /// The base character of a cell (a cluster's first), `None` for spacers.
    fn base(&self, cell: &Cell) -> Option<char> {
        let flags = cell.flags();
        if flags.intersects(CellFlags::WIDE_SPACER.union(CellFlags::WRAP_SPACER)) {
            return None;
        }
        if flags.contains(CellFlags::GRAPHEME) {
            return self.graphemes.try_get(cell.content())?.chars().next();
        }
        // An erased cell between written ones reads as a space.
        Some(
            char::from_u32(cell.content())
                .filter(|&c| c != '\0')
                .unwrap_or(' '),
        )
    }

    /// The written cells of grid row `i`: trailing erased cells don't take part.
    fn written(&self, i: usize) -> &[Cell] {
        let cells = self.grid.line(i).cells();
        let len = cells
            .iter()
            .rposition(|c| c.content() != 0 || c.flags().contains(CellFlags::WIDE_SPACER))
            .map_or(0, |p| p + 1);
        &cells[..len]
    }

    /// One pass over rows `first..=last`: a hash of what the layout depends on, and whether
    /// anything is right to left. Free of lookups below U+0590, where nothing is.
    fn scan(&self, first: usize, last: usize) -> Scan {
        let mut key = 0xcbf2_9ce4_8422_2325u64;
        let mut mix = |v: u64| key = (key ^ v).wrapping_mul(0x0000_0100_0000_01b3);
        // The text may survive a resize unchanged, but erased cells and
        // right alignment still depend on the full width.
        mix(u64::from(self.cols()));
        let mut first_rtl = None;
        let mut any_rtl = false;
        for i in first..=last {
            let cells = self.written(i);
            mix(cells.len() as u64 | 1 << 40);
            for cell in cells {
                let Some(c) = self.base(cell) else {
                    mix(1 << 41);
                    continue;
                };
                mix(u64::from(c as u32) | u64::from(cell.flags().contains(CellFlags::WIDE)) << 32);
                if (c as u32) < 0x590 {
                    if first_rtl.is_none() && bidi_class(c) == BidiClass::L {
                        first_rtl = Some(false);
                    }
                    continue;
                }
                match bidi_class(c) {
                    BidiClass::R | BidiClass::AL => {
                        any_rtl = true;
                        first_rtl.get_or_insert(true);
                    }
                    BidiClass::L => {
                        first_rtl.get_or_insert(false);
                    }
                    _ => {}
                }
            }
        }
        Scan {
            key,
            first_rtl,
            any_rtl,
        }
    }

    /// Runs the algorithm over rows `first..=last` in direction `rtl` and lays out each row.
    fn layout(&mut self, first: usize, last: usize, rtl: bool, boxes: bool) -> Vec<VisualRow> {
        let mut chars = std::mem::take(&mut self.bidi.chars);
        let mut units = std::mem::take(&mut self.bidi.units);
        chars.clear();
        units.clear();
        for i in first..=last {
            for (col, cell) in self.written(i).iter().enumerate() {
                if let Some(c) = self.base(cell) {
                    chars.push(c);
                    units.push(Unit {
                        row: (i - first) as u32,
                        col: col as u16,
                        width: if cell.flags().contains(CellFlags::WIDE) {
                            2
                        } else {
                            1
                        },
                    });
                }
            }
        }
        let state = &mut self.bidi;
        let dir = if rtl { Direction::Rtl } else { Direction::Ltr };
        state.bidi.resolve(chars.iter().copied(), dir);
        let cols = self.grid.cols();
        let mut rows = Vec::with_capacity(last - first + 1);
        let mut start = 0;
        for r in 0..=(last - first) as u32 {
            let end = start + units[start..].iter().take_while(|u| u.row == r).count();
            state
                .bidi
                .line(start..end, &mut state.levels, &mut state.order);
            let mut row = VisualRow {
                rtl,
                to_logical: Vec::with_capacity(usize::from(cols)),
                to_visual: vec![0; usize::from(cols)],
                flags: vec![u8::from(rtl); usize::from(cols)],
            };
            let used: u16 = units[start..end].iter().map(|u| u16::from(u.width)).sum();
            // Erased cells sit at the end of the line in its direction: on the left of a
            // right-to-left one, farthest-right logical first.
            let erased = (used..cols).collect::<Vec<u16>>();
            if rtl {
                row.to_logical.extend(erased.iter().rev());
            }
            for &k in &state.order {
                let u = units[k];
                let level = state.levels[k - start];
                let mirrored = level & 1 == 1
                    && (is_mirrored(chars[k])
                        || boxes && ('\u{2500}'..='\u{257f}').contains(&chars[k]));
                for w in 0..u16::from(u.width) {
                    row.to_logical.push(u.col + w);
                    if let Some(f) = row.flags.get_mut(usize::from(u.col + w)) {
                        *f = level | if mirrored { MIRRORED } else { 0 };
                    }
                }
            }
            if !rtl {
                row.to_logical.extend(erased);
            }
            row.to_logical.resize(usize::from(cols), 0);
            for (x, &col) in row.to_logical.iter().enumerate() {
                if let Some(v) = row.to_visual.get_mut(usize::from(col)) {
                    *v = x as u16;
                }
            }
            rows.push(row);
            start = end;
        }
        self.bidi.chars = chars;
        self.bidi.units = units;
        rows
    }

    /// Explicit right-to-left: grid row `index` reversed whole, mirrorable glyphs mirrored.
    fn mirrored_row(&mut self, index: usize, boxes: bool) -> &VisualRow {
        let cols = self.grid.cols();
        let mut row = VisualRow {
            rtl: true,
            to_logical: Vec::with_capacity(usize::from(cols)),
            to_visual: vec![0; usize::from(cols)],
            flags: vec![1; usize::from(cols)],
        };
        let cells = self.grid.line(index).cells();
        let mut col = usize::from(cols);
        while col > 0 {
            col -= 1;
            let cell = cells.get(col).copied().unwrap_or(Cell::BLANK);
            if cell.flags().contains(CellFlags::WIDE_SPACER) && col > 0 {
                row.to_logical.extend([col as u16 - 1, col as u16]);
                col -= 1;
                continue;
            }
            if let Some(c) = self.base(&cell)
                && (is_mirrored(c) || boxes && ('\u{2500}'..='\u{257f}').contains(&c))
            {
                row.flags[col] |= MIRRORED;
            }
            row.to_logical.push(col as u16);
        }
        for (x, &col) in row.to_logical.iter().enumerate() {
            row.to_visual[usize::from(col)] = x as u16;
        }
        self.bidi.explicit_row = row;
        &self.bidi.explicit_row
    }
}

crate::snapshot::tags!(Path { Default, Ltr, Rtl });
crate::snapshot::record!(BidiState { enabled, explicit, path, autodetect, mirror_boxes, stamping } default { bidi, cache, cached_bytes, scans, clock, chars, units, levels, order, explicit_row });
