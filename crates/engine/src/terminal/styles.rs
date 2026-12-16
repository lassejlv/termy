//! Interning cell styles, and what happens when their ids run short.
//!
//! Style ids have 18 bits (`MAX_STYLES`, 262 144). Mark and sweep reclaims the
//! ids no cell uses. When a collection still leaves more than three quarters
//! of them live, the oldest half of the primary screen's scrollback is
//! compacted: its RGB colors become the nearest 256-palette colors, so the
//! many truecolor styles only it used merge into a few ids, while the screen
//! and newer scrollback keep their exact colors. Should the ids still run
//! out, a new style takes its own palette reduction, from the last
//! `PALETTE_RESERVE` ids kept for those, and once they too are used, the
//! default style.

use super::{MAX_STYLES, StyleKey, Terminal};

/// Style ids only palette reductions may take.
pub(super) const PALETTE_RESERVE: usize = 1 << 12;
use crate::intern::Marks;
use crate::style::{Style, StyleId};

impl StyleKey {
    fn reduced(self) -> StyleKey {
        let s = self.style;
        StyleKey {
            style: Style {
                fg: s.fg.reduced(),
                bg: s.bg.reduced(),
                underline_color: s.underline_color.reduced(),
                attrs: s.attrs,
            },
            link: self.link,
        }
    }
}

impl Terminal {
    pub(super) fn intern_style(&mut self, key: StyleKey) -> StyleId {
        if key == StyleKey::default() {
            return StyleId::DEFAULT;
        }
        if let Some(id) = self.styles.lookup(&key) {
            return StyleId(id);
        }
        if self.styles.wants_collect() {
            self.collect_garbage();
        }
        match self.styles.insert(key) {
            Some(id) => StyleId(id),
            None => self.fallback_style(key),
        }
    }

    /// The style ids ran out: the palette reduction of `key`, or the default.
    #[cold]
    fn fallback_style(&mut self, key: StyleKey) -> StyleId {
        let reduced = key.reduced();
        let id = self
            .styles
            .lookup(&reduced)
            .or_else(|| self.styles.insert_spare(reduced));
        StyleId(id.unwrap_or(0))
    }

    /// Part of a collection that left most style ids live (see the module docs).
    pub(super) fn compact_styles(&mut self, min_collect: usize) {
        if self.styles.live() <= MAX_STYLES / 4 * 3 {
            return;
        }
        let (primary, other) = if self.alt_active {
            (&mut self.inactive, &self.grid)
        } else {
            (&mut self.grid, &self.inactive)
        };
        let old = primary.history_len() / 2;
        if old == 0 {
            return;
        }
        let styles = &self.styles;
        let bound = styles.id_bound();
        let mut kept = Marks::new(bound);
        primary.for_each_cell_in(old..primary.total_lines(), |c| {
            kept.set(c.style().0 as usize)
        });
        other.for_each_cell(|c| kept.set(c.style().0 as usize));
        if let Some(pen) = self.cursor.pen.id.get() {
            kept.set(pen.style().0 as usize);
        }
        // The keys of the ids only the old half uses, which the sweep frees.
        let mut seen = Marks::new(bound);
        let mut old_keys = Vec::new();
        primary.for_each_cell_in(0..old, |c| {
            let id = c.style().0 as usize;
            if !kept.get(id) && !seen.get(id) {
                seen.set(id);
                old_keys.push((id, *styles.get(id as u32)));
            }
        });
        if old_keys.is_empty() {
            return;
        }
        self.styles.sweep(&kept, min_collect);
        // As many ids were freed as there are reduced keys, so all of them fit.
        let mut new_ids = vec![u32::MAX; bound];
        for (id, key) in old_keys {
            let reduced = key.reduced();
            let new = self
                .styles
                .lookup(&reduced)
                .or_else(|| self.styles.insert_spare(reduced));
            new_ids[id] = new.unwrap_or(0);
        }
        primary.map_cells_in(0..old, |c| {
            if let Some(&new) = new_ids.get(c.style().0 as usize)
                && new != u32::MAX
            {
                c.set_style(StyleId(new));
            }
        });
        self.damage.display_baseline = false;
        if self.display_offset > 0 {
            self.damage.mark_all();
        }
    }
}
