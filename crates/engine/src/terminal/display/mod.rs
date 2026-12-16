//! One-way, bounded display data for an untrusted peer. A frame describes the
//! active screen, not a terminal that can resume parsing. Absolute lines keep
//! the overlap between frames, including while the viewer is scrolled back.

mod images;
mod rows;
mod state;

use std::fmt;

use super::{ClipboardPolicy, ClipboardRead, Palette, Terminal, TerminalOptions};
pub(super) use images::Images;

const MAGIC: &[u8; 4] = b"TD01";
const MAX_HISTORY: usize = 10_000;
const MAX_FIRST: u64 = i64::MAX as u64 / 2;
const MAX_BATCH_PANES: usize = 16;
const MAX_BATCH_BYTES: usize = 32 << 20;

/// A display frame could not be produced or applied.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DisplayError(&'static str);

const INVALID: DisplayError = DisplayError("invalid terminal display");
const LIMIT: DisplayError = DisplayError("terminal display exceeds its size limit");
const BASE: DisplayError = DisplayError("terminal display patch needs a matching base");

impl fmt::Display for DisplayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for DisplayError {}

type Result<T> = std::result::Result<T, DisplayError>;

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        self.0.split_off(..n).ok_or(INVALID)
    }

    fn bytes<const N: usize>(&mut self) -> Result<[u8; N]> {
        let (bytes, rest) = self.0.split_first_chunk().ok_or(INVALID)?;
        self.0 = rest;
        Ok(*bytes)
    }

    fn byte(&mut self) -> Result<u8> {
        Ok(self.bytes::<1>()?[0])
    }

    fn boolean(&mut self) -> Result<bool> {
        match self.byte()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(INVALID),
        }
    }

    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.bytes()?))
    }

    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.bytes()?))
    }

    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.bytes()?))
    }

    fn text(&mut self, n: usize) -> Result<&'a str> {
        str::from_utf8(self.take(n)?).map_err(|_| INVALID)
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
struct Window {
    cols: u16,
    rows: u16,
    alt: bool,
    first: u64,
    history: usize,
}

impl Window {
    fn of(t: &Terminal) -> Self {
        Self {
            cols: t.cols(),
            rows: t.rows(),
            alt: t.is_alt_screen(),
            first: t.grid.first_line(),
            history: t.history_len(),
        }
    }

    fn history_limit(self) -> usize {
        MAX_HISTORY.min(DisplayEncoder::MAX_CELLS / self.cols as usize - self.rows as usize)
    }

    fn top(self) -> u64 {
        self.first + self.history as u64
    }

    fn follows(self, old: Self) -> bool {
        (self.cols, self.rows, self.alt) == (old.cols, old.rows, old.alt)
            && (old.first..=old.top()).contains(&self.first)
            && self.top() >= old.top()
    }

    fn encode(self, out: &mut Vec<u8>) {
        out.extend(self.cols.to_le_bytes());
        out.extend(self.rows.to_le_bytes());
        out.push(self.alt as u8);
        out.extend(self.first.to_le_bytes());
        out.extend((self.history as u16).to_le_bytes());
    }

    fn read(r: &mut Reader<'_>) -> Result<Self> {
        let w = Self {
            cols: r.u16()?,
            rows: r.u16()?,
            alt: r.boolean()?,
            first: r.u64()?,
            history: r.u16()? as usize,
        };
        if Terminal::bounded_size(w.cols, w.rows) != (w.cols, w.rows)
            || w.first > MAX_FIRST
            || w.alt && w.history != 0
        {
            return Err(INVALID);
        }
        if (w.history + w.rows as usize) * w.cols as usize > DisplayEncoder::MAX_CELLS
            || w.history > MAX_HISTORY
        {
            return Err(LIMIT);
        }
        Ok(w)
    }
}

/// A single pane's ordered display stream. Start fresh on attach or resync.
///
/// The first frame is complete. Later frames carry changed spans and newly
/// committed history, with a full refresh on reflow, screen switch or table
/// exhaustion. Deliver every frame in order; framing and sequencing belong
/// to the transport.
#[derive(Default)]
pub struct DisplayEncoder {
    previous: Option<Window>,
    palette: Option<Palette>,
    title: String,
    rows: rows::Encoder,
    images: images::Encoder,
}

impl fmt::Debug for DisplayEncoder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DisplayEncoder")
            .field("previous", &self.previous)
            .finish_non_exhaustive()
    }
}

impl DisplayEncoder {
    /// Maximum wire bytes appended by one call.
    pub const MAX_BYTES: usize = 16 << 20;
    /// Maximum screen plus recent history, charged at full row width.
    pub const MAX_CELLS: usize = 512 << 10;

    /// Append one display frame and consume `t`'s damage, not its replies or events.
    ///
    /// Use one encoder per authoritative terminal and keep its viewport at
    /// the bottom. Only the newest 10,000 history rows fitting the cell cap
    /// are sent. A full frame has room for 32,768 styles and 8,192 clusters,
    /// screen first. Excess values fall back to default style or the base
    /// character. Up to 512 placements share 128 bitmaps and 8 MiB of RGBA;
    /// oversized or unrenderable images are omitted.
    ///
    /// # Errors
    /// Returns an error without extending `out` for an oversized screen,
    /// a scrolled-back source, or a source that is itself a display mirror.
    pub fn encode(&mut self, t: &mut Terminal, out: &mut Vec<u8>) -> Result<()> {
        if t.display_offset != 0 || t.display.is_some() {
            return Err(INVALID);
        }
        let mut window = Window::of(t);
        if window.cols as usize * window.rows as usize > Self::MAX_CELLS {
            return Err(LIMIT);
        }
        let history = window.history.min(window.history_limit());
        window.first = window.top() - history as u64;
        window.history = history;
        if window.first > MAX_FIRST {
            return Err(LIMIT);
        }
        let base = self.previous.filter(|&old| {
            t.damage.display_baseline && window.follows(old) && !self.rows.needs_refresh()
        });
        let start = out.len();
        out.extend(MAGIC);
        out.push(base.is_none() as u8);
        window.encode(out);
        self.encode_state(t, base.is_none(), out);
        self.rows.encode(t, window, base, out);
        self.images.encode(t, window, base, out);
        if out.len() - start > Self::MAX_BYTES {
            out.truncate(start);
            self.previous = None;
            return Err(LIMIT);
        }
        self.previous = Some(window);
        t.clear_damage();
        t.damage.display_baseline = true;
        Ok(())
    }
}

struct Prepared<'a> {
    full: bool,
    window: Window,
    state: state::State<'a>,
    rows: rows::Update,
    images: Option<Box<Images>>,
}

impl Terminal {
    /// Validate and apply one display frame, without interpreting terminal output.
    ///
    /// Start with a fresh terminal. Scroll, search and select locally; do not
    /// feed, resize or edit the mirror's grid between frames. It carries no
    /// program replies, host events, links, clipboard state or image commands.
    ///
    /// # Errors
    /// Truncated, malformed, oversized and baseless frames are rejected
    /// without changing the terminal. The transport must reject sequence gaps.
    pub fn apply_display(&mut self, bytes: &[u8]) -> Result<()> {
        let frame = self.prepare_display(bytes)?;
        self.install_display(frame);
        Ok(())
    }

    /// Validate every pane against its own base before updating any of them.
    ///
    /// # Errors
    /// No panes change if any frame fails [`Terminal::apply_display`]'s
    /// checks or the batch exceeds 16 panes or 32 MiB of display data.
    pub fn apply_displays(updates: &mut [(&mut Terminal, &[u8])]) -> Result<()> {
        if updates.len() > MAX_BATCH_PANES {
            return Err(LIMIT);
        }
        let mut remaining = MAX_BATCH_BYTES;
        for (_, bytes) in updates.iter() {
            remaining = remaining.checked_sub(bytes.len()).ok_or(LIMIT)?;
        }
        let frames = updates
            .iter()
            .map(|(t, bytes)| t.prepare_display(bytes))
            .collect::<Result<Vec<_>>>()?;
        for ((t, _), frame) in updates.iter_mut().zip(frames) {
            t.install_display(frame);
        }
        Ok(())
    }

    fn prepare_display<'a>(&self, bytes: &'a [u8]) -> Result<Prepared<'a>> {
        if bytes.len() > DisplayEncoder::MAX_BYTES {
            return Err(LIMIT);
        }
        let mut r = Reader(bytes);
        if r.take(MAGIC.len())? != MAGIC {
            return Err(INVALID);
        }
        let full = r.boolean()?;
        let window = Window::read(&mut r)?;
        let previous = Window::of(self);
        if !full
            && (self.display.is_none()
                || !window.follows(previous)
                || window.history > self.grid.max_history())
        {
            return Err(BASE);
        }
        let state = state::State::read(&mut r, window, full)?;
        let rows = rows::Update::read(&mut r, window, state.cursor, (!full).then_some(self))?;
        let images = Images::read(&mut r, window, state.pixels, full, self)?;
        if !r.0.is_empty() {
            return Err(INVALID);
        }
        Ok(Prepared {
            full,
            window,
            state,
            rows,
            images,
        })
    }

    fn install_display(&mut self, frame: Prepared<'_>) {
        let Prepared {
            full,
            window,
            state,
            rows,
            images,
        } = frame;
        let previous = Window::of(self);
        let old_view = self.viewport_line(0);
        let keep =
            self.display.is_some() && previous.alt == window.alt && previous.cols == window.cols;
        if keep && rows.changes_selection(self, window, full) {
            self.clear_selection();
        }
        let offset = if keep && self.display_offset > 0 {
            window
                .top()
                .saturating_sub(old_view)
                .min(window.history as u64) as usize
        } else {
            0
        };
        if full {
            let mut next = Terminal::new(TerminalOptions {
                cols: window.cols,
                rows: window.rows,
                scrollback_lines: window.history_limit(),
                image_memory_limit: 0,
                link_budget: 0,
                clipboard: ClipboardPolicy {
                    read: ClipboardRead::Deny,
                    write: false,
                },
                bidi: state.bidi,
                ..Default::default()
            });
            next.set_mirror();
            if window.alt {
                next.enter_alt_screen(false);
            }
            std::mem::swap(&mut next.selection, &mut self.selection);
            if !keep {
                next.clear_selection();
            }
            next.content_generation = self.content_generation;
            *self = next;
        }
        self.grid.display_window(window.first, window.history);
        self.selection.retain_lines(self.lines());
        self.display_offset = offset;
        if !full && self.viewport_line(0) != old_view {
            let delta = self.viewport_line(0) as i64 - old_view as i64;
            self.damage.scroll_rows(0, window.rows - 1, delta as i32);
        }
        if full || previous != window || !rows.is_empty() {
            self.invalidate_content();
        }
        rows.apply(self);
        state.apply(self);
        if let Some(images) = images {
            self.display = Some(images);
        }
    }
}
