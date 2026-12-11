//! Grapheme clusters: when a code point joins the cluster before it, what that
//! does to its width, and storing finished clusters in the grapheme table.
//!
//! Clusters are extended grapheme clusters (UAX #29, `width::Segmenter`),
//! placed as in kitty's text-sizing algorithm: a zero-width code point that
//! starts a cluster of its own joins the cluster before it anyway (or is
//! dropped when there is none), since it has no cell. A cluster occupies the
//! width of its first character, except that VS16, emoji modifiers and the
//! Thai and Lao SARA AM widen it and VS15 narrows it.

use super::Terminal;
use crate::cell::{Cell, CellFlags};
use crate::intern::Interner;
use crate::width::{self, Props, Segmenter};

/// Longest cluster kept, in UTF-8 bytes; further combining marks are dropped.
pub(super) const MAX_CLUSTER_BYTES: usize = 64;
const VS15: char = '\u{fe0e}';
const VS16: char = '\u{fe0f}';
const EMOJI_MODIFIERS: std::ops::RangeInclusive<char> = '\u{1f3fb}'..='\u{1f3ff}';
const THAI_SARA_AM: char = '\u{e33}';
const LAO_SARA_AM: char = '\u{eb3}';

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
    /// The break state (`Segmenter::bits`) in the low half, the bits below
    /// in the high half, so one store ends a cluster and one test tells
    /// ASCII printing it can skip the cluster.
    state: u32,
}

/// `Cluster::state` bits.
const ACTIVE: u32 = 1 << 16;
/// Occupies two cells.
const WIDE: u32 = 1 << 17;
/// Code points were joined; the cluster text is in `Terminal::cluster_text`.
const EXTENDED: u32 = 1 << 18;
const SEGMENTER: u32 = 0xffff;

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
        Cluster {
            x,
            y,
            base: c,
            prev: c,
            state: ACTIVE | wide | Segmenter::start(c, props).bits() as u32,
        }
    }

    /// This cluster placed at `x`, `y`, its text already stored in its cell.
    pub fn stored_at(self, x: u16, y: u16) -> Self {
        Cluster {
            x,
            y,
            state: self.state & !EXTENDED,
            ..self
        }
    }

    /// A cluster starting with printable ASCII `c`.
    #[inline]
    pub fn ascii(x: u16, y: u16, c: char) -> Self {
        Cluster {
            x,
            y,
            base: c,
            prev: c,
            state: ACTIVE | Segmenter::ASCII.bits() as u32,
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

    fn segmenter(&self) -> Segmenter {
        Segmenter::from_bits(self.state as u16)
    }

    fn advance(&mut self, c: char, props: Props) {
        let mut seg = self.segmenter();
        seg.advance(c, props);
        self.state = self.state & !SEGMENTER | seg.bits() as u32;
    }

    fn set(&mut self, bit: u32, on: bool) {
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

    /// `c` continues this cluster: no boundary falls before it, or it has
    /// no width of its own.
    #[inline]
    pub fn joins(&self, c: char, props: Props) -> bool {
        self.active()
            && (!self.segmenter().boundary(c, props) || props.width() == 0 && !c.is_control())
    }

    /// A code point without join bits may continue the cluster.
    #[inline]
    pub fn sticky(&self) -> bool {
        self.segmenter().sticky()
    }

    /// The cluster ends in a Prepend, which even ASCII continues.
    #[inline]
    pub fn after_prepend(&self) -> bool {
        self.state & Segmenter::AFTER_PREPEND as u32 != 0
    }

    /// Its text is not stored yet, or it ends in a Prepend: ASCII printed
    /// next must look at it first.
    #[inline]
    pub fn unsettled(&self) -> bool {
        self.state & (EXTENDED | Segmenter::AFTER_PREPEND as u32) != 0
    }

    /// Width change from appending `c` (which `joins` accepted).
    pub fn effect(&self, c: char) -> Effect {
        match c {
            VS15 | VS16 if !width::emoji_vs_base(self.prev) => Effect::Ignore,
            VS16 | THAI_SARA_AM | LAO_SARA_AM => Effect::Wide,
            VS15 => Effect::Narrow,
            _ if EMOJI_MODIFIERS.contains(&c) => Effect::Wide,
            _ => Effect::Keep,
        }
    }

    /// Passes over `c`, which `effect` said to drop, keeping the break state.
    pub fn skip(&mut self, c: char, props: Props) {
        self.advance(c, props);
    }

    /// Appends `c` to the cluster text and advances the break state.
    #[inline]
    pub fn append(&mut self, c: char, props: Props, text: &mut ClusterText) {
        if !self.extended() {
            text.clear();
            text.push(self.base);
            self.state |= EXTENDED;
        }
        text.push(c);
        self.prev = c;
        self.advance(c, props);
    }
}

/// Bytes of a cluster text that serve as its own cache key.
const KEY_BYTES: usize = 32;
type Key = [u64; KEY_BYTES / 8];

/// Text of the cluster being joined: UTF-8 packed little-endian into words,
/// so a short text compares as four words. Bytes past the end are zero in the
/// last word and stale in the words after it.
#[derive(Clone, Debug, Default)]
pub(super) struct ClusterText {
    words: [u64; MAX_CLUSTER_BYTES / 8],
    len: u8,
}

impl ClusterText {
    fn clear(&mut self) {
        self.len = 0;
    }

    /// Appends `c` unless the text is full.
    fn push(&mut self, c: char) {
        let (len, n) = (self.len as usize, c.len_utf8());
        if len + n > MAX_CLUSTER_BYTES {
            return;
        }
        // Encoded in registers: byte stores read back as a word would stall.
        let cp = c as u64;
        let value = match n {
            1 => cp,
            2 => 0x80c0 | cp >> 6 | (cp & 0x3f) << 8,
            3 => 0x80_80e0 | cp >> 12 | (cp >> 6 & 0x3f) << 8 | (cp & 0x3f) << 16,
            _ => {
                0x8080_80f0
                    | cp >> 18
                    | (cp >> 12 & 0x3f) << 8
                    | (cp >> 6 & 0x3f) << 16
                    | (cp & 0x3f) << 24
            }
        };
        let (i, shift) = (len / 8, len % 8 * 8);
        self.words[i] = self.words[i] & ((1 << shift) - 1) | value << shift;
        if shift + n * 8 > 64 {
            self.words[i + 1] = value >> (64 - shift);
        }
        self.len += n as u8;
    }

    /// Calls `f` with the text as a string.
    pub fn with_str<R>(&self, f: impl FnOnce(&str) -> R) -> R {
        let mut bytes = [0; MAX_CLUSTER_BYTES];
        for (chunk, word) in bytes.as_chunks_mut::<8>().0.iter_mut().zip(self.words) {
            *chunk = word.to_le_bytes();
        }
        f(std::str::from_utf8(&bytes[..self.len as usize]).unwrap_or_default())
    }

    /// The text itself as a cache key, when it is short enough.
    fn key(&self) -> Option<Key> {
        let len = self.len as usize;
        (len <= KEY_BYTES)
            .then(|| std::array::from_fn(|i| if i * 8 < len { self.words[i] } else { 0 }))
    }
}

/// Grapheme ids of recently interned clusters of up to `KEY_BYTES`, keyed by
/// the text itself in 32 sets of two, most recently used first, so repeated
/// clusters skip the hash table. Cleared when ids are collected.
#[derive(Clone, Debug)]
pub(super) struct ClusterCache {
    sets: [[(Key, u32); 2]; 32],
}

impl Default for ClusterCache {
    fn default() -> Self {
        ClusterCache {
            sets: [[([0; KEY_BYTES / 8], 0); 2]; 32],
        }
    }
}

impl ClusterCache {
    /// The id of an already interned cluster, through the cache.
    pub fn lookup(&mut self, graphemes: &Interner<String>, text: &ClusterText) -> Option<u32> {
        let Some(key) = text.key() else {
            return text.with_str(|s| graphemes.lookup(s));
        };
        let mix = key[0] ^ key[1].rotate_left(16) ^ key[2].rotate_left(32) ^ key[3].rotate_left(48);
        let set = &mut self.sets[(mix.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 59) as usize];
        if set[0].0 == key {
            return Some(set[0].1);
        }
        if set[1].0 != key {
            set[1] = (key, text.with_str(|s| graphemes.lookup(s))?);
        }
        set.swap(0, 1);
        Some(set[0].1)
    }
}

impl Terminal {
    /// Appends `c` (which `Cluster::joins` accepted) to the cluster printed last.
    /// The cell gets the cluster's grapheme id when the cluster ends or the feed does.
    pub(super) fn extend_cluster(&mut self, c: char, props: Props) {
        let effect = self.cluster.effect(c);
        if effect == Effect::Ignore {
            self.cluster.skip(c, props);
            return;
        }
        self.cluster.append(c, props, &mut self.cluster_text);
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

    /// Grapheme id of the cluster in `cluster_text`.
    fn intern_grapheme(&mut self) -> u32 {
        if let Some(id) = self
            .cluster_cache
            .lookup(&self.graphemes, &self.cluster_text)
        {
            return id;
        }
        if self.graphemes.wants_collect() {
            self.collect_garbage();
        }
        let s = self.cluster_text.with_str(str::to_owned);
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
