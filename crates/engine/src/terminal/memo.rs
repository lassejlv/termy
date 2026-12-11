//! Memo of grapheme clusters the batched printer resolved, keyed by their raw
//! input bytes, so a repeated cluster is placed without running the join rules
//! or building its text.
//!
//! The key is the cluster's *extent*: its base character, then every following
//! character that has join bits, is a regional indicator, or follows a ZWJ.
//! A character outside the extent cannot join (`Cluster::joins` accepts only
//! those), so the join rules end the cluster inside it, and the result is a
//! function of the extent's bytes alone. Grapheme ids are cleared with the memo
//! when ids are collected.

use super::cluster::Cluster;
use super::print::next_char;
use crate::width::ClusterClass;

/// Longest extent memoized, in bytes.
const KEY_BYTES: usize = 32;
type Key = [u64; KEY_BYTES / 8];

/// How a memoized cluster is placed.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Placed {
    /// Bytes of the extent the cluster takes; the rest starts new clusters.
    pub len: u8,
    /// Grapheme id for the base cell.
    pub id: u32,
    /// The cluster is two cells wide.
    pub wide: bool,
    /// Break state after the cluster, its text already stored.
    pub cluster: Cluster,
}

/// 32 sets of two entries, most recently used first.
#[derive(Clone, Debug)]
pub(super) struct ClusterMemo {
    sets: [[(Key, Placed); 2]; 32],
}

impl Default for ClusterMemo {
    fn default() -> Self {
        ClusterMemo {
            sets: [[([0; KEY_BYTES / 8], Placed::default()); 2]; 32],
        }
    }
}

impl ClusterMemo {
    /// The cluster whose base character starts at `start`, if memoized. The
    /// caller has already decoded the extent up to `from`; `after_zwj` when its
    /// last character there is a ZWJ.
    #[inline]
    pub fn get(
        &mut self,
        bytes: &[u8],
        start: usize,
        from: usize,
        after_zwj: bool,
    ) -> Option<Placed> {
        let key = key(bytes, start, from, after_zwj)?;
        let set = &mut self.sets[slot(&key)];
        if set[0].0 == key {
            return Some(set[0].1);
        }
        if set[1].0 == key {
            set.swap(0, 1);
            return Some(set[0].1);
        }
        None
    }

    /// Records the cluster whose base character starts at `start`.
    pub fn put(&mut self, bytes: &[u8], start: usize, placed: Placed) {
        let Some((_, len, props)) = next_char(&bytes[start..]) else {
            return;
        };
        let after_zwj = props.class() == ClusterClass::Zwj;
        if let Some(key) = key(bytes, start, start + len, after_zwj) {
            let set = &mut self.sets[slot(&key)];
            set[1] = set[0];
            set[0] = (key, placed);
        }
    }
}

fn slot(key: &Key) -> usize {
    let mix = key[0] ^ key[1].rotate_left(16) ^ key[2].rotate_left(32) ^ key[3].rotate_left(48);
    (mix.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 59) as usize
}

/// The extent starting at `start` as a key: its bytes, zero padded. It is
/// known up to `from` (`after_zwj` when the character before `from` is a
/// ZWJ). `None` when it is longer than `KEY_BYTES` or runs to the end of
/// `bytes` (later input could still join it). Inlined so the key stays in
/// registers: returned through memory as words and compared as 16-byte
/// vectors, it stalled on store-to-load forwarding.
#[inline(always)]
fn key(bytes: &[u8], start: usize, from: usize, mut after_zwj: bool) -> Option<Key> {
    let mut end = from;
    loop {
        if end - start > KEY_BYTES {
            return None;
        }
        let Some((_, len, props)) = next_char(&bytes[end..]) else {
            // A control ends the cluster; a cut-off sequence may still complete.
            if bytes.get(end).is_some_and(|&b| b < 0x80) {
                break;
            }
            return None;
        };
        if !(props.needs_cluster_check() || after_zwj) {
            break;
        }
        after_zwj = props.class() == ClusterClass::Zwj;
        end += len;
    }
    let n = end - start;
    // Whole words straight from the input, masked past the extent.
    let read = |words: &[[u8; 8]]| -> Key {
        std::array::from_fn(|i| {
            let word = u64::from_le_bytes(words[i]);
            match n.saturating_sub(i * 8) {
                0 => 0,
                k @ 1..8 => word & ((1 << (8 * k)) - 1),
                _ => word,
            }
        })
    };
    Some(match bytes.get(start..start + KEY_BYTES) {
        Some(input) => read(input.as_chunks::<8>().0),
        None => {
            let mut window = [0; KEY_BYTES];
            window[..n].copy_from_slice(&bytes[start..end]);
            read(window.as_chunks::<8>().0)
        }
    })
}
