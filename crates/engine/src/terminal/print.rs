//! Printing: placing characters on the grid, autowrap and grapheme clustering.
//!
//! Clustering follows UAX #29 for extending characters, ZWJ emoji sequences
//! and regional indicator pairs, without the Prepend and Hangul syllable rules;
//! instead any other zero-width character joins the cluster before it, as in
//! xterm, which also composes conjoining jamo. A cluster occupies the width
//! of its first character, except that VS16 and emoji modifiers widen it and VS15
//! narrows it, as in Ghostty and kitty.

use super::Terminal;
use crate::cell::{Cell, CellFlags};
use crate::style::StyleId;
use crate::width::{self, ClusterClass, Props};

/// Longest cluster kept, in UTF-8 bytes; further combining marks are dropped.
const MAX_CLUSTER_BYTES: usize = 64;
const VS15: char = '\u{fe0e}';
const VS16: char = '\u{fe0f}';

/// Where the last printed cluster sits and the break state after it.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Cluster {
    active: bool,
    x: u16,
    y: u16,
    /// Last code point of the cluster.
    prev: char,
    /// The cluster is a single regional indicator waiting for its pair.
    ri_open: bool,
    emoji: EmojiState,
}

/// Progress through `ExtPict Extend* ZWJ` (UAX #29 rule GB11).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum EmojiState {
    #[default]
    None,
    Pictographic,
    Joiner,
}

impl Cluster {
    fn start(x: u16, y: u16, c: char, class: ClusterClass) -> Self {
        let mut cluster = Cluster {
            active: true,
            x,
            y,
            prev: c,
            ..Cluster::default()
        };
        cluster.advance(c, class);
        cluster
    }

    fn joins(&self, class: ClusterClass) -> bool {
        self.active
            && match class {
                ClusterClass::Extend
                | ClusterClass::Zwj
                | ClusterClass::SpacingMark
                | ClusterClass::EmojiModifier => true,
                ClusterClass::Pictographic => self.emoji == EmojiState::Joiner,
                ClusterClass::RegionalIndicator => self.ri_open,
                ClusterClass::Other => false,
            }
    }

    fn advance(&mut self, c: char, class: ClusterClass) {
        self.prev = c;
        self.ri_open = class == ClusterClass::RegionalIndicator && !self.ri_open;
        self.emoji = match (class, self.emoji) {
            (ClusterClass::Pictographic, _) => EmojiState::Pictographic,
            (ClusterClass::Extend | ClusterClass::EmojiModifier, EmojiState::Pictographic) => {
                EmojiState::Pictographic
            }
            (ClusterClass::Zwj, EmojiState::Pictographic) => EmojiState::Joiner,
            _ => EmojiState::None,
        };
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
        let style = self.pen_style();
        let flags = self.cursor.pen.flags();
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
            let cells = &mut row.cells_mut(x + n)[x..];
            for (cell, &b) in cells.iter_mut().zip(&rest[..n]) {
                *cell = Cell::new(b as u32, style, flags);
            }
            rest = &rest[n..];
            last = (x + n - 1, y);
            if x + n > right {
                self.cursor.x = right as u16;
                if self.modes.autowrap {
                    self.cursor.pending_wrap = true;
                } else if let Some(&b) = rest.last() {
                    // Without autowrap the rest overwrites the last column.
                    row.cells_mut(right + 1)[right] = Cell::new(b as u32, style, flags);
                    last.0 = right;
                    rest = &[];
                }
            } else {
                self.cursor.x = (x + n) as u16;
            }
            self.mark_row(y);
        }
        if let Some(&b) = bytes.last() {
            self.cluster = Cluster::start(last.0 as u16, last.1, b as char, ClusterClass::Other);
            self.last_char = Some(b as char);
        }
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
        if self.cluster.joins(props.class()) || (props.width() == 0 && self.cluster.active) {
            self.extend_cluster(c, props);
            return;
        }
        match props.width() {
            0 => {}
            w => {
                self.put_char(c, w as u16, props.class());
                self.last_char = Some(c);
            }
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

    fn put_char(&mut self, c: char, width: u16, class: ClusterClass) {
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
        self.cluster = Cluster::start(x as u16, y, c, class);
        if x + w > right as usize {
            self.cursor.x = right;
            self.cursor.pending_wrap = self.modes.autowrap;
        } else {
            self.cursor.x = (x + w) as u16;
        }
    }

    /// Appends `c` to the cluster printed last.
    fn extend_cluster(&mut self, c: char, props: Props) {
        let (x, y) = (self.cluster.x as usize, self.cluster.y);
        let widen = match c {
            VS15 | VS16 => {
                if !width::props(self.cluster.prev as u32).emoji_vs_base() {
                    return;
                }
                Some(c == VS16)
            }
            _ if props.class() == ClusterClass::EmojiModifier => Some(true),
            _ => None,
        };
        self.cluster.advance(c, props.class());

        let base = self.grid.row(y).cell(x as u16);
        self.scratch.clear();
        if base.flags.contains(CellFlags::GRAPHEME) {
            self.scratch.push_str(self.graphemes.get(base.content));
        } else {
            self.scratch.push(base.char().unwrap_or(' '));
        }
        if self.scratch.len() + c.len_utf8() <= MAX_CLUSTER_BYTES {
            self.scratch.push(c);
            let id = self.intern_grapheme();
            let mut row = self.grid.row_mut(y);
            let cell = &mut row.cells_mut(x + 1)[x];
            cell.content = id;
            cell.flags = cell.flags.union(CellFlags::GRAPHEME);
        }
        match widen {
            Some(true) if !base.flags.contains(CellFlags::WIDE) => self.widen_cluster(x),
            Some(false) if base.flags.contains(CellFlags::WIDE) => self.narrow_cluster(x),
            _ => {}
        }
        self.mark_row(y);
    }

    fn intern_grapheme(&mut self) -> u32 {
        if let Some(id) = self.graphemes.lookup(self.scratch.as_str()) {
            return id;
        }
        if self.graphemes.wants_collect() {
            self.collect_garbage();
        }
        let s = self.scratch.clone();
        self.graphemes.insert(s).unwrap_or(0)
    }

    /// Makes the narrow cluster at `x` on the cursor row two cells wide, if it fits.
    fn widen_cluster(&mut self, x: usize) {
        let right = self.right_edge() as usize;
        if x + 1 > right {
            return;
        }
        let y = self.cluster.y;
        let mut row = self.grid.row_mut(y);
        row.split_wide(x + 2);
        let cells = row.cells_mut(x + 2);
        cells[x].flags = cells[x].flags.union(CellFlags::WIDE);
        cells[x + 1] = Cell::new(
            0,
            cells[x].style,
            cells[x]
                .flags
                .without(CellFlags::WIDE)
                .without(CellFlags::GRAPHEME)
                .union(CellFlags::WIDE_SPACER),
        );
        if !self.cursor.pending_wrap && self.cursor.x as usize == x + 1 {
            if x + 2 > right {
                self.cursor.x = right as u16;
                self.cursor.pending_wrap = self.modes.autowrap;
            } else {
                self.cursor.x = (x + 2) as u16;
            }
        }
    }

    /// Makes the wide cluster at `x` one cell wide.
    fn narrow_cluster(&mut self, x: usize) {
        let y = self.cluster.y;
        let mut row = self.grid.row_mut(y);
        let cells = row.cells_mut(x + 2);
        cells[x].flags = cells[x].flags.without(CellFlags::WIDE);
        cells[x + 1] = Cell::new(0, cells[x + 1].style, CellFlags::EMPTY);
        if self.cursor.pending_wrap && self.cursor.x as usize == x + 1 {
            self.cursor.pending_wrap = false;
        } else if self.cursor.x as usize == x + 2 {
            self.cursor.x = (x + 1) as u16;
        }
    }

    /// REP: prints the last printed character `n` more times.
    pub(super) fn repeat_last(&mut self, n: u16) {
        if let Some(c) = self.last_char {
            let n = n.min(self.cols() * self.rows());
            for _ in 0..n {
                self.print(c);
            }
        }
    }
}
