//! The OSC 8 hyperlink table, held to a memory budget.
//!
//! Live links may hold at most `TerminalOptions::link_budget` bytes: URI, id
//! and `ENTRY_OVERHEAD` each (a link's text is stored once, shared by the
//! table's id and key sides). A link that would pass the budget first starts
//! a collection. If the live links still leave no room, the links only the
//! oldest scrollback uses are taken off their cells, oldest first, until at
//! most three quarters of the budget is in use; the cells keep their text and
//! style. A link that still does not fit (the screen alone holds the budget)
//! is dropped, and the next `RETRY_AFTER` such links are dropped without
//! trying again.

use std::sync::Arc;

use super::osc::Hyperlink;
use super::{MAX_SIDE_ENTRIES, StyleKey, Terminal};
use crate::cell::{Cell, CellFlags};
use crate::intern::{Fx, Interner, Marks};
use crate::style::StyleId;

/// `TerminalOptions::link_budget` by default.
pub(super) const DEFAULT_LINK_BUDGET: usize = 16 << 20;
/// Bytes a link costs besides its URI and id: its shared allocation, its table
/// entries and the style entry that carries it (measured at about 250).
const ENTRY_OVERHEAD: usize = 384;
/// Links dropped without trying to make room after an attempt failed.
const RETRY_AFTER: usize = 1024;

pub(super) struct Links {
    table: Interner<Arc<Hyperlink>>,
    /// What the live links cost.
    bytes: usize,
    budget: usize,
    retry_in: usize,
}

fn cost(link: &Hyperlink) -> usize {
    link.uri().len() + link.id().map_or(0, str::len) + ENTRY_OVERHEAD
}

impl Links {
    pub(super) fn save(&self, w: &mut crate::snapshot::Writer) {
        self.table.save(w);
        w.put(&self.retry_in);
    }

    pub(super) fn load(
        &mut self,
        r: &mut crate::snapshot::Reader<'_>,
    ) -> crate::snapshot::Result<()> {
        self.table.load(r)?;
        self.retry_in = r.get()?;
        crate::snapshot::check(self.retry_in <= RETRY_AFTER)?;
        self.bytes = self
            .table
            .entries()
            .filter(|l| !l.uri().is_empty())
            .map(|l| cost(l))
            .sum();
        crate::snapshot::limit(self.bytes <= self.budget)
    }

    pub fn new(budget: usize) -> Self {
        Links {
            table: Interner::new(&[Arc::default()], MAX_SIDE_ENTRIES),
            bytes: 0,
            budget,
            retry_in: 0,
        }
    }

    pub fn budget(&self) -> usize {
        self.budget
    }

    /// The link of `id`; `None` for ids this table never handed out.
    pub fn get(&self, id: u32) -> Option<&Hyperlink> {
        self.table.try_get(id).map(|link| &**link)
    }

    pub fn id_bound(&self) -> usize {
        self.table.id_bound()
    }

    /// Frees the ids not set in `marks` (see `Interner::sweep`).
    pub fn sweep(&mut self, marks: &Marks, min_collect: usize) {
        self.table.sweep(marks, min_collect);
        self.bytes = (1..self.table.id_bound() as u32)
            .filter_map(|id| self.get(id))
            .filter(|link| !link.uri().is_empty())
            .map(cost)
            .sum();
    }

    fn fits(&self, link: &Hyperlink) -> bool {
        self.bytes + cost(link) <= self.budget
    }
}

impl Terminal {
    /// The id of OSC 8 link `key`; 0 (no link) when the budget has no room for it.
    pub(super) fn intern_link(&mut self, key: Hyperlink) -> u32 {
        if let Some(id) = self.links.table.lookup(&key) {
            return id;
        }
        if self.links.table.wants_collect() {
            self.collect_garbage();
        }
        if !self.links.fits(&key) && !self.make_room_for(&key) {
            return 0;
        }
        let bytes = cost(&key);
        let id = self.links.table.insert(Arc::new(key));
        if id.is_some() {
            self.links.bytes += bytes;
        }
        id.unwrap_or(0)
    }

    #[cold]
    #[inline(never)]
    fn make_room_for(&mut self, key: &Hyperlink) -> bool {
        if self.links.retry_in > 0 {
            self.links.retry_in -= 1;
            return false;
        }
        self.collect_garbage();
        if !self.links.fits(key) {
            self.strip_old_links(self.links.budget / 4 * 3);
            self.collect_garbage();
        }
        let fits = self.links.fits(key);
        if !fits {
            self.links.retry_in = RETRY_AFTER;
        }
        fits
    }

    /// Takes the links only the oldest scrollback uses off their cells, oldest
    /// first, until the others cost at most `target` bytes. The next collection
    /// frees them.
    fn strip_old_links(&mut self, target: usize) {
        const KEEP: u32 = u32::MAX;
        let (primary, other) = if self.alt_active {
            (&mut self.inactive, &self.grid)
        } else {
            (&mut self.grid, &self.inactive)
        };
        let styles = &mut self.styles;
        let link_of = |styles: &Interner<StyleKey, Fx>, cell: &Cell| {
            cell.flags()
                .contains(CellFlags::HYPERLINK)
                .then(|| styles.try_get(cell.style().0).map_or(0, |key| key.link))
        };
        // The newest scrollback line (plus one) each link is on; KEEP for links
        // on the screens or the pens, 0 for links on no cell.
        let history = primary.history_len();
        let mut newest = vec![0u32; self.links.id_bound()];
        let mut keep = |link: u32| {
            if let Some(n) = newest.get_mut(link as usize) {
                *n = KEEP;
            }
        };
        keep(self.cursor.pen.link);
        self.saved.iter().for_each(|saved| keep(saved.pen.link));
        primary.for_each_cell_in(history..primary.total_lines(), |c| {
            if let Some(link) = link_of(styles, c) {
                keep(link);
            }
        });
        other.for_each_cell(|c| {
            if let Some(link) = link_of(styles, c) {
                keep(link);
            }
        });
        for line in 0..history {
            primary.for_each_cell_in(line..line + 1, |c| {
                if let Some(n) = link_of(styles, c).and_then(|link| newest.get_mut(link as usize))
                    && *n != KEEP
                {
                    *n = line as u32 + 1;
                }
            });
        }
        let mut old: Vec<(u32, u32)> = (1..newest.len() as u32)
            .filter(|&id| newest[id as usize] != 0 && newest[id as usize] != KEEP)
            .map(|id| (newest[id as usize], id))
            .collect();
        old.sort_unstable();
        let mut strip = Marks::new(newest.len());
        let (mut bytes, mut through) = (self.links.bytes, 0);
        for (line, id) in old {
            if bytes <= target {
                break;
            }
            bytes -= self.links.get(id).map_or(0, cost);
            strip.set(id as usize);
            through = line as usize;
        }
        // The same style without its link, per style id.
        let mut unlinked = vec![u32::MAX; styles.id_bound()];
        primary.map_cells_in(0..through, |cell| {
            if !link_of(styles, cell).is_some_and(|link| strip.get(link as usize)) {
                return;
            }
            let style = cell.style().0;
            if unlinked[style as usize] == u32::MAX {
                let plain = StyleKey {
                    link: 0,
                    ..*styles.get(style)
                };
                unlinked[style as usize] = if plain == StyleKey::default() {
                    0
                } else {
                    styles
                        .lookup(&plain)
                        .or_else(|| styles.insert_spare(plain))
                        .unwrap_or(0)
                };
            }
            cell.set_style(StyleId(unlinked[style as usize]));
            cell.set_flags(cell.flags().without(CellFlags::HYPERLINK));
        });
        if self.display_offset > 0 {
            self.damage.mark_all();
        }
    }
}
