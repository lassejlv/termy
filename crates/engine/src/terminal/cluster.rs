//! Grapheme clusters: when a code point joins the cluster before it, what that
//! does to its width, and storing finished clusters in the grapheme table.
//!
//! Clustering follows UAX #29 for extending characters, ZWJ emoji sequences
//! and regional indicator pairs, without the Prepend and Hangul syllable rules;
//! instead any other zero-width character joins the cluster before it, as in
//! xterm, which also composes conjoining jamo. A cluster occupies the width
//! of its first character, except that VS16 and emoji modifiers widen it and VS15
//! narrows it, as in Ghostty and kitty.

use super::Terminal;
use crate::cell::{Cell, CellFlags};
use crate::intern::{FxHasher, Interner};
use crate::width::{self, ClusterClass, Props};

/// Longest cluster kept, in UTF-8 bytes; further combining marks are dropped.
pub(super) const MAX_CLUSTER_BYTES: usize = 64;
const VS15: char = '\u{fe0e}';
const VS16: char = '\u{fe0f}';

/// Where the last printed cluster sits and the break state after it: 16
/// bytes, written in full after every printed run.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Cluster {
    pub x: u16,
    pub y: u16,
    /// First code point of the cluster.
    pub base: char,
    /// Last code point of the cluster.
    pub prev: char,
    state: u8,
}

/// `Cluster::state` bits.
const ACTIVE: u8 = 1;
/// Occupies two cells.
const WIDE: u8 = 1 << 1;
/// Code points were joined; the cluster text is in `Terminal::scratch`.
const EXTENDED: u8 = 1 << 2;
/// The cluster is a single regional indicator waiting for its pair.
const RI_OPEN: u8 = 1 << 3;
/// Progress through `ExtPict Extend* ZWJ` (UAX #29 rule GB11): a pictograph...
const PICTOGRAPH: u8 = 1 << 4;
/// ...followed by ZWJ.
const JOINER: u8 = 1 << 5;

/// What appending a code point does to a cluster's width.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Effect {
    /// A variation selector after a code point without variations: dropped.
    Ignore,
    Keep,
    Wide,
    Narrow,
}

impl Cluster {
    /// A cluster starting with `c` at `x`, `y`.
    #[inline]
    pub fn start(x: u16, y: u16, c: char, props: Props) -> Self {
        let wide = if props.width() == 2 { WIDE } else { 0 };
        let mut cluster = Cluster {
            x,
            y,
            base: c,
            prev: c,
            state: ACTIVE | wide,
        };
        cluster.advance(c, props.class());
        cluster
    }

    /// A cluster starting with printable ASCII `c`, which only GB9 rules extend.
    #[inline]
    pub fn ascii(x: u16, y: u16, c: char) -> Self {
        Cluster {
            x,
            y,
            base: c,
            prev: c,
            state: ACTIVE,
        }
    }

    #[inline]
    pub fn active(&self) -> bool {
        self.state & ACTIVE != 0
    }

    #[inline]
    pub fn wide(&self) -> bool {
        self.state & WIDE != 0
    }

    #[inline]
    pub fn extended(&self) -> bool {
        self.state & EXTENDED != 0
    }

    fn set(&mut self, bit: u8, on: bool) {
        self.state = if on {
            self.state | bit
        } else {
            self.state & !bit
        };
    }

    pub fn set_wide(&mut self, wide: bool) {
        self.set(WIDE, wide);
    }

    /// Ends the cluster (anything but printing happened); `base` stays for REP.
    #[inline]
    pub fn end(&mut self) {
        self.state = 0;
    }

    /// `c` continues this cluster.
    #[inline]
    pub fn joins(&self, c: char, props: Props) -> bool {
        if !self.active() {
            return false;
        }
        match props.class() {
            ClusterClass::Extend
            | ClusterClass::Zwj
            | ClusterClass::SpacingMark
            | ClusterClass::EmojiModifier => true,
            ClusterClass::Pictographic => self.after_joiner(),
            ClusterClass::RegionalIndicator => self.state & RI_OPEN != 0,
            ClusterClass::Other => props.width() == 0 && !c.is_control(),
        }
    }

    /// Only a pending ZWJ lets a code point without the join bits continue the cluster.
    #[inline]
    pub fn after_joiner(&self) -> bool {
        self.state & JOINER != 0
    }

    /// Width change from appending `c` (which `joins` accepted).
    pub fn effect(&self, c: char, props: Props) -> Effect {
        match c {
            VS15 | VS16 if !width::props(self.prev as u32).emoji_vs_base() => Effect::Ignore,
            VS16 => Effect::Wide,
            VS15 => Effect::Narrow,
            _ if props.class() == ClusterClass::EmojiModifier => Effect::Wide,
            _ => Effect::Keep,
        }
    }

    /// Appends `c` to the cluster text in `scratch` and advances the break state.
    #[inline]
    pub fn append(&mut self, c: char, props: Props, scratch: &mut String) {
        if !self.extended() {
            scratch.clear();
            scratch.push(self.base);
            self.state |= EXTENDED;
        }
        if scratch.len() + c.len_utf8() <= MAX_CLUSTER_BYTES {
            scratch.push(c);
        }
        self.advance(c, props.class());
    }

    fn advance(&mut self, c: char, class: ClusterClass) {
        self.prev = c;
        let ri_open = class == ClusterClass::RegionalIndicator && self.state & RI_OPEN == 0;
        let emoji = match class {
            ClusterClass::Pictographic => PICTOGRAPH,
            ClusterClass::Extend | ClusterClass::EmojiModifier => self.state & PICTOGRAPH,
            ClusterClass::Zwj if self.state & PICTOGRAPH != 0 => JOINER,
            _ => 0,
        };
        self.state =
            (self.state & (ACTIVE | WIDE | EXTENDED)) | emoji | if ri_open { RI_OPEN } else { 0 };
    }
}

/// Grapheme ids of recently interned clusters, in 64 slots picked by a hash of
/// the cluster text, so repeated clusters skip the hash table. A hit is checked
/// against the interned text. Cleared when ids are collected.
#[derive(Clone, Debug)]
pub(super) struct ClusterCache {
    slots: [(u64, u32); 64],
}

impl Default for ClusterCache {
    fn default() -> Self {
        ClusterCache {
            slots: [(0, 0); 64],
        }
    }
}

impl ClusterCache {
    fn hash(cluster: &str) -> u64 {
        use std::hash::Hasher;
        let mut h = FxHasher::default();
        h.write(cluster.as_bytes());
        h.finish() | 1
    }

    /// The id of an already interned cluster, through the cache.
    pub fn lookup(&mut self, graphemes: &Interner<String>, cluster: &str) -> Option<u32> {
        let hash = Self::hash(cluster);
        let slot = (hash >> 58) as usize;
        let (h, id) = self.slots[slot];
        if h == hash && graphemes.try_get(id).is_some_and(|s| s == cluster) {
            return Some(id);
        }
        let id = graphemes.lookup(cluster)?;
        self.slots[slot] = (hash, id);
        Some(id)
    }
}

impl Terminal {
    /// Appends `c` (which `Cluster::joins` accepted) to the cluster printed last.
    /// The cell gets the cluster's grapheme id when the cluster ends or the feed does.
    pub(super) fn extend_cluster(&mut self, c: char, props: Props) {
        let effect = self.cluster.effect(c, props);
        if effect == Effect::Ignore {
            return;
        }
        self.cluster.append(c, props, &mut self.scratch);
        let x = self.cluster.x as usize;
        match effect {
            Effect::Wide if !self.cluster.wide() => self.widen_cluster(x),
            Effect::Narrow if self.cluster.wide() => self.narrow_cluster(x),
            _ => {}
        }
    }

    /// Stores the cluster printed last into its cell. It stays open, so input
    /// fed later can still extend it.
    pub(super) fn flush_cluster(&mut self) {
        if self.cluster.extended() {
            let id = self.intern_grapheme();
            let (x, y) = (self.cluster.x as usize, self.cluster.y);
            let mut row = self.grid.row_mut(y);
            let cell = &mut row.cells_mut(x + 1)[x];
            cell.set_content(id);
            cell.set_flags(cell.flags().union(CellFlags::GRAPHEME));
            self.mark_row(y);
        }
    }

    /// Stores and ends the cluster printed last. Runs before anything but
    /// printing touches the grid.
    #[inline]
    pub(super) fn finish_cluster(&mut self) {
        if self.cluster.extended() {
            self.flush_cluster();
        }
        self.cluster.end();
    }

    /// Grapheme id of the cluster in `scratch`.
    fn intern_grapheme(&mut self) -> u32 {
        if let Some(id) = self.cluster_cache.lookup(&self.graphemes, &self.scratch) {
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
        self.cluster.set_wide(true);
        let y = self.cluster.y;
        let mut row = self.grid.row_mut(y);
        row.split_wide(x + 2);
        let cells = row.cells_mut(x + 2);
        cells[x].set_flags(cells[x].flags().union(CellFlags::WIDE));
        let spacer = cells[x]
            .flags()
            .without(CellFlags::WIDE)
            .without(CellFlags::GRAPHEME)
            .union(CellFlags::WIDE_SPACER);
        cells[x + 1] = Cell::new(0, cells[x].style(), spacer);
        self.mark_row(y);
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
        self.cluster.set_wide(false);
        let y = self.cluster.y;
        let mut row = self.grid.row_mut(y);
        let cells = row.cells_mut(x + 2);
        cells[x].set_flags(cells[x].flags().without(CellFlags::WIDE));
        cells[x + 1] = Cell::new(0, cells[x + 1].style(), CellFlags::EMPTY);
        self.mark_row(y);
        if self.cursor.pending_wrap && self.cursor.x as usize == x + 1 {
            self.cursor.pending_wrap = false;
        } else if self.cursor.x as usize == x + 2 {
            self.cursor.x = (x + 1) as u16;
        }
    }
}
