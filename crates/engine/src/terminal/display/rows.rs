//! Screen spans followed by the new history rows, newest first. Plain ASCII
//! costs a byte per cell. A new style or cluster is defined at its first use
//! under the next dense ID; these IDs never alias the owner's recycled IDs.

use std::collections::HashMap;
use std::ops::Range;

use super::{INVALID, LIMIT, Reader, Result, Terminal, Window};
use crate::grid::{LineSize, RowMeta, RowView};
use crate::terminal::{Cluster, StyleKey, cluster::MAX_CLUSTER_BYTES};
use crate::{Attrs, Cell, CellFlags, Color, CursorState, Style, StyleId, width};

const STYLES: usize = 1 << 16;
const CLUSTERS: usize = 1 << 14;
const END: u16 = u16::MAX;
const EXTENDED: u8 = 0x80;
const STYLED: u8 = 0x40;
const SPACERS: CellFlags = CellFlags::WIDE_SPACER.union(CellFlags::WRAP_SPACER);
const FLAGS: CellFlags = SPACERS.union(CellFlags::WIDE).union(CellFlags::GRAPHEME);

#[derive(Default)]
pub(super) struct Encoder {
    styles: HashMap<Style, u16>,
    clusters: HashMap<String, u16>,
    /// Bound text lookups to the dictionary budget even for repeated 64-byte clusters.
    /// Owner IDs are stable only while reading one frame.
    frame_clusters: HashMap<u32, Option<u16>>,
}

impl Encoder {
    pub fn needs_refresh(&self) -> bool {
        self.styles.len() + 1 >= STYLES * 3 / 4 || self.clusters.len() >= CLUSTERS * 3 / 4
    }

    pub fn encode(&mut self, t: &Terminal, w: Window, base: Option<Window>, out: &mut Vec<u8>) {
        let full = base.is_none();
        self.frame_clusters.clear();
        if full {
            self.styles.clear();
            self.clusters.clear();
        }
        let start = base.map_or(w.first, Window::top);
        let appended = (w.top() - start) as usize;
        for y in 0..w.rows {
            if !full && t.damage.source_row(y) == Some(y + appended as u16) {
                continue;
            }
            let span = if !full && appended == 0 && t.damage.scrolls().is_empty() {
                t.damage.changed_columns(y).unwrap_or(0..w.cols)
            } else {
                0..w.cols
            };
            out.extend(y.to_le_bytes());
            self.row(t, t.grid.row(y), span, full, out);
        }
        out.extend(END.to_le_bytes());
        let mut scratch = Vec::new();
        for line in (start..w.top()).rev() {
            let index = (line - t.grid.first_line()) as usize;
            self.row(t, t.grid.line_in(index, &mut scratch), 0..w.cols, full, out);
        }
    }

    fn row(
        &mut self,
        t: &Terminal,
        row: RowView<'_>,
        span: Range<u16>,
        full: bool,
        out: &mut Vec<u8>,
    ) {
        let len = row.cells().len() as u16;
        let span = span.start.min(len)..span.end.min(len);
        out.extend(len.to_le_bytes());
        out.extend(row.meta().flags.to_le_bytes());
        out.push(row.exit_status().unwrap_or(0));
        out.push(match row.line_size() {
            LineSize::Single => 0,
            LineSize::DoubleWidth => 1,
            LineSize::DoubleHeightTop => 2,
            LineSize::DoubleHeightBottom => 3,
        });
        out.extend(span.start.to_le_bytes());
        out.extend(span.end.to_le_bytes());
        for x in span {
            let cell = row.cell(x);
            if matches!(cell.bits(), 0 | 0x20..=0x7e) {
                out.push(cell.content() as u8);
                continue;
            }
            let mut flags = CellFlags(cell.flags().0 & FLAGS.0);
            let mut content = cell.content();
            if flags.contains(CellFlags::WIDE)
                && !row.cell(x + 1).flags().contains(CellFlags::WIDE_SPACER)
            {
                flags = flags.without(CellFlags::WIDE);
            }
            if flags.contains(CellFlags::WIDE_SPACER)
                && (x == 0 || !row.cell(x - 1).flags().contains(CellFlags::WIDE))
            {
                flags = CellFlags::WRAP_SPACER;
            }
            if flags.intersects(SPACERS) {
                content = 0;
            }
            let mut definition = None;
            if flags.contains(CellFlags::GRAPHEME) {
                let text = t.grapheme(&cell).unwrap_or_default();
                if let Some((id, new)) = self.cluster(content, text, full) {
                    content = id.into();
                    definition = new.then_some(text);
                } else {
                    flags = flags.without(CellFlags::GRAPHEME);
                    content = text.chars().next().unwrap_or(char::REPLACEMENT_CHARACTER) as u32;
                }
            }
            if !flags.contains(CellFlags::GRAPHEME)
                && (!valid_scalar(content) || content == 0 && flags.contains(CellFlags::WIDE))
            {
                content = char::REPLACEMENT_CHARACTER as u32;
            }
            let style = *t.style(cell.style());
            let tag = EXTENDED | flags.0 as u8;
            if style != Style::default() {
                out.push(tag | STYLED);
                self.style(style, full, out);
            } else if flags == CellFlags::EMPTY && matches!(content, 0 | 0x20..=0x7e) {
                out.push(content as u8);
                continue;
            } else {
                out.push(tag);
            }
            if flags.contains(CellFlags::GRAPHEME) {
                out.extend((content as u16).to_le_bytes());
            } else {
                out.extend(content.to_le_bytes());
            }
            if let Some(text) = definition {
                out.push(text.len() as u8);
                out.extend_from_slice(text.as_bytes());
            }
        }
    }

    fn cluster(&mut self, owner: u32, text: &str, full: bool) -> Option<(u16, bool)> {
        if let Some(&id) = self.frame_clusters.get(&owner) {
            return id.map(|id| (id, false));
        }
        let cap = budget(CLUSTERS, full);
        if self.frame_clusters.len() >= cap || text.len() > MAX_CLUSTER_BYTES {
            return None;
        }
        let result = if let Some(&id) = self.clusters.get(text) {
            Some((id, false))
        } else if self.clusters.len() < cap && valid_cluster(text) {
            let id = self.clusters.len() as u16;
            self.clusters.insert(text.to_owned(), id);
            Some((id, true))
        } else {
            None
        };
        self.frame_clusters.insert(owner, result.map(|(id, _)| id));
        result
    }

    fn style(&mut self, style: Style, full: bool, out: &mut Vec<u8>) {
        if let Some(id) = self.styles.get(&style) {
            out.extend(id.to_le_bytes());
        } else if self.styles.len() + 1 < budget(STYLES, full) {
            let id = (self.styles.len() + 1) as u16;
            self.styles.insert(style, id);
            out.extend(id.to_le_bytes());
            for color in [style.fg, style.bg, style.underline_color] {
                match color {
                    Color::Default => out.push(0),
                    Color::Indexed(i) => out.extend([1, i]),
                    Color::Rgb(r, g, b) => out.extend([2, r, g, b]),
                }
            }
            out.extend(style.attrs.bits().to_le_bytes());
        } else {
            out.extend(0u16.to_le_bytes());
        }
    }
}

/// Even a screen full of unique colors must leave room for subsequent patches.
fn budget(cap: usize, full: bool) -> usize {
    if full { cap / 2 } else { cap }
}

fn valid_scalar(content: u32) -> bool {
    content == 0
        || char::from_u32(content)
            .is_some_and(|c| !c.is_control() && width::char_width(content) != 0)
}

fn valid_cluster(text: &str) -> bool {
    let mut chars = text.chars();
    let Some(base) = chars.next() else {
        return false;
    };
    let props = width::props(base as u32);
    if props.width() == 0 || chars.as_str().is_empty() || text.len() > MAX_CLUSTER_BYTES {
        return false;
    }
    let mut cluster = Cluster::start(0, 0, base, props);
    for c in chars {
        let props = width::props(c as u32);
        if !cluster.joins(c, props) {
            return false;
        }
        cluster.skip(c, props);
        cluster.prev = c;
    }
    true
}

#[derive(Default)]
pub(super) struct Update {
    rows: Vec<(usize, RowMeta)>,
    cells: Vec<Cell>,
    styles: Vec<StyleKey>,
    clusters: Vec<String>,
    next_style: usize,
    next_cluster: usize,
}

impl Update {
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn read(
        r: &mut Reader<'_>,
        w: Window,
        cursor: CursorState,
        base: Option<&Terminal>,
    ) -> Result<Self> {
        let mut update = Self {
            next_style: base.map_or(1, |t| t.styles.id_bound()),
            next_cluster: base.map_or(0, |t| t.graphemes.id_bound()),
            ..Self::default()
        };
        let mut next = r.u16()?;
        for y in 0..w.rows {
            let old = base.and_then(|t| t.line_row(w.top() + u64::from(y)));
            let size = if next == y {
                let size = update.row(r, w.cols, w.history + y as usize, old)?;
                next = r.u16()?;
                size
            } else {
                old.ok_or(INVALID)?.line_size()
            };
            if y == cursor.y && size.is_double() && cursor.x >= (w.cols / 2).max(1) {
                return Err(INVALID);
            }
        }
        if next != END {
            return Err(INVALID);
        }
        let retained = base.map_or(0, |t| (t.screen_top() as u64 - w.first) as usize);
        for index in (retained..w.history).rev() {
            update.row(r, w.cols, index, None)?;
        }
        Ok(update)
    }

    fn row(
        &mut self,
        r: &mut Reader<'_>,
        cols: u16,
        index: usize,
        old: Option<RowView<'_>>,
    ) -> Result<LineSize> {
        let meta = RowMeta {
            len: r.u16()?,
            flags: r.u16()?,
            exit: r.byte()?,
            size: match r.byte()? {
                0 => LineSize::Single,
                1 => LineSize::DoubleWidth,
                2 => LineSize::DoubleHeightTop,
                3 => LineSize::DoubleHeightBottom,
                _ => return Err(INVALID),
            },
        };
        let (start, end) = (r.u16()?, r.u16()?);
        if !meta.valid_display(cols) || start > end || end > meta.len {
            return Err(INVALID);
        }
        let at = self.cells.len();
        let len = meta.len as usize;
        self.cells.resize(at + len, Cell::BLANK);
        if start != 0 || end != meta.len {
            let old = old.ok_or(INVALID)?.cells();
            let kept = len.min(old.len());
            self.cells[at..at + kept].copy_from_slice(&old[..kept]);
        }
        for x in start..end {
            let cell = self.cell(r)?;
            self.cells[at + x as usize] = cell;
        }
        let mut wide = false;
        for cell in &self.cells[at..] {
            let flags = cell.flags();
            if wide != flags.contains(CellFlags::WIDE_SPACER)
                || flags.contains(SPACERS)
                || flags.intersects(SPACERS)
                    && (!cell.is_empty() || flags.contains(CellFlags::WIDE))
                || flags.contains(CellFlags::WIDE) && cell.is_empty()
            {
                return Err(INVALID);
            }
            wide = flags.contains(CellFlags::WIDE);
        }
        if wide {
            return Err(INVALID);
        }
        self.rows.push((index, meta));
        Ok(meta.size)
    }

    fn cell(&mut self, r: &mut Reader<'_>) -> Result<Cell> {
        let tag = r.byte()?;
        if matches!(tag, 0 | 0x20..=0x7e) {
            return Ok(Cell::new(tag.into(), StyleId::DEFAULT, CellFlags::EMPTY));
        }
        if tag & !(FLAGS.0 as u8 | STYLED) != EXTENDED {
            return Err(INVALID);
        }
        let flags = CellFlags(u16::from(tag) & FLAGS.0);
        let style = if tag & STYLED != 0 {
            r.u16()? as usize
        } else {
            0
        };
        if style > self.next_style {
            return Err(INVALID);
        }
        if style == self.next_style {
            let style = Style {
                fg: read_color(r)?,
                bg: read_color(r)?,
                underline_color: read_color(r)?,
                attrs: Attrs::from_bits(r.u16()?).ok_or(INVALID)?,
            };
            self.styles.push(StyleKey { style, link: 0 });
            self.next_style += 1;
        }
        let content = if flags.contains(CellFlags::GRAPHEME) {
            let id = r.u16()? as usize;
            if id >= CLUSTERS {
                return Err(LIMIT);
            }
            if id > self.next_cluster {
                return Err(INVALID);
            }
            if id == self.next_cluster {
                let n = r.byte()? as usize;
                let text = r.text(n)?;
                if !valid_cluster(text) {
                    return Err(INVALID);
                }
                self.clusters.push(text.to_owned());
                self.next_cluster += 1;
            }
            id as u32
        } else {
            let content = r.u32()?;
            if !valid_scalar(content) {
                return Err(INVALID);
            }
            content
        };
        Ok(Cell::new(content, StyleId(style as u32), flags))
    }

    /// A reset can reuse absolute line numbers and cluster IDs. Check even
    /// offscreen selected rows before replacing the old grid or dictionaries.
    pub fn changes_selection(&self, t: &Terminal, w: Window, full: bool) -> bool {
        let Some(selection) = t.selection() else {
            return false;
        };
        let Some((a, b)) = selection.range() else {
            return full;
        };
        let mut cells = self.cells.as_slice();
        for &(index, meta) in &self.rows {
            let (row, rest) = cells.split_at(meta.len as usize);
            cells = rest;
            let line = w.first + index as u64;
            if !(a.line..=b.line).contains(&line) {
                continue;
            }
            let Some(old) = t.line_row(line) else {
                return true;
            };
            if old.wrapped() != meta.wrapped() || old.cells().len() != row.len() {
                return true;
            }
            for (before, after) in old.cells().iter().zip(row) {
                if before.flags() != after.flags() {
                    return true;
                }
                if full && after.flags().contains(CellFlags::GRAPHEME) {
                    if t.grapheme(before)
                        != self
                            .clusters
                            .get(after.content() as usize)
                            .map(String::as_str)
                    {
                        return true;
                    }
                } else if before.content() != after.content() {
                    return true;
                }
            }
        }
        false
    }

    pub fn apply(self, t: &mut Terminal) {
        t.styles.extend_display(self.styles);
        t.graphemes.extend_display(self.clusters);
        let top = t.history_len() - t.display_offset;
        let mut cells = self.cells.as_slice();
        for (index, meta) in self.rows {
            let (row, rest) = cells.split_at(meta.len as usize);
            t.grid.display_row(index, meta, row);
            cells = rest;
            t.double_rows |= meta.size.is_double();
            if (top..top + t.rows() as usize).contains(&index) {
                t.damage.mark((index - top) as u16);
            }
        }
    }
}

fn read_color(r: &mut Reader<'_>) -> Result<Color> {
    match r.byte()? {
        0 => Ok(Color::Default),
        1 => Ok(Color::Indexed(r.byte()?)),
        2 => Ok(Color::Rgb(r.byte()?, r.byte()?, r.byte()?)),
        _ => Err(INVALID),
    }
}
