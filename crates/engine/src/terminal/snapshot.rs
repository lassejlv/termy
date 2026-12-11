use super::*;
use crate::snapshot::{Reader, Result, Writer, check, limit};

crate::snapshot::record!(Margins {
    top,
    bottom,
    left,
    right
});
crate::snapshot::record!(StyleKey { style, link });
crate::snapshot::record!(Rgb { r, g, b });
crate::snapshot::record!(Palette {
    colors,
    foreground,
    background,
    cursor,
    cursor_text,
    selection_background,
    selection_foreground,
    special,
    special_modes,
    visual_bell,
    pointer_foreground,
    pointer_background,
    tek_foreground,
    tek_background,
    tek_cursor
});
crate::snapshot::tags!(ProgressState {
    None,
    Normal,
    Error,
    Indeterminate,
    Paused
});
crate::snapshot::record!(Progress { state, value });
crate::snapshot::tags!(ContextKind {
    Unknown,
    Boot,
    Container,
    Vm,
    Elevate,
    Chpriv,
    Subcontext,
    Remote,
    Shell,
    Command,
    App,
    Service,
    Session
});
crate::snapshot::record!(Context {
    id,
    kind,
    user,
    hostname,
    cwd,
    cmdline,
    target_user,
    target_host,
    name
});
crate::snapshot::tags!(StatusState {
    Idle,
    Working,
    Done,
    Blocked,
    Error
});
crate::snapshot::tags!(BlockedKind {
    Permission,
    Question,
    Auth
});
crate::snapshot::tags!(PointerMode {
    Never,
    UnlessTracking,
    Always,
    Hidden
});
crate::snapshot::tags!(CursorShape {
    Block,
    Underline,
    Bar
});
crate::snapshot::record!(Cursor {
    x,
    y,
    pending_wrap,
    pen
});
crate::snapshot::record!(SavedCursor {
    x,
    y,
    pending_wrap,
    pen,
    origin,
    charsets
});
crate::snapshot::tags!(ColorScheme { Dark, Light });
crate::snapshot::record!(WindowState {
    iconified,
    position,
    screen
});
crate::snapshot::record!(Modes {
    insert,
    newline,
    app_cursor,
    reverse_video,
    origin,
    autowrap,
    cursor_visible,
    app_keypad,
    left_right_margins,
    allow_resize,
    mouse_tracking,
    mouse_format,
    focus_events,
    bracketed_paste,
    sync_output,
    logging,
    paste_events,
    c1_8bit,
    rect_extent,
    checksum,
    title_set_hex,
    title_query_hex,
    backarrow_bs,
    keep_screen_on_columns,
    reverse_wrap,
    reverse_wrap_extended,
    level,
    alternate_scroll,
    mouse_shift,
    meta_escape,
    alt_escape,
    app_escape,
    modify_other_keys,
    format_other_keys,
    color_scheme_updates,
    in_band_resize,
    sixel_display,
    sixel_right,
    vt52,
    vt52_address
});
crate::snapshot::record!(DesktopNotification {
    id,
    title,
    body,
    app_name,
    types,
    icon_names,
    icon_id,
    buttons,
    urgency,
    occasion,
    expires_ms,
    sound,
    focus,
    report,
    report_close
});
crate::snapshot::tags!(Urgency {
    Low,
    Normal,
    Critical
});
crate::snapshot::tags!(Occasion {
    Always,
    Unfocused,
    Invisible
});
crate::snapshot::tags!(crate::input::ClipboardLocation { Clipboard, Primary });

macro_rules! fields {
    ($($field:ident),+ $(,)?) => {
        fn save_fields(&self, w: &mut Writer) {
            let Self {
                $($field,)+
                selection: _, cluster_text: _, styles: _, graphemes: _, links: _, graphics: _,
                regis_reports: _, security: _, clipboard: _, clipboard_pending: _,
                output: _, events: _, damage: _, content_generation: _,
                sgr_cache: _, cluster_cache: _, cluster_memo: _,
            } = self;
            $(w.put($field);)+
        }

        fn read_fields(&mut self, r: &mut Reader<'_>) -> Result<()> {
            $(self.$field = r.get()?;)+
            Ok(())
        }
    };
}

impl Terminal {
    fields! {
        parser, grid, inactive, alt_active, cursor, saved, modes, margins, tabs, charsets,
        palette, default_palette, cursor_shape, cursor_blink, default_cursor_shape,
        default_cursor_blink, title, title_stack, icon, window, badge, tab_color, contexts,
        pointer_mode, bell_volume, margin_bell_volume, assigned_colors, saved_modes, sgr_stack, regis, regis_image,
        sync, utf8, udk, kitty_clipboard, highlight, locator, font, user_vars, session_status,
        cell_pixels, kitty, status, progress, notifications, color_stack, color_scheme,
        pointer_shapes, prompt, display_offset, double_rows, cluster, dcs, cwd, bidi,
    }

    /// Encodes both screens and the current stream position without consuming anything.
    /// Drain replies and events first. Treat the result as sensitive as the terminal itself.
    /// Returns an error if the state exceeds the snapshot limits.
    pub fn snapshot(&self) -> Result<Vec<u8>> {
        limit(self.grid.snapshot_fits() && self.inactive.snapshot_fits())?;
        let mut w = Writer::new();
        self.save_fields(&mut w);
        w.put(&self.selection().copied());
        if self.cluster.extended() {
            self.cluster_text.with_str(|s| {
                w.put(&s.len());
                w.raw(s.as_bytes());
            });
        }
        self.links.save(&mut w);
        self.styles.save(&mut w);
        self.graphemes.save(&mut w);
        self.graphics.save(&mut w);
        w.finish()
    }

    /// Restores into a new terminal with the host's default policies and resource limits.
    /// Returns an error for invalid, unsupported or excessive data.
    pub fn from_snapshot(bytes: &[u8]) -> Result<Self> {
        Self::decode_snapshot(bytes, TerminalOptions::default(), false)
    }

    /// Atomically replaces this terminal's state, preserving host permissions and budgets.
    /// Errors leave the original terminal intact. Success requires a full redraw and cache reset.
    pub fn restore(&mut self, bytes: &[u8]) -> Result<()> {
        let opts = TerminalOptions {
            security: self.security,
            clipboard: self.clipboard,
            image_memory_limit: self.graphics.limit(),
            link_budget: self.links.budget(),
            word_separators: self.word_separators().to_owned(),
            ..TerminalOptions::default()
        };
        let mut restored = Self::decode_snapshot(bytes, opts, self.regis_reports)?;
        restored.content_generation = self.content_generation.wrapping_add(1);
        *self = restored;
        Ok(())
    }

    fn decode_snapshot(bytes: &[u8], opts: TerminalOptions, reports: bool) -> Result<Self> {
        let mut r = Reader::open(bytes)?;
        let mut t = Self::new(TerminalOptions {
            cols: 1,
            rows: 1,
            ..opts
        });
        t.read_fields(&mut r)?;
        t.restore_selection(r.get()?)?;
        if t.cluster.extended() {
            let s = r.get::<String>()?;
            check(
                !s.is_empty()
                    && s.len() <= cluster::MAX_CLUSTER_BYTES
                    && s.starts_with(t.cluster.base),
            )?;
            t.cluster_text = ClusterText::from_text(&s);
        }
        t.links.load(&mut r)?;
        t.styles.load(&mut r)?;
        t.graphemes.load(&mut r)?;
        t.graphics.load(&mut r)?;
        r.finish()?;
        t.validate_snapshot()?;
        if !t.security.allow_udk {
            t.udk = Default::default();
        }
        if !t.security.allow_log_file {
            t.modes.logging = false;
        }
        if !t.clipboard.write {
            t.kitty_clipboard = Default::default();
        }
        t.set_regis_reports(reports);
        t.damage = Damage::new(t.rows());
        Ok(t)
    }

    fn validate_snapshot(&self) -> Result<()> {
        let (cols, rows) = (self.cols(), self.rows());
        check(self.inactive.cols() == cols && self.inactive.rows() == rows)?;
        check(if self.alt_active {
            self.grid.max_history() == 0
        } else {
            self.inactive.max_history() == 0
        })?;
        check(self.display_offset <= self.history_len() && self.tabs.width() == cols)?;
        let m = self.margins;
        check(m.top <= m.bottom && m.bottom < rows && m.left <= m.right && m.right < cols)?;
        let link = |id| {
            self.links
                .get(id)
                .is_some_and(|l| id == 0 || !l.uri().is_empty())
        };
        let cursor = |x, y, id| x < cols && y < rows && link(id);
        check(
            cursor(self.cursor.x, self.cursor.y, self.cursor.pen.link)
                && self.saved.iter().all(|c| cursor(c.x, c.y, c.pen.link)),
        )?;
        check(self.cursor.x <= self.line_end(self.cursor.y))?;
        check(self.assigned_colors.0 <= 15 && self.assigned_colors.1 <= 15)?;
        check(!self.cluster.active() || (self.cluster.x < cols && self.cluster.y < rows))?;
        check(
            self.title_stack.len() <= MAX_TITLE_STACK
                && self.contexts.len() <= 32
                && self.saved_modes.len() <= 64
                && self.sgr_stack.len() <= 10
                && self.pointer_shapes.iter().all(|v| v.len() <= 16),
        )?;
        check(
            (61..=65).contains(&self.modes.level)
                && matches!(self.modes.mouse_tracking, 0 | 9 | 1000..=1003)
                && matches!(self.modes.mouse_format, 0 | 1005 | 1006 | 1015 | 1016)
                && self.modes.modify_other_keys <= 2,
        )?;
        check(self.font.as_ref().is_none_or(|(_, size)| size.is_finite()))?;
        check(self.styles.entries().all(|s| link(s.link)))?;
        check(
            self.graphemes
                .entries()
                .all(|s| !s.is_empty() && s.len() <= cluster::MAX_CLUSTER_BYTES),
        )?;
        for grid in [&self.grid, &self.inactive] {
            let mut valid = true;
            grid.for_each_cell(|cell| {
                valid &= self
                    .styles
                    .try_get(cell.style().0)
                    .is_some_and(|s| cell.style().0 == 0 || *s != StyleKey::default());
                if cell.flags().contains(CellFlags::GRAPHEME) {
                    valid &= self
                        .graphemes
                        .try_get(cell.content())
                        .is_some_and(|g| !g.is_empty());
                }
            });
            check(valid)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SnapshotError, StyleId};

    #[test]
    fn checked_references_even_with_valid_checksum() {
        let mut target = Terminal::new(Default::default());
        target.feed(b"unchanged");
        let mut source = Terminal::new(Default::default());
        for cell in [
            Cell::new(65, StyleId(1), CellFlags::EMPTY),
            Cell::new(u32::MAX, StyleId::DEFAULT, CellFlags::GRAPHEME),
            Cell::new(65, StyleId::DEFAULT, CellFlags::WIDE),
            Cell::new(0xd800, StyleId::DEFAULT, CellFlags::EMPTY),
        ] {
            source.grid.row_mut(0).cells_mut(1)[0] = cell;
            let bad = source.snapshot().unwrap();
            assert_eq!(target.restore(&bad), Err(SnapshotError::Invalid));
        }
        source.grid.row_mut(0).cells_mut(1)[0] = Cell::BLANK;
        source.saved[1].pen.link = u32::MAX;
        assert_eq!(
            target.restore(&source.snapshot().unwrap()),
            Err(SnapshotError::Invalid)
        );
        source.saved[1].pen.link = 0;
        source.cursor.x = source.cols();
        assert_eq!(
            target.restore(&source.snapshot().unwrap()),
            Err(SnapshotError::Invalid)
        );
        assert_eq!(target.text(), "unchanged");
    }

    #[test]
    fn restored_cold_rows_stay_packed() {
        let mut t = Terminal::new(Default::default());
        t.feed(&b"abc\r\n".repeat(1000));
        t.compact(usize::MAX);
        let n = t.cold_lines();
        assert!(n > 0);
        let other = Terminal::from_snapshot(&t.snapshot().unwrap()).unwrap();
        assert_eq!(n, other.cold_lines());
    }
}
