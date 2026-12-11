//! Printing: placing characters on the grid and autowrap. Runs of ASCII and of
//! UTF-8 text are written in one pass per row; grapheme cluster rules live in
//! `cluster`.

use super::Terminal;
use super::cluster::{Cluster, ClusterCache, ClusterText, Effect};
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
fn next_char(bytes: &[u8]) -> Option<(u32, usize, Props)> {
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
    let mut checked = true;
    let run = loop {
        let Some((cp, len, props)) = next_char(&bytes[pos..]) else {
            break Run::End;
        };
        if props.needs_cluster_check() && !checked {
            break Run::Check(cp, len, props);
        }
        checked = false;
        let w = props.width() as usize;
        if col + w > cells.len() {
            break Run::End;
        }
        if w == 1 {
            cells[col] = pen.with(cp, CellFlags::EMPTY);
        } else {
            cells[col] = pen.with(cp, CellFlags::WIDE);
            cells[col + 1] = pen.with(0, CellFlags::WIDE_SPACER);
        }
        prev = Last::new(col, cp, props);
        col += w;
        pos += len;
        if col == cells.len() {
            break Run::End;
        }
    };
    (*x, *used, *last) = (col, pos, prev);
    run
}

/// `Joining::cluster` is built and describes the last written character.
const OPEN: u8 = 1;
/// A ZWJ waits for a pictograph, which has no join bits of its own.
const WATCH: u8 = 2;

/// The last character a batched run wrote: column, code point and properties.
#[derive(Clone, Copy)]
struct Last(u64);

impl Last {
    const NONE: Last = Last(0);

    #[inline]
    fn new(x: usize, cp: u32, props: Props) -> Self {
        Last(x as u64 | (cp as u64) << 16 | (props.bits() as u64) << 40)
    }

    fn x(self) -> usize {
        self.0 as u16 as usize
    }

    fn cp(self) -> u32 {
        (self.0 >> 16) as u32 & 0x1f_ffff
    }

    fn props(self) -> Props {
        Props::from_bits((self.0 >> 40) as u8)
    }
}

/// Cluster state of a batched run, kept out of the loop's registers.
struct Joining {
    cluster: Cluster,
    /// Column and row where the run starts.
    base: (usize, u16),
}

impl Joining {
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
            let base = char::from_u32(last.cp()).unwrap_or(char::REPLACEMENT_CHARACTER);
            let (x0, y) = self.base;
            self.cluster = Cluster::start((x0 + last.x()) as u16, y, base, last.props());
        }
        let cluster = &mut self.cluster;
        if !cluster.joins(c, props) {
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
        match cluster.effect(c, props) {
            Effect::Ignore => {}
            Effect::Wide if !cluster.wide() => {
                if !room {
                    return (Join::Stop, OPEN);
                }
                cluster.set_wide(true);
                cluster.append(c, props, text);
                join = Join::Widened;
            }
            Effect::Narrow if cluster.wide() => return (Join::Stop, OPEN),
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

    /// Stores the finished cluster into its cell when its text is already
    /// interned; false leaves that to `print`, which can grow the table.
    #[cold]
    #[inline(never)]
    fn store(
        &self,
        cells: &mut [Cell],
        cache: &mut ClusterCache,
        graphemes: &Interner<String>,
        text: &ClusterText,
    ) -> bool {
        if !self.cluster.extended() {
            return true;
        }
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
        if self.cursor.x <= self.margins.right {
            self.margins.right
        } else {
            self.cols() - 1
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
        let mut rest = bytes;
        let mut last = (0, 0);
        while !rest.is_empty() {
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
            last = (x + n - 1, y);
            if x + n > right {
                self.cursor.x = right as u16;
                if self.modes.autowrap {
                    self.cursor.pending_wrap = true;
                } else if let Some(&b) = rest.last() {
                    // Without autowrap the rest overwrites the last column.
                    row.cells_mut(right + 1)[right] = pen.with(b as u32, CellFlags::EMPTY);
                    last.0 = right;
                    rest = &[];
                }
            } else {
                self.cursor.x = (x + n) as u16;
            }
            self.mark_row(y);
        }
        if let Some(&b) = bytes.last() {
            self.cluster = Cluster::ascii(last.0 as u16, last.1, b as char);
        }
    }

    /// Prints the valid UTF-8 text at the start of `bytes` (see `Perform::print_utf8`).
    pub(super) fn print_utf8(&mut self, bytes: &[u8]) -> usize {
        let fast =
            !(self.modes.insert || self.charsets.active() || self.modes.vt52_address.is_some());
        let mut i = 0;
        while let Some((cp, n)) = decode_utf8(&bytes[i..]) {
            if fast {
                let used = self.print_segment(&bytes[i..]);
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
    /// not interned yet. Returns the bytes consumed.
    fn print_segment(&mut self, bytes: &[u8]) -> usize {
        let Some((first, _)) = decode_utf8(bytes) else {
            return 0;
        };
        let props = char_props(first);
        let c = char::from_u32(first).unwrap_or(char::REPLACEMENT_CHARACTER);
        let joins = (props.needs_cluster_check() || self.cluster.after_joiner())
            && self.cluster.joins(c, props);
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
            cluster_text,
            ..
        } = self;
        let mut row = grid.row_mut(y);
        row.split_wide(x0);
        let cells = &mut row.tail_from(x0)[..right + 1 - x0];
        let mut x = 0;
        let mut used = 0;
        let mut last = Last::NONE;
        let mut joining = Joining {
            cluster: Cluster::default(),
            base: (x0, y),
        };
        let mut state = 0u8;
        loop {
            let (cp, len, props) = if state == 0 {
                match write_run(cells, bytes, &mut x, &mut used, &mut last, pen) {
                    Run::Check(cp, len, props) => (cp, len, props),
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
                    cells[last.x()] = pen.with(last.cp(), CellFlags::WIDE);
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
                    // An open cluster ends here: store it, unless `print` has to.
                    if state != 0
                        && (x + props.width() as usize > cells.len()
                            || !joining.store(cells, cluster_cache, graphemes, cluster_text))
                    {
                        break;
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
        self.mark_row(y);
        if end > right {
            self.cursor.x = right as u16;
            self.cursor.pending_wrap = self.modes.autowrap;
        } else {
            self.cursor.x = end as u16;
        }
        let base = char::from_u32(last.cp()).unwrap_or(char::REPLACEMENT_CHARACTER);
        self.cluster = if state & OPEN != 0 {
            joining.cluster
        } else {
            Cluster::start((x0 + last.x()) as u16, y, base, last.props())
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
        }
        self.index();
        self.cursor.x = self.margins.left;
    }

    fn put_char(&mut self, c: char, props: Props) {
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
        self.mark_row(y);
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
            let n = n.min(self.cols() * self.rows());
            for _ in 0..n {
                self.print(c);
            }
        }
    }
}
