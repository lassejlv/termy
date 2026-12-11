//! Mark and sweep for the side tables cells point into (styles, grapheme
//! clusters, hyperlinks). Runs when a table reaches its collection threshold,
//! never on the print path otherwise.

use super::Terminal;
use super::cluster::ClusterCache;
use super::memo::ClusterMemo;
use super::sgr::SgrCache;
use crate::cell::CellFlags;
use crate::intern::Marks;

impl Terminal {
    pub(super) fn collect_garbage(&mut self) {
        let mut styles = Marks::new(self.styles.id_bound());
        let mut graphemes = Marks::new(self.graphemes.id_bound());
        let mut cells = 0;
        for grid in [&self.grid, &self.inactive] {
            grid.for_each_cell(|cell| {
                styles.set(cell.style().0 as usize);
                if cell.flags().contains(CellFlags::GRAPHEME) {
                    graphemes.set(cell.content() as usize);
                }
            });
            cells += grid.total_lines() * grid.cols() as usize;
        }
        if let Some(id) = self.cursor.pen.id.get().map(|c| c.style()) {
            styles.set(id.0 as usize);
        }

        let mut links = Marks::new(self.links.id_bound());
        links.set(self.cursor.pen.link as usize);
        for saved in &self.saved {
            links.set(saved.pen.link as usize);
        }
        for id in 0..self.styles.id_bound() {
            if styles.get(id) {
                links.set(self.styles.get(id as u32).link as usize);
            }
        }

        // Scanning costs O(cells), so collections stay at least cells/64 inserts apart.
        let min = (cells / 64).max(1024);
        self.styles.sweep(&styles, min);
        self.compact_styles(min);
        self.sgr_cache = SgrCache::default();
        self.graphemes.sweep(&graphemes, min);
        self.cluster_cache = ClusterCache::default();
        self.cluster_memo = ClusterMemo::default();
        self.links.sweep(&links, min);
    }
}
