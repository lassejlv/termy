//! Stable field order for terminal checkpoints. Transient output and caches are rebuilt.
use super::Terminal;
use super::geometry::history_limit;

checkpoint!(Terminal {
    parser, grid, inactive, history_lines, history_bytes,
    parked, alt_active, cursor, saved, modes,
    margins, tabs, charsets, styles, graphemes,
    links, palette, default_palette, cursor_shape, cursor_blink,
    default_cursor_shape, default_cursor_blink, title, title_stack, icon,
    window, badge, tab_color, contexts, pointer_mode,
    bell_volume, margin_bell_volume, assigned_colors, saved_modes, sgr_stack,
    regis, regis_reports, regis_image, sync, utf8,
    udk, kitty_clipboard, highlight, locator, font,
    user_vars, session_status, security, cell_pixels, kitty,
    status, progress, notifications, color_stack, color_scheme,
    pointer_shapes, prompt, display_offset, double_rows, cluster,
    dcs, graphics, cluster_text, selection, clipboard,
    clipboard_pending, cwd, bidi, content_generation,
} skip { sgr_cache, cluster_cache, cluster_memo, output, events, damage, display });

impl Terminal {
    pub(crate) fn valid_checkpoint(&mut self) -> bool {
        let (cols, rows) = (self.cols(), self.rows());
        self.damage.resize(cols, rows);
        let parked = (self.inactive.cols(), self.inactive.rows());
        let primary = if self.alt_active {
            &self.inactive
        } else {
            &self.grid
        };
        Self::bounded_size(cols, rows) == (cols, rows)
            && (parked == (cols, rows) || (!self.alt_active && parked == (0, 0)))
            && primary.max_history() == history_limit(cols, self.history_lines, self.history_bytes)
            && self.cursor.x < cols
            && self.cursor.y < rows
            && self.margins.top <= self.margins.bottom
            && self.margins.bottom < rows
            && self.margins.left <= self.margins.right
            && self.margins.right < cols
            && self.display_offset <= self.grid.history_len()
            && self.styles.id_bound() > 0
            && (!self.cluster.active() || (self.cluster.x < cols && self.cluster.y < rows))
    }
}
