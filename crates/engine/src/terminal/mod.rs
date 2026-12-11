//! The terminal: applies parsed control functions to the screen model and
//! exposes what a renderer and the I/O layer need.

mod bidi;
mod charset;
mod clipboard;
mod cluster;
mod colors;
mod context;
mod control;
mod csi;
mod cursor;
mod damage;
mod dcs;
mod detect;
mod edit;
mod esc;
mod event;
mod gc;
mod graphics;
mod handler;
mod highlight;
mod host;
mod iterm;
mod kitty;
mod kitty_clipboard;
mod line_size;
mod lines;
mod links;
mod locator;
mod memo;
mod modes;
mod notify;
mod osc;
mod palette;
mod pointer;
mod presentation;
mod print;
mod progress;
mod prompt;
mod rect;
mod regis;
mod security;
mod session_status;
mod sgr;
mod sgr_stack;
mod shell;
mod snapshot;
mod status;
mod styles;
mod sync;
mod tabs;
mod text_size;
mod udk;
mod vt;
mod window;

pub use bidi::VisualRow;
pub use clipboard::{ClipboardPolicy, ClipboardRead};
pub use context::{Context, ContextKind};
pub use cursor::{CursorShape, CursorState};
pub use damage::{Damage, Scroll};
pub use event::Event;
pub use host::FontRequest;
pub use iterm::Attention;
pub use kitty_clipboard::{ClipboardCredential, ClipboardError, ClipboardMimeRead, ClipboardWrite};
pub use notify::{DesktopNotification, Occasion, Urgency};
pub use osc::{Hyperlink, encode_clipboard_reply};
pub use palette::{Palette, Rgb};
pub use pointer::PointerShape;
pub use progress::{Progress, ProgressState};
pub use security::SecurityPolicy;
pub use shell::Command;
pub use status::{BlockedKind, ProgramStatus, StatusRecord, StatusState};
pub use vt::PointerMode;
pub use window::{ColorScheme, FullScreen, Maximize, WindowOp, WindowState};

use crate::base64;
use crate::cell::{Cell, CellFlags};
use crate::grid::Grid;
use crate::input::{InputModes, MouseEncoding, MouseMode};
use crate::intern::{Fx, Interner};
use crate::parser::Parser;
use crate::selection::SelectionState;
use crate::style::{Color, Style, StyleId};
use charset::Charsets;
use cluster::{Cluster, ClusterCache, ClusterText};
use cursor::{Cursor, PenCell, SavedCursor, resume_wrap};
use dcs::Dcs;
use event::Events;
use handler::Handler;
use kitty::KittyFlags;
use memo::ClusterMemo;
use modes::Modes;
use sgr::SgrCache;
use tabs::TabStops;

/// Most style ids a terminal hands out; ids are 18 bits in a cell.
const MAX_STYLES: usize = 1 << 18;
/// Upper bound on live grapheme clusters and hyperlinks.
const MAX_SIDE_ENTRIES: usize = 1 << 24;
/// Deepest title stack (XTWINOPS 22/23).
const MAX_TITLE_STACK: usize = 16;
/// Most reply bytes held for `take_output`; later replies are dropped.
const MAX_OUTPUT: usize = 1 << 20;

/// Construction parameters for a [`Terminal`].
#[derive(Clone, Debug)]
pub struct TerminalOptions {
    pub cols: u16,
    pub rows: u16,
    /// Lines of scrollback kept for the primary screen.
    pub scrollback_lines: usize,
    /// Cursor shape for DECSCUSR 0 and after reset.
    pub cursor_shape: CursorShape,
    pub cursor_blink: bool,
    /// Colors after reset and for OSC 104/110/111/112.
    pub palette: Palette,
    /// Characters besides whitespace that end a word for word selection.
    pub word_separators: String,
    /// Most bytes live OSC 8 hyperlinks may hold (URI, id and 384 bytes each);
    /// links only the oldest scrollback uses lose their link to stay under it.
    pub link_budget: usize,
    /// What programs may do with the clipboard through OSC 52.
    pub clipboard: ClipboardPolicy,
    /// Which risky escape sequences programs may use.
    pub security: SecurityPolicy,
    /// Most bytes inline images may hold (pixels of every frame, plus a little per image);
    /// past it images nothing shows go first, then the least recently used.
    pub image_memory_limit: usize,
    /// Lay out right-to-left text for display (implicit BiDi mode), see [`Terminal::visual_row`].
    pub bidi: bool,
    /// UTF-8 input; off, bytes 0x80-0x9f are 8-bit C1 controls ([`Terminal::set_utf8`]).
    pub utf8: bool,
}

impl Default for TerminalOptions {
    fn default() -> Self {
        TerminalOptions {
            cols: 80,
            rows: 24,
            scrollback_lines: 10_000,
            cursor_shape: CursorShape::Block,
            cursor_blink: false,
            palette: Palette::default(),
            word_separators: crate::DEFAULT_WORD_SEPARATORS.to_owned(),
            link_budget: links::DEFAULT_LINK_BUDGET,
            clipboard: ClipboardPolicy::default(),
            security: SecurityPolicy::default(),
            image_memory_limit: crate::image::DEFAULT_IMAGE_MEMORY,
            bidi: true,
            utf8: true,
        }
    }
}

/// Key of an interned style: the visual style plus the hyperlink id (0 = none).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct StyleKey {
    style: Style,
    link: u32,
}

impl StyleKey {
    /// The key as two words, one-to-one: fg | bg, underline color | attrs | link.
    #[inline]
    fn packed(&self) -> [u64; 2] {
        let color = |c: Color| match c {
            Color::Default => 0,
            Color::Indexed(i) => 1 << 24 | i as u64,
            Color::Rgb(r, g, b) => 2 << 24 | (r as u64) << 16 | (g as u64) << 8 | b as u64,
        };
        let s = &self.style;
        [
            color(s.fg) | color(s.bg) << 32,
            color(s.underline_color) | (s.attrs.bits() as u64) << 26 | (self.link as u64) << 37,
        ]
    }
}

impl std::hash::Hash for StyleKey {
    /// Two words instead of one write per field: interning runs after every SGR change.
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        let [a, b] = self.packed();
        state.write_u64(a);
        state.write_u64(b);
    }
}

/// Scroll margins, inclusive.
#[derive(Clone, Copy, Debug)]
struct Margins {
    top: u16,
    bottom: u16,
    left: u16,
    right: u16,
}

impl Margins {
    fn full(cols: u16, rows: u16) -> Self {
        Margins {
            top: 0,
            bottom: rows - 1,
            left: 0,
            right: cols - 1,
        }
    }
}

/// A VT/xterm-compatible terminal screen model.
pub struct Terminal {
    parser: Parser,
    /// The active screen.
    grid: Grid,
    /// The other screen: alternate while the primary is active, and vice versa.
    inactive: Grid,
    alt_active: bool,
    cursor: Cursor,
    /// DECSC state per screen, indexed by `alt_active`.
    saved: [SavedCursor; 2],
    modes: Modes,
    margins: Margins,
    tabs: TabStops,
    charsets: Charsets,
    styles: Interner<StyleKey, Fx>,
    sgr_cache: SgrCache,
    graphemes: Interner<String>,
    cluster_cache: ClusterCache,
    cluster_memo: ClusterMemo,
    links: links::Links,
    palette: Palette,
    default_palette: Palette,
    cursor_shape: CursorShape,
    cursor_blink: bool,
    default_cursor_shape: CursorShape,
    default_cursor_blink: bool,
    title: String,
    title_stack: Vec<window::SavedTitles>,
    icon: String,
    window: WindowState,
    badge: String,
    tab_color: Option<Rgb>,
    contexts: Vec<context::Context>,
    pointer_mode: PointerMode,
    bell_volume: u8,
    margin_bell_volume: u8,
    assigned_colors: (u8, u8),
    /// XTSAVE: DEC private mode values, one per mode.
    saved_modes: Vec<(u16, bool)>,
    sgr_stack: Vec<sgr_stack::Saved>,
    /// ReGIS: its interpreter and bitmap once a program used it, and the bitmap's image.
    regis: Option<Box<crate::regis::Regis>>,
    regis_reports: bool,
    regis_image: Option<crate::image::ImageId>,
    sync: sync::SyncUpdate,
    /// UTF-8 input (`TerminalOptions::utf8`).
    utf8: bool,
    udk: udk::Udk,
    kitty_clipboard: kitty_clipboard::KittyClipboard,
    highlight: Option<highlight::Highlight>,
    locator: locator::Locator,
    /// The window's font, for OSC 50 queries.
    font: Option<(String, f32)>,
    user_vars: iterm::UserVars,
    session_status: session_status::SessionStatus,
    security: SecurityPolicy,
    /// Size of a cell in pixels (width, height); 0 until the host sets it.
    cell_pixels: (u16, u16),
    /// Kitty keyboard flags per screen, indexed by `alt_active`.
    kitty: [KittyFlags; 2],
    output: Vec<u8>,
    events: Events,
    /// OSC 7501 records.
    status: ProgramStatus,
    /// OSC 9;4.
    progress: Progress,
    /// OSC 99 notifications being assembled from chunks.
    notifications: notify::Pending,
    /// XTPUSHCOLORS / XTPOPCOLORS.
    color_stack: colors::ColorStack,
    /// The scheme the embedder set; `None` derives it from the background.
    color_scheme: Option<ColorScheme>,
    /// OSC 22 stacks per screen, indexed by `alt_active`.
    pointer_shapes: [Vec<PointerShape>; 2],
    prompt: prompt::Prompt,
    damage: Damage,
    display_offset: usize,
    /// A row was made double width or height; until then printing and cursor
    /// movement skip looking at line sizes.
    double_rows: bool,
    cluster: Cluster,
    dcs: Dcs,
    graphics: crate::image::Graphics,
    /// Text of the grapheme cluster being joined.
    cluster_text: ClusterText,
    pub(crate) selection: SelectionState,
    clipboard: ClipboardPolicy,
    /// The selection of an OSC 52 read waiting for the user (`ClipboardRead::Ask`).
    clipboard_pending: Option<u8>,
    /// The directory the shell last reported (OSC 7).
    cwd: Option<String>,
    /// BiDi modes and the display layout of right-to-left rows.
    bidi: bidi::BidiState,
    content_generation: u64,
}

impl Terminal {
    /// Most columns, and most rows, a terminal has; `new` and `resize` clamp
    /// to it (a 4096x4096 screen is 128 MiB of cells).
    pub const MAX_SIZE: u16 = 4096;

    pub fn new(opts: TerminalOptions) -> Self {
        let cols = opts.cols.clamp(1, Self::MAX_SIZE);
        let rows = opts.rows.clamp(1, Self::MAX_SIZE);
        Terminal {
            parser: {
                let mut parser = Parser::new();
                parser.set_utf8(opts.utf8);
                parser
            },
            grid: Grid::new(cols, rows, opts.scrollback_lines),
            inactive: Grid::new(cols, rows, 0),
            alt_active: false,
            cursor: Cursor::default(),
            saved: [SavedCursor::default(); 2],
            modes: Modes::default(),
            margins: Margins::full(cols, rows),
            tabs: TabStops::new(cols),
            charsets: Charsets::default(),
            styles: Interner::new(&[StyleKey::default()], MAX_STYLES)
                .with_spare(styles::PALETTE_RESERVE),
            sgr_cache: SgrCache::default(),
            graphemes: Interner::new(&[], MAX_SIDE_ENTRIES),
            cluster_cache: ClusterCache::default(),
            cluster_memo: ClusterMemo::default(),
            links: links::Links::new(opts.link_budget),
            default_palette: opts.palette.clone(),
            palette: opts.palette,
            cursor_shape: opts.cursor_shape,
            cursor_blink: opts.cursor_blink,
            default_cursor_shape: opts.cursor_shape,
            default_cursor_blink: opts.cursor_blink,
            title: String::new(),
            title_stack: Vec::new(),
            icon: String::new(),
            window: WindowState::default(),
            badge: String::new(),
            tab_color: None,
            contexts: Vec::new(),
            pointer_mode: PointerMode::default(),
            bell_volume: 8,
            margin_bell_volume: 8,
            assigned_colors: (7, 0),
            saved_modes: Vec::new(),
            sgr_stack: Vec::new(),
            regis: None,
            regis_reports: false,
            regis_image: None,
            sync: Default::default(),
            utf8: opts.utf8,
            udk: Default::default(),
            kitty_clipboard: Default::default(),
            highlight: None,
            locator: locator::Locator::default(),
            font: None,
            user_vars: Default::default(),
            session_status: Default::default(),
            security: opts.security,
            cell_pixels: (0, 0),
            kitty: [KittyFlags::default(); 2],
            output: Vec::new(),
            events: Events::default(),
            status: ProgramStatus::default(),
            progress: Progress::default(),
            pointer_shapes: Default::default(),
            prompt: Default::default(),
            color_scheme: None,
            color_stack: Default::default(),
            notifications: Default::default(),
            damage: Damage::new(rows),
            display_offset: 0,
            double_rows: false,
            cluster: Cluster::default(),
            dcs: Dcs::default(),
            graphics: crate::image::Graphics::new(opts.image_memory_limit),
            cluster_text: ClusterText::default(),
            selection: SelectionState::new(opts.word_separators),
            clipboard: opts.clipboard,
            clipboard_pending: None,
            cwd: None,
            bidi: bidi::BidiState::new(opts.bidi),
            content_generation: 0,
        }
    }

    /// Changes whenever screen or history content may have changed.
    pub fn content_generation(&self) -> u64 {
        self.content_generation
    }

    fn invalidate_content(&mut self) {
        self.content_generation = self.content_generation.wrapping_add(1);
        self.bidi.invalidate();
    }

    /// Parses `bytes` and applies them to the screen.
    pub fn feed(&mut self, bytes: &[u8]) {
        if self.holding_sync() {
            self.commit_sync_if_due(std::time::Instant::now());
        }
        let mut rest = bytes;
        while !rest.is_empty() {
            if self.holding_sync() {
                let taken = self.hold_sync(rest);
                rest = &rest[taken..];
                continue;
            }
            self.invalidate_content();
            let mut parser = std::mem::take(&mut self.parser);
            let taken = parser.advance(&mut Handler(self), rest);
            self.parser = parser;
            rest = &rest[taken..];
        }
        self.flush_cluster();
    }

    /// Resizes the screen. The primary screen reflows soft-wrapped lines.
    pub fn resize(&mut self, cols: u16, rows: u16) {
        let (cols, rows) = (cols.clamp(1, Self::MAX_SIZE), rows.clamp(1, Self::MAX_SIZE));
        if cols == self.cols() && rows == self.rows() {
            return;
        }
        self.invalidate_content();
        if cols != self.cols() {
            self.selection.clear();
        }
        // The primary screen reflows around its cursor; while the alternate
        // screen is up, that is the position DECSC/1049 saved for it.
        let mut active = (self.cursor.x, self.cursor.y);
        let mut saved = (self.saved[0].x, self.saved[0].y);
        let mut alt_saved = (self.saved[1].x, self.saved[1].y);
        let at_prompt = self.at_prompt();
        if at_prompt {
            self.clear_prompt_for_redraw(cols, &mut active);
        }
        let mut anchors = [self.graphics.anchors(0), self.graphics.anchors(1)];
        if self.alt_active {
            self.inactive
                .resize(cols, rows, &mut saved, true, &mut anchors[0]);
            self.grid
                .resize(cols, rows, &mut active, false, &mut anchors[1]);
        } else {
            self.grid
                .resize(cols, rows, &mut active, true, &mut anchors[0]);
            self.inactive
                .resize(cols, rows, &mut alt_saved, false, &mut anchors[1]);
        }
        for (screen, anchors) in anchors.iter().enumerate() {
            self.graphics.set_anchors(screen, anchors);
        }
        (self.cursor.x, self.cursor.pending_wrap) =
            resume_wrap(active.0, self.cursor.pending_wrap, cols);
        self.cursor.y = active.1;
        if self.alt_active {
            (self.saved[0].x, self.saved[0].y) = saved;
        }
        for saved in &mut self.saved {
            saved.clamp(cols, rows);
        }
        self.margins = Margins::full(cols, rows);
        self.tabs.resize(cols);
        self.damage.resize(rows);
        self.display_offset = self.display_offset.min(self.grid.history_len());
        self.cluster = Cluster::default();
        self.fit_cursor();
        self.prompt_resized(at_prompt);
        self.size_changed();
    }

    /// The size of one cell in pixels, for XTWINOPS 14 and 16 replies, SGR-pixel mouse
    /// reports and in-band size reports (mode 2048).
    pub fn set_cell_pixel_size(&mut self, width: u16, height: u16) {
        if self.cell_pixels != (width, height) {
            self.cell_pixels = (width, height);
            self.graphics.rescale(self.cell_size());
            self.size_changed();
        }
    }

    pub fn cols(&self) -> u16 {
        self.grid.cols()
    }

    pub fn rows(&self) -> u16 {
        self.grid.rows()
    }

    /// Cursor position on the screen (add `display_offset` for its viewport row) and appearance.
    pub fn cursor(&self) -> CursorState {
        CursorState {
            x: self.cursor.x,
            y: self.cursor.y,
            visible: self.modes.cursor_visible,
            shape: self.cursor_shape,
            blinking: self.cursor_blink,
        }
    }

    /// Modes that decide how keys, mouse, paste and focus are encoded.
    pub fn input_modes(&self) -> InputModes {
        let m = &self.modes;
        InputModes {
            app_cursor: m.app_cursor,
            app_keypad: m.app_keypad,
            bracketed_paste: m.bracketed_paste,
            focus_events: m.focus_events,
            mouse: match m.mouse_tracking {
                9 => MouseMode::X10,
                // Highlight tracking reports presses and releases as 1000 does.
                1000 | 1001 => MouseMode::Normal,
                1002 => MouseMode::ButtonEvent,
                1003 => MouseMode::AnyEvent,
                _ => MouseMode::None,
            },
            mouse_encoding: match m.mouse_format {
                1005 => MouseEncoding::Utf8,
                1006 => MouseEncoding::Sgr,
                1015 => MouseEncoding::Urxvt,
                1016 => MouseEncoding::SgrPixels,
                _ => MouseEncoding::X10,
            },
            kitty_flags: self.kitty[self.alt_active as usize].current(),
            paste_events: m.paste_events,
            backarrow_bs: m.backarrow_bs,
            alt_screen: self.alt_active,
            newline: m.newline,
            alternate_scroll: m.alternate_scroll,
            mouse_shift: m.mouse_shift,
            cell_size: self.cell_pixels,
            alt_escape: m.meta_escape || m.alt_escape,
            app_escape: m.app_escape,
            modify_other_keys: m.modify_other_keys,
            format_other_keys: m.format_other_keys,
        }
    }

    /// Bytes to write back to the PTY (replies to DA, DSR, OSC queries, ...). Replies
    /// past 1 MiB that nobody has taken are dropped.
    pub fn take_output(&mut self) -> Option<Vec<u8>> {
        if self.output.is_empty() {
            None
        } else {
            Some(std::mem::take(&mut self.output))
        }
    }

    /// Events since the last call, oldest first. At most 64 events (8 MiB of payload)
    /// wait between calls: past that, an event a later one of its kind supersedes (a
    /// title, directory, resize request, bell, or clipboard request per selection) is
    /// dropped first, else the oldest.
    pub fn drain_events(&mut self) -> impl Iterator<Item = Event> + '_ {
        self.events.drain()
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    /// The style of `id`; ids this terminal never handed out read as the default style.
    pub fn style(&self, id: StyleId) -> &Style {
        let key = self.styles.try_get(id.0);
        &key.unwrap_or(self.styles.get(0)).style
    }

    /// The cluster of a cell with [`CellFlags::GRAPHEME`]; `None` for other cells and for
    /// cluster ids that are no longer in the table (a cell copied before later output).
    pub fn grapheme(&self, cell: &Cell) -> Option<&str> {
        if !cell.flags().contains(CellFlags::GRAPHEME) {
            return None;
        }
        self.graphemes.try_get(cell.content()).map(String::as_str)
    }

    /// The OSC 8 hyperlink of a cell with [`CellFlags::HYPERLINK`].
    pub fn hyperlink(&self, cell: &Cell) -> Option<&Hyperlink> {
        let link = self.styles.try_get(cell.style().0)?.link;
        (link != 0).then(|| self.links.get(link)).flatten()
    }

    pub fn palette(&self) -> &Palette {
        &self.palette
    }

    /// Replaces the colors (a theme change). OSC 104/110/111/112 and RIS reset to them.
    pub fn set_palette(&mut self, palette: Palette) {
        self.default_palette = palette.clone();
        self.palette = palette;
        self.damage.mark_all();
        self.color_scheme_changed();
    }

    /// Drops the scrollback, as ED 3 does.
    pub fn clear_history(&mut self) {
        self.invalidate_content();
        self.erase_display(3, false);
    }

    /// Keeps at most `lines` of scrollback from now on (a tab put away, a config change),
    /// dropping the oldest beyond it and their memory.
    pub fn set_scrollback_lines(&mut self, lines: usize) {
        let primary = if self.alt_active {
            &mut self.inactive
        } else {
            &mut self.grid
        };
        if primary.set_max_history(lines) && !self.alt_active {
            self.invalidate_content();
            self.display_offset = self.display_offset.min(self.grid.history_len());
            self.damage.mark_all();
        }
    }

    /// Replaces the configured cursor (a config change). DECSCUSR 0 and RIS return to it, and
    /// a cursor the application hasn't restyled takes it at once.
    pub fn set_default_cursor(&mut self, shape: CursorShape, blink: bool) {
        let current = (self.cursor_shape, self.cursor_blink);
        if current == (self.default_cursor_shape, self.default_cursor_blink) {
            (self.cursor_shape, self.cursor_blink) = (shape, blink);
        }
        (self.default_cursor_shape, self.default_cursor_blink) = (shape, blink);
    }

    /// Viewport rows changed since the last [`Terminal::clear_damage`].
    pub fn damage(&self) -> &Damage {
        &self.damage
    }

    pub fn clear_damage(&mut self) {
        self.damage.clear();
    }

    pub fn is_alt_screen(&self) -> bool {
        self.alt_active
    }

    /// DECSCNM: the whole screen is drawn with foreground and background swapped.
    pub fn reverse_video(&self) -> bool {
        self.modes.reverse_video
    }

    /// Mode 2026: an update is being held (see [`Terminal::sync_deadline`]). The screen
    /// shows the frame before it meanwhile, so renderers need not hold anything themselves.
    pub fn synchronized_output(&self) -> bool {
        self.holding_sync()
    }

    /// The viewport as text: rows joined by newlines, trailing blanks trimmed.
    pub fn text(&self) -> String {
        let mut out = String::new();
        for y in 0..self.rows() {
            let row = self.viewport_row(y);
            let start = out.len();
            for cell in row.cells() {
                if cell
                    .flags()
                    .intersects(CellFlags::WIDE_SPACER.union(CellFlags::WRAP_SPACER))
                {
                    continue;
                }
                match self.grapheme(cell) {
                    Some(cluster) => out.push_str(cluster),
                    None => out.push(cell.char().unwrap_or(' ')),
                }
            }
            out.truncate(start + out[start..].trim_end_matches(' ').len());
            out.push('\n');
        }
        out.truncate(out.trim_end_matches('\n').len());
        out
    }

    /// Marks screen row `y` changed in viewport coordinates.
    #[inline]
    fn mark_row(&mut self, y: u16) {
        let v = y as usize + self.display_offset;
        if v < self.damage.height() as usize {
            self.damage.mark(v as u16);
        }
    }

    fn mark_rows(&mut self, top: u16, bottom: u16) {
        let offset = self.display_offset;
        self.damage
            .mark_range(top as usize + offset, bottom as usize + offset);
    }

    /// Style id of the current pen, interned on first use after a change.
    #[inline]
    fn pen_style(&mut self) -> StyleId {
        self.pen_cell().style()
    }

    /// Blank cell carrying the current pen's style id and flags, interned on
    /// first use after a change.
    #[inline]
    fn pen_cell(&mut self) -> Cell {
        match self.cursor.pen.id.get() {
            Some(cell) => cell,
            None => {
                let key = StyleKey {
                    style: self.cursor.pen.style,
                    link: self.cursor.pen.link,
                };
                let id = self.intern_style(key);
                self.cursor.pen.id = PenCell::new(id, self.cursor.pen.flags());
                Cell::new(0, id, self.cursor.pen.flags())
            }
        }
    }

    /// Blank cell for erasing: the pen's background only (xterm BCE).
    fn blank(&mut self) -> Cell {
        let bg = self.cursor.pen.style.bg;
        if bg == Color::Default {
            return Cell::BLANK;
        }
        let style = self.intern_style(StyleKey {
            style: Style {
                bg,
                ..Style::default()
            },
            link: 0,
        });
        Cell::new(0, style, CellFlags::EMPTY)
    }

    fn reply(&mut self, args: std::fmt::Arguments<'_>) {
        struct Reply<'a>(&'a mut Vec<u8>);
        impl std::fmt::Write for Reply<'_> {
            fn write_str(&mut self, s: &str) -> std::fmt::Result {
                if s.len() > MAX_OUTPUT.saturating_sub(self.0.len()) {
                    return Err(std::fmt::Error);
                }
                self.0.extend_from_slice(s.as_bytes());
                Ok(())
            }
        }
        if self.output.len() < MAX_OUTPUT {
            let start = self.output.len();
            if std::fmt::write(&mut Reply(&mut self.output), args).is_err() {
                self.output.truncate(start);
            } else {
                self.eight_bit_controls(start);
            }
        }
    }

    fn reply_bytes(&mut self, bytes: &[u8]) {
        if bytes.len() <= MAX_OUTPUT.saturating_sub(self.output.len()) {
            let start = self.output.len();
            self.output.extend_from_slice(bytes);
            self.eight_bit_controls(start);
        }
    }

    /// After S8C1T, the 7-bit introducers (`ESC [`, `ESC ]`, `ESC P`, `ESC \\`, `ESC _`) of the
    /// output from `start` on become C1 controls: single bytes when UTF-8 is off, UTF-8 encoded
    /// (as xterm sends them) when it is on.
    fn eight_bit_controls(&mut self, start: usize) {
        if !self.modes.c1_8bit {
            return;
        }
        let (mut read, mut write) = (start, start);
        let out = &mut self.output;
        while read < out.len() {
            match (out[read], out.get(read + 1)) {
                (0x1b, Some(&b @ 0x40..=0x5f)) => {
                    let c1 = b + 0x40;
                    if self.utf8 {
                        out[write] = 0xc2;
                        out[write + 1] = c1;
                        write += 2;
                    } else {
                        out[write] = c1;
                        write += 1;
                    }
                    read += 2;
                }
                (b, _) => {
                    out[write] = b;
                    write += 1;
                    read += 1;
                }
            }
        }
        out.truncate(write);
    }

    /// UTF-8 input (the default) or 8-bit: C1 controls as single bytes 0x80-0x9f and
    /// Latin-1 text, as xterm reads them without UTF-8 (config `[terminal] utf8`).
    pub fn set_utf8(&mut self, utf8: bool) {
        self.utf8 = utf8;
        self.parser.set_utf8(utf8);
    }

    /// Output the embedder asked for with data it supplied (clipboard answers, paste events):
    /// not bounded like replies to the program, which could otherwise flood the queue.
    fn reply_host_bytes(&mut self, bytes: &[u8]) {
        self.output.extend_from_slice(bytes);
    }
}

impl std::fmt::Debug for Terminal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Terminal")
            .field("cols", &self.cols())
            .field("rows", &self.rows())
            .field("cursor", &self.cursor())
            .finish_non_exhaustive()
    }
}
