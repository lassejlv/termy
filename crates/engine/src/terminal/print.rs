//! Printing: placing characters on the grid and autowrap. Runs of ASCII and of
//! UTF-8 text are written in one pass per row; grapheme cluster rules live in
//! `cluster`.

use super::Terminal;
use super::cluster::{Cluster, ClusterCache, ClusterText, Effect};
use super::memo::Placed;
use crate::cell::{Cell, CellFlags, fill_ascii};
use crate::intern::Interner;
use crate::parser::decode_utf8;
use crate::style::StyleId;
use crate::width::{self, Props};

/// Outcome of offering a code point to the cluster before it in a batched run.
enum Join {
    /// Appended to the cluster (or dropped as an unused variation selector).
    Consumed,
    /// Appended to the cluster, which now needs a spacer cell after it.
    Widened,
    /// Needs `print`: a width change that does not fit here.
    Stop,
    /// Starts a new cluster.
    Place,
}

/// Why a batched run stopped.
enum Run {
    /// End of text, a control, malformed input, a character that does not fit, or a full row.
    End,
    /// This character may join the cluster before it (it was not written).
    Check(u32, usize, Props),
}

/// The printable character at the start of `bytes`, with its length and properties.
#[inline(always)]
pub(super) fn next_char(bytes: &[u8]) -> Option<(u32, usize, Props)> {
    match *bytes.first()? {
        b @ 0x20..=0x7e => Some((b as u32, 1, Props::ASCII)),
        0x00..=0x7f => None,
        _ => {
            let (cp, len) = decode_utf8(bytes)?;
            Some((cp, len, width::props(cp)))
        }
    }
}

/// Writes characters that start new clusters into `cells` from column `x`,
/// advancing `x`, `used` (bytes consumed) and `last`. The first character was
/// already offered to the cluster before it. Kept out of line and free of
/// calls so its few live values stay in registers.
#[inline(never)]
fn write_run(
    cells: &mut [Cell],
    bytes: &[u8],
    x: &mut usize,
    used: &mut usize,
    last: &mut Last,
    pen: Cell,
) -> Run {
    let (mut col, mut pos, mut prev) = (*x, *used, *last);
    let mut next = next_char(&bytes[pos..]);
    let run = loop {
        let Some((cp, len, props)) = next else {
            break Run::End;
        };
        let w = props.width() as usize;
        let Some(dst) = cells.get_mut(col..col + w) else {
            break Run::End;
        };
        if w == 1 {
            dst[0] = pen.with(cp, CellFlags::EMPTY);
        } else {
            dst[0] = pen.with(cp, CellFlags::WIDE);
            dst[1] = pen.with(0, CellFlags::WIDE_SPACER);
        }
        prev = Last { x: col, pos };
        col += w;
        pos += len;
        if col == cells.len() {
            break Run::End;
        }
        next = next_char(&bytes[pos..]);
        // A regional indicator joins only another one; anything else with
        // cluster bits may join or lead a cluster.
        if let Some((cp, len, next_props)) = next
            && next_props.needs_cluster_check()
            && (!next_props.regional() || props.regional())
        {
            break Run::Check(cp, len, next_props);
        }
    };
    (*x, *used, *last) = (col, pos, prev);
    run
}

/// Writes a memoized cluster into its base cell at `last`, widening it into
/// the cell at `x` when it grew wide; false when that does not fit or the
/// cluster would narrow (only `print` handles either).
fn place(cells: &mut [Cell], x: &mut usize, last: Last, pen: Cell, placed: Placed) -> bool {
    let base_wide = cells[last.x].flags().contains(CellFlags::WIDE);
    match (base_wide, placed.wide) {
        (false, true) if *x < cells.len() => {
            cells[*x] = pen.with(0, CellFlags::WIDE_SPACER);
            *x += 1;
        }
        (false, true) | (true, false) => return false,
        _ => {}
    }
    let flags = if placed.wide {
        CellFlags::GRAPHEME.union(CellFlags::WIDE)
    } else {
        CellFlags::GRAPHEME
    };
    cells[last.x] = pen.with(placed.id, flags);
    true
}

/// `Joining::cluster` is built and describes the last written character.
const OPEN: u8 = 1;
/// After an emoji ZWJ: a pictograph without join bits may still join.
const WATCH: u8 = 2;

/// The last character a batched run wrote: its column and where it starts in
/// the input.
#[derive(Clone, Copy, Default)]
struct Last {
    x: usize,
    pos: usize,
}

impl Last {
    /// Its code point and properties, decoded again from the input.
    fn char(self, bytes: &[u8]) -> (char, Props) {
        let (cp, _, props) = next_char(&bytes[self.pos..]).unwrap_or((0xfffd, 1, Props::ASCII));
        (
            char::from_u32(cp).unwrap_or(char::REPLACEMENT_CHARACTER),
            props,
        )
    }
}

/// Cluster state of a batched run, kept out of the loop's registers.
struct Joining<'a> {
    cluster: Cluster,
    /// Column and row where the run starts.
    base: (usize, u16),
    /// The input of the run.
    bytes: &'a [u8],
}

impl Joining<'_> {
    /// Offers `cp` to the cluster of the last written character, building that
    /// cluster on first use; `room` says a spacer cell fits after it. Returns
    /// what to do with `cp` and the new state bits.
    #[cold]
    #[inline(never)]
    fn join(
        &mut self,
        state: u8,
        last: Last,
        cp: u32,
        props: Props,
        text: &mut ClusterText,
        room: bool,
    ) -> (Join, u8) {
        let c = char::from_u32(cp).unwrap_or(char::REPLACEMENT_CHARACTER);
        if state & OPEN == 0 {
            let (base, base_props) = last.char(self.bytes);
            let (x0, y) = self.base;
            self.cluster = Cluster::start((x0 + last.x) as u16, y, base, base_props);
        }
        let cluster = &mut self.cluster;
        if !cluster.joins(c, props) {
            // Without a cell of its own, or a stray emoji modifier: left to `print`.
            return (
                if props.joins() {
                    Join::Stop
                } else {
                    Join::Place
                },
                OPEN,
            );
        }
        let mut join = Join::Consumed;
        match cluster.effect(c) {
            Effect::Ignore => cluster.skip(c, props),
            Effect::Wide if !cluster.wide() => {
                if !room {
                    return (Join::Stop, OPEN);
                }
                cluster.set_wide(true);
                cluster.append(c, props, text);
                join = Join::Widened;
            }
            _ => cluster.append(c, props, text),
        }
        (
            join,
            if cluster.after_joiner() {
                OPEN | WATCH
            } else {
                OPEN
            },
        )
    }

    /// Stores the finished, extended cluster into its cell when its text is
    /// already interned; false leaves that to `print`, which can grow the table.
    #[cold]
    #[inline(never)]
    fn store(
        &self,
        cells: &mut [Cell],
        cache: &mut ClusterCache,
        graphemes: &Interner<String>,
        text: &ClusterText,
    ) -> bool {
        let Some(id) = cache.lookup(graphemes, text) else {
            return false;
        };
        let cell = &mut cells[self.cluster.x as usize - self.base.0];
        cell.set_content(id);
        cell.set_flags(cell.flags().union(CellFlags::GRAPHEME));
        true
    }
}

/// Properties of a code point; printable ASCII skips the table.
#[inline]
fn char_props(cp: u32) -> Props {
    if (0x20..0x7f).contains(&cp) {
        Props::ASCII
    } else {
        width::props(cp)
    }
}

impl Terminal {
    /// Right edge for printing at the cursor: the right margin when inside it.
    #[inline]
    pub(super) fn right_edge(&self) -> u16 {
        let edge = if self.cursor.x <= self.margins.right {
            self.margins.right
        } else {
            self.cols() - 1
        };
        if self.double_rows {
            edge.min(self.line_end(self.cursor.y))
        } else {
            edge
        }
    }

    pub(super) fn print_ascii(&mut self, bytes: &[u8]) {
        if self.modes.insert || self.charsets.active() || self.modes.vt52_address.is_some() {
            for &b in bytes {
                self.print(b as char);
            }
            return;
        }
        if self.cluster.extended() {
            self.flush_cluster();
        }
        let pen = self.pen_cell();
        let Some(&last) = bytes.last() else {
            return;
        };
        // Most runs end on the cursor row before its right edge.
        let (x, y) = (self.cursor.x as usize, self.cursor.y);
        if !self.cursor.pending_wrap && x + bytes.len() <= self.right_edge() as usize {
            let end = x + bytes.len();
            let mut row = self.grid.row_mut(y);
            row.split_wide(x);
            row.split_wide(end);
            fill_ascii(row.cells_for_write(x, end), bytes, pen);
            self.cursor.x = end as u16;
            self.mark_cells(y, x, end);
            self.images_covered(y, x, end);
            self.cluster = Cluster::ascii((end - 1) as u16, y, last as char);
            return;
        }
        let mut rest = bytes;
        loop {
            if self.cursor.pending_wrap {
                self.wrap();
            }
            let (x, y) = (self.cursor.x as usize, self.cursor.y);
            let right = self.right_edge() as usize;
            let n = rest.len().min(right + 1 - x);
            let mut row = self.grid.row_mut(y);
            row.split_wide(x);
            row.split_wide(x + n);
            fill_ascii(row.cells_for_write(x, x + n), &rest[..n], pen);
            rest = &rest[n..];
            if x + n > right {
                self.cursor.x = right as u16;
                if self.modes.autowrap {
                    self.cursor.pending_wrap = true;
                } else if !rest.is_empty() {
                    // Without autowrap the rest overwrites the last column.
                    row.cells_mut(right + 1)[right] = pen.with(last as u32, CellFlags::EMPTY);
                    rest = &[];
                }
            } else {
                self.cursor.x = (x + n) as u16;
            }
            self.mark_cells(y, x, x + n);
            self.images_covered(y, x, x + n);
            if rest.is_empty() {
                self.cluster = Cluster::ascii((x + n - 1) as u16, y, last as char);
                return;
            }
        }
    }

    /// Prints the valid UTF-8 text at the start of `bytes` (see `Perform::print_utf8`).
    pub(super) fn print_utf8(&mut self, bytes: &[u8]) -> usize {
        let fast =
            !(self.modes.insert || self.charsets.active() || self.modes.vt52_address.is_some());
        let mut i = 0;
        while let Some((cp, n)) = decode_utf8(&bytes[i..]) {
            if fast {
                let used = self.print_segment(&bytes[i..], cp);
                if used > 0 {
                    i += used;
                    continue;
                }
            }
            self.print(char::from_u32(cp).unwrap_or(char::REPLACEMENT_CHARACTER));
            i += n;
        }
        i
    }

    /// Decodes and writes characters from the start of `bytes` onto the cursor
    /// row in one pass, joining clusters as it goes, until a character needs
    /// `print`: it does not fit, needs a width change, or a cluster it ends is
    /// not interned yet. `first` is the character at the start of `bytes`,
    /// already decoded. Returns the bytes consumed.
    fn print_segment(&mut self, bytes: &[u8], first: u32) -> usize {
        let props = char_props(first);
        let joins = (props.needs_cluster_check() || self.cluster.after_joiner())
            && self.cluster.joins(
                char::from_u32(first).unwrap_or(char::REPLACEMENT_CHARACTER),
                props,
            );
        if joins || props.width() == 0 {
            return 0;
        }
        self.finish_cluster();
        if self.cursor.pending_wrap {
            self.wrap();
        }
        let right = self.right_edge() as usize;
        let (x0, y) = (self.cursor.x as usize, self.cursor.y);
        if x0 + props.width() as usize > right + 1 {
            return 0;
        }
        let pen = self.pen_cell();
        let Terminal {
            grid,
            graphemes,
            cluster_cache,
            cluster_memo,
            cluster_text,
            ..
        } = self;
        let mut row = grid.row_mut(y);
        row.split_wide(x0);
        let cells = &mut row.tail_from(x0)[..right + 1 - x0];
        let mut x = 0;
        let mut used = 0;
        let mut last = Last::default();
        let mut joining = Joining {
            cluster: Cluster::default(),
            base: (x0, y),
            bytes,
        };
        let mut state = 0u8;
        // A cluster placed from the memo, with the input offset of its base.
        let mut settled: Option<(usize, Cluster)> = None;
        loop {
            let (cp, len, props) = if state == 0 {
                match write_run(cells, bytes, &mut x, &mut used, &mut last, pen) {
                    Run::Check(cp, len, props) => {
                        if let Some(placed) =
                            cluster_memo.get(bytes, last.pos, used + len, props.arms())
                            && place(cells, &mut x, last, pen, placed)
                        {
                            // The character after it never joins it (that is where
                            // its first run ended it), so the next run starts there.
                            used = last.pos + placed.len as usize;
                            let cluster = placed.cluster.stored_at((x0 + last.x) as u16, y);
                            settled = Some((last.pos, cluster));
                            continue;
                        }
                        (cp, len, props)
                    }
                    Run::End => break,
                }
            } else {
                // A cluster is open: the next character joins it or ends it.
                let Some(next) = next_char(&bytes[used..]) else {
                    break;
                };
                next
            };
            // Without join bits only a pending ZWJ could make it join an open cluster.
            let (join, next) = if state == 0 || props.needs_cluster_check() || state & WATCH != 0 {
                joining.join(state, last, cp, props, cluster_text, x < cells.len())
            } else {
                (Join::Place, state)
            };
            match join {
                Join::Consumed => {
                    state = next;
                    used += len;
                }
                Join::Widened => {
                    cells[last.x] = pen.with(joining.cluster.base as u32, CellFlags::WIDE);
                    cells[x] = pen.with(0, CellFlags::WIDE_SPACER);
                    x += 1;
                    state = next;
                    used += len;
                }
                Join::Stop => {
                    state = next;
                    break;
                }
                Join::Place => {
                    if state != 0 {
                        // An open cluster ends here: store it, unless `print` has to.
                        if x + props.width() as usize > cells.len() {
                            break;
                        }
                        if joining.cluster.extended() {
                            if !joining.store(cells, cluster_cache, graphemes, cluster_text) {
                                break;
                            }
                            let placed = Placed {
                                len: (used - last.pos).min(u8::MAX as usize) as u8,
                                id: cells[last.x].content(),
                                wide: joining.cluster.wide(),
                                cluster: joining.cluster,
                            };
                            cluster_memo.put(bytes, last.pos, placed);
                        }
                    }
                    state = 0;
                }
            }
        }
        let written = x;
        row.wrote(x0 + written);
        if written == 0 {
            return 0;
        }
        let end = x0 + written;
        row.clear_orphan_spacer(end);
        self.mark_cells(y, x0, end);
        self.images_covered(y, x0, end);
        if end > right {
            self.cursor.x = right as u16;
            self.cursor.pending_wrap = self.modes.autowrap;
        } else {
            self.cursor.x = end as u16;
        }
        self.cluster = match settled {
            _ if state & OPEN != 0 => joining.cluster,
            Some((pos, cluster)) if pos == last.pos => cluster,
            _ => {
                let (base, props) = last.char(bytes);
                Cluster::start((x0 + last.x) as u16, y, base, props)
            }
        };
        used
    }

    pub(super) fn print(&mut self, c: char) {
        if self.modes.vt52_address.is_some() {
            self.vt52_address(c);
            return;
        }
        let c = if self.charsets.active() {
            self.charsets.map(c)
        } else {
            c
        };
        let props = width::props(c as u32);
        if self.cluster.joins(c, props) {
            self.extend_cluster(c, props);
            return;
        }
        self.finish_cluster();
        if props.width() > 0 {
            self.put_char(c, props);
        }
    }

    /// Wraps to the start of the next line, marking the row soft-wrapped.
    pub(super) fn wrap(&mut self) {
        self.cursor.pending_wrap = false;
        if !self.modes.autowrap {
            return;
        }
        if self.margins.left == 0 && self.right_edge() == self.cols() - 1 {
            self.grid.row_mut(self.cursor.y).set_wrapped(true);
            self.mark_cells(
                self.cursor.y,
                self.cols() as usize - 1,
                self.cols() as usize,
            );
        }
        self.index();
        self.cursor.x = self.margins.left;
        self.fit_cursor();
    }

    pub(super) fn put_char(&mut self, c: char, props: Props) {
        let width = props.width() as u16;
        if self.cursor.pending_wrap {
            self.wrap();
        }
        let mut right = self.right_edge();
        if width == 2 && self.cursor.x == right {
            let left = if self.cursor.x >= self.margins.left {
                self.margins.left
            } else {
                0
            };
            if !self.modes.autowrap || right == left {
                return;
            }
            if right == self.cols() - 1 {
                let x = self.cursor.x as usize;
                let mut row = self.grid.row_mut(self.cursor.y);
                row.split_wide(x);
                row.cells_mut(x + 1)[x] = Cell::new(0, StyleId::DEFAULT, CellFlags::WRAP_SPACER);
                if self.margins.left != 0 {
                    self.mark_cells(self.cursor.y, x, x + 1);
                }
            }
            self.cursor.pending_wrap = true;
            self.wrap();
            right = self.right_edge();
        }
        let style = self.pen_style();
        let flags = self.cursor.pen.flags();
        let blank = if self.modes.insert {
            self.blank()
        } else {
            Cell::BLANK
        };
        let (x, y) = (self.cursor.x as usize, self.cursor.y);
        let w = width as usize;
        let mut row = self.grid.row_mut(y);
        if self.modes.insert {
            row.insert_blanks(x, w, right as usize + 1, blank);
        }
        row.split_wide(x);
        row.split_wide(x + w);
        let cells = row.cells_mut(x + w);
        if width == 1 {
            cells[x] = Cell::new(c as u32, style, flags);
        } else {
            cells[x] = Cell::new(c as u32, style, flags.union(CellFlags::WIDE));
            cells[x + 1] = Cell::new(0, style, flags.union(CellFlags::WIDE_SPACER));
        }
        self.mark_cells(
            y,
            x,
            if self.modes.insert {
                right as usize + 1
            } else {
                x + w
            },
        );
        self.images_covered(y, x, x + w);
        self.cluster = Cluster::start(x as u16, y, c, props);
        if x + w > right as usize {
            self.cursor.x = right;
            self.cursor.pending_wrap = self.modes.autowrap;
        } else {
            self.cursor.x = (x + w) as u16;
        }
    }

    /// REP: prints the last printed character `n` more times.
    pub(super) fn repeat_last(&mut self, n: u16) {
        let c = self.cluster.base;
        if c != '\0' {
            let n = n.min(self.cols().saturating_mul(self.rows()));
            for _ in 0..n {
                self.print(c);
            }
        }
    }
}
