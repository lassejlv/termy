//! Interning tables for side data referenced from cells by id (styles,
//! grapheme clusters, hyperlinks). Unused ids are reclaimed by mark and sweep:
//! the terminal marks every id still referenced and calls [`Interner::sweep`],
//! so writing cells never touches reference counts.

use std::borrow::Borrow;
use std::collections::HashMap;
use std::hash::{BuildHasher, BuildHasherDefault, Hash, Hasher, RandomState};

/// FxHash (multiply-rotate): fast on the short numeric keys of the style table.
/// Not for text: words that differ only in their top bits can collide whatever
/// the multiplier, so output could be crafted to make lookups linear.
#[derive(Clone, Copy, Default)]
pub(crate) struct FxHasher(u64);

impl FxHasher {
    const SEED: u64 = 0xf135_7aea_2e62_a9c5;

    #[inline]
    fn add(&mut self, word: u64) {
        self.0 = self.0.wrapping_add(word).wrapping_mul(Self::SEED);
    }
}

impl Hasher for FxHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let (chunks, rest) = bytes.as_chunks::<8>();
        for chunk in chunks {
            self.add(u64::from_le_bytes(*chunk));
        }
        if !rest.is_empty() {
            let mut word = [0u8; 8];
            word[..rest.len()].copy_from_slice(rest);
            self.add(u64::from_le_bytes(word));
        }
    }

    #[inline]
    fn write_u8(&mut self, i: u8) {
        self.add(i as u64);
    }

    #[inline]
    fn write_u16(&mut self, i: u16) {
        self.add(i as u64);
    }

    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.add(i as u64);
    }

    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.add(i);
    }

    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.add(i as u64);
    }

    #[inline]
    fn finish(&self) -> u64 {
        self.0.rotate_left(26)
    }
}

/// One bit per id.
pub(crate) struct Marks(Vec<u64>);

impl Marks {
    pub fn new(ids: usize) -> Self {
        Marks(vec![0; ids.div_ceil(64)])
    }

    #[inline]
    pub fn set(&mut self, id: usize) {
        if let Some(word) = self.0.get_mut(id / 64) {
            *word |= 1 << (id % 64);
        }
    }

    #[inline]
    pub fn get(&self, id: usize) -> bool {
        self.0
            .get(id / 64)
            .is_some_and(|w| w & (1 << (id % 64)) != 0)
    }
}

/// The hasher of the style table.
pub(crate) type Fx = BuildHasherDefault<FxHasher>;

/// Maps keys to dense ids and back. Keys hash with std's randomly keyed
/// SipHash unless `S` says otherwise: the text interned here comes from
/// program output, and with a fixed or multiplicative hash, crafted output
/// can make every key collide.
pub(crate) struct Interner<K, S = RandomState> {
    items: Vec<K>,
    map: HashMap<K, u32, S>,
    free: Vec<u32>,
    /// Ids below this are permanent (e.g. the default style).
    reserved: usize,
    capacity: usize,
    /// Of `capacity`, the ids only [`Interner::insert_spare`] may take.
    spare: usize,
    /// Live id count at which the owner should collect before inserting.
    collect_at: usize,
    /// Inserts, refused ones included, before the next collection may run, so
    /// a table full of live ids is not scanned for every new key.
    credit: usize,
}

impl<K: Hash + Eq + Clone + crate::snapshot::Wire, S: BuildHasher + Default> crate::snapshot::Wire
    for Interner<K, S>
{
    fn write(&self, w: &mut crate::snapshot::Writer) {
        self.items.write(w);
        self.free.write(w);
        self.reserved.write(w);
        self.capacity.write(w);
        self.spare.write(w);
        self.collect_at.write(w);
        self.credit.write(w);
    }
    fn read(r: &mut crate::snapshot::Reader<'_>) -> Result<Self, crate::SnapshotError> {
        let items = Vec::<K>::read(r)?;
        let free = Vec::<u32>::read(r)?;
        let reserved = usize::read(r)?;
        let capacity = usize::read(r)?;
        let spare = usize::read(r)?;
        let collect_at = usize::read(r)?;
        let credit = usize::read(r)?;
        if capacity > 1 << 24
            || items.len() > capacity
            || reserved > items.len()
            || spare > capacity
        {
            return Err(crate::SnapshotError::Invalid);
        }
        let mut unused = Marks::new(items.len());
        for &id in &free {
            let i = id as usize;
            if i >= items.len() || i < reserved || unused.get(i) {
                return Err(crate::SnapshotError::Invalid);
            }
            unused.set(i);
        }
        let mut map = HashMap::with_hasher(S::default());
        for (i, key) in items.iter().enumerate() {
            if !unused.get(i) {
                map.insert(key.clone(), i as u32);
            }
        }
        Ok(Self {
            items,
            map,
            free,
            reserved,
            capacity,
            spare,
            collect_at,
            credit,
        })
    }
}

impl<K: Hash + Eq + Clone + Default, S: BuildHasher + Default> Interner<K, S> {
    pub fn new(reserved: &[K], capacity: usize) -> Self {
        let mut interner = Interner {
            items: Vec::new(),
            map: HashMap::default(),
            free: Vec::new(),
            reserved: reserved.len(),
            capacity,
            spare: 0,
            collect_at: 1024.min(capacity),
            credit: 0,
        };
        for key in reserved {
            interner.insert(key.clone());
        }
        interner
    }

    /// Keeps the last `spare` ids for [`Interner::insert_spare`].
    pub fn with_spare(mut self, spare: usize) -> Self {
        self.spare = spare;
        self.collect_at = self.collect_at.min(self.capacity - spare);
        self
    }

    #[inline]
    pub fn get(&self, id: u32) -> &K {
        &self.items[id as usize]
    }

    /// Like [`Interner::get`], but `None` for an id past the table, as a stale id can be.
    #[inline]
    pub fn try_get(&self, id: u32) -> Option<&K> {
        self.items.get(id as usize)
    }

    #[inline]
    pub fn lookup<Q>(&self, key: &Q) -> Option<u32>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.map.get(key).copied()
    }

    /// Size of the id space, for sizing [`Marks`].
    pub fn id_bound(&self) -> usize {
        self.items.len()
    }

    /// A display mirror only resolves dense IDs. Never hash peer-supplied keys
    /// or allow them to select a sparse allocation.
    pub fn extend_display(&mut self, values: Vec<K>) {
        self.items.extend(values);
    }

    pub fn live(&self) -> usize {
        self.items.len() - self.free.len()
    }

    /// True when the owner should mark and sweep before the next insert.
    pub fn wants_collect(&self) -> bool {
        self.live() >= self.collect_at && self.credit == 0
    }

    /// Inserts a key that `lookup` did not find. `None` when every id but the
    /// spare ones is in use.
    pub fn insert(&mut self, key: K) -> Option<u32> {
        self.insert_within(key, self.capacity - self.spare)
    }

    /// Like [`Interner::insert`], but may take the spare ids too.
    pub fn insert_spare(&mut self, key: K) -> Option<u32> {
        self.insert_within(key, self.capacity)
    }

    fn insert_within(&mut self, key: K, limit: usize) -> Option<u32> {
        self.credit = self.credit.saturating_sub(1);
        if self.live() >= limit {
            return None;
        }
        let id = match self.free.pop() {
            Some(id) => {
                self.items[id as usize] = key.clone();
                id
            }
            None => {
                self.items.push(key.clone());
                (self.items.len() - 1) as u32
            }
        };
        self.map.insert(key, id);
        Some(id)
    }

    /// Frees every non-reserved id not set in `marks`. The next collection is
    /// due once the live count doubles, and not before `min_collect` inserts.
    pub fn sweep(&mut self, marks: &Marks, min_collect: usize) {
        let end = (self.reserved..self.items.len())
            .rev()
            .find(|&id| marks.get(id))
            .map_or(self.reserved, |id| id + 1);
        for id in end..self.items.len() {
            self.forget(id);
        }
        self.items.truncate(end);
        self.free.clear();
        for id in (self.reserved..end).rev() {
            if !marks.get(id) {
                self.forget(id);
                self.free.push(id as u32);
            }
        }
        self.collect_at = (2 * self.live()).min(self.capacity - self.spare);
        self.credit = min_collect;
    }

    fn forget(&mut self, id: usize) {
        let key = std::mem::take(&mut self.items[id]);
        if self.map.get(&key) == Some(&(id as u32)) {
            self.map.remove(&key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interns_and_reuses_swept_ids() {
        let mut t: Interner<String> = Interner::new(&[String::new()], 8);
        let a = t.insert("a".into()).unwrap();
        let b = t.insert("b".into()).unwrap();
        let c = t.insert("c".into()).unwrap();
        assert_eq!((a, b, c), (1, 2, 3));
        assert_eq!(t.lookup("b"), Some(2));

        let mut marks = Marks::new(t.id_bound());
        marks.set(2);
        t.sweep(&marks, 0);
        assert_eq!(t.lookup("a"), None);
        assert_eq!(t.lookup("c"), None);
        assert_eq!(t.lookup("b"), Some(2));
        assert_eq!(t.live(), 2);
        assert_eq!(t.id_bound(), 3);
        assert_eq!(t.insert("d".into()), Some(1));
        assert_eq!(t.insert("e".into()), Some(3));
        assert_eq!(t.get(3), "e");
    }

    #[test]
    fn full_table_refuses_inserts() {
        let mut t: Interner<u32> = Interner::new(&[0], 3);
        assert!(t.insert(1).is_some());
        assert!(t.insert(2).is_some());
        assert!(t.insert(3).is_none());
        assert!(t.wants_collect());
    }

    #[test]
    fn spare_ids_take_only_spare_inserts() {
        let mut t: Interner<u32> = Interner::new(&[0], 4).with_spare(1);
        assert!(t.insert(1).is_some() && t.insert(2).is_some());
        assert_eq!(t.insert(3), None);
        assert_eq!(t.insert_spare(3), Some(3));
        assert_eq!(t.insert_spare(4), None);
    }

    #[test]
    fn a_full_table_waits_for_credit_before_collecting_again() {
        let mut t: Interner<u32> = Interner::new(&[0], 3);
        t.insert(1);
        t.insert(2);
        let mut marks = Marks::new(t.id_bound());
        (0..3).for_each(|id| marks.set(id));
        t.sweep(&marks, 2);
        assert!(!t.wants_collect());
        assert_eq!(t.insert(3), None);
        assert!(!t.wants_collect());
        assert_eq!(t.insert(4), None);
        assert!(t.wants_collect());
    }
}
