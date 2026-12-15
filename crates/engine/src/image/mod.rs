//! Inline images: the kitty graphics protocol (every transmission medium and format, placements,
//! relative and virtual placements with Unicode placeholders, deletion, animation) and sixel. All
//! images are decoded to RGBA here, so a host only uploads pixels, and live in one store under a
//! byte budget. Placements are anchored to absolute lines, so they scroll, reflow and leave with
//! the text.

mod animation;
mod command;
mod decode;
pub(crate) use decode::{Decode, Decoded};
mod file;
mod gif;
mod inflate;
mod iterm;
mod jpeg;
mod kitty;
mod load;
pub(crate) mod placeholder;
mod placement;
mod png;
pub(crate) use png::crc32;
mod preload;
mod render;
mod sixel;
mod store;
pub(crate) use preload::Preload;
#[cfg(test)]
mod tests;

pub(crate) use render::Viewport;
pub use render::{ImagePlacement, ImageView};

pub(crate) use iterm::FileArgs;
pub(crate) use placement::CellSize;

use command::Command;
use placement::Placement;
use store::Store;

/// Kitty's default image memory budget (`[images] memory_limit`).
pub const DEFAULT_IMAGE_MEMORY: usize = 320 << 20;
/// Longest side of an image in pixels (kitty's limit).
pub(crate) const MAX_SIDE: u32 = 10_000;
/// Placements kept per screen; past it the oldest go.
const MAX_PLACEMENTS: usize = 10_000;

/// A stored image. Unique for the terminal's lifetime: retransmitting an image under the same
/// client id gives a new `ImageId`, so renderers can cache textures by it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ImageId(u64);

checkpoint!(ImageId { 0 });

impl ImageId {
    pub fn get(self) -> u64 {
        self.0
    }

    /// The id `get` returned (for hosts that hand ids across an FFI boundary); one that names
    /// no image simply finds nothing.
    pub fn from_raw(raw: u64) -> Self {
        ImageId(raw)
    }
}

/// The active screen as the graphics layer sees it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ScreenInfo {
    /// 0 for the primary screen, 1 for the alternate one.
    pub index: usize,
    /// Absolute line of screen row 0.
    pub top: i64,
    pub cursor_x: u16,
    pub cursor_line: i64,
    pub cell: CellSize,
}

/// What the terminal does after a graphics command.
#[derive(Debug, Default)]
pub(crate) struct Effect {
    /// A reply to send to the program.
    pub reply: Option<Vec<u8>>,
    /// Kitty's cursor movement after a placement: right by `.0` columns, down by `.1 - 1` rows.
    pub cursor_move: Option<(u32, u32)>,
    /// Placements or image data changed.
    pub changed: bool,
}

/// A chunked kitty transmission in progress.
#[derive(Debug)]
struct Upload {
    cmd: Command,
    screen: usize,
    data: Vec<u8>,
    /// Frame number being loaded (a=f), or 0 for an image.
    frame: u32,
    target: Option<ImageId>,
    /// Draw order and number of the image this transmission replaces (0 for none).
    order: (u64, u32),
}

checkpoint!(Upload {
    cmd,
    screen,
    data,
    frame,
    target,
    order
});

/// A sixel image being received, with the cell it started at.
#[derive(Debug)]
struct SixelUpload {
    decoder: sixel::Sixel,
    line: i64,
    col: u16,
}

checkpoint!(SixelUpload { decoder, line, col });

/// Images and placements of both screens.
#[derive(Debug)]
pub(crate) struct Graphics {
    pub defer: bool,
    pub ready: preload::Ready,
    pub pending: Option<Box<Decode>>,
    store: Store,
    placements: [Vec<Placement>; 2],
    upload: Option<Upload>,
    sixel: Option<SixelUpload>,
    serial: u64,
    generation: u64,
    /// Sixel placements per screen: when nonzero, text and erasures paint over images.
    sixels: [usize; 2],
    /// Virtual placements per screen: when nonzero, rendering scans for placeholders.
    virtuals: [usize; 2],
    /// Per screen, the client id, number and draw order of the image a transmission is loading
    /// or failed to load: kitty keeps such an image without data until the next transmission
    /// starts, and it answers to its id and shadows older images with its number.
    unloaded: [Option<(u32, u32, u64)>; 2],
    /// An iTerm2 multipart transfer in progress.
    iterm: Option<iterm::Upload>,
}

checkpoint!(Graphics { store, placements, upload, sixel, serial, generation, sixels, virtuals, unloaded, iterm } skip { pending, defer, ready });

impl Graphics {
    pub fn new(limit: usize) -> Self {
        Graphics {
            store: Store::new(limit),
            defer: false,
            ready: Default::default(),
            pending: None,
            placements: [Vec::new(), Vec::new()],
            upload: None,
            sixel: None,
            serial: 0,
            generation: 0,
            sixels: [0; 2],
            virtuals: [0; 2],
            unloaded: [None; 2],
            iterm: None,
        }
    }

    /// Even a full reset must not alias a texture still held by a renderer.
    pub fn continue_after_reset(&mut self, previous: &Self) {
        self.defer = previous.defer;
        self.store.next = previous.store.next;
        self.generation = previous.generation.wrapping_add(1);
    }

    pub fn limit(&self) -> usize {
        self.store.limit()
    }

    pub fn image_count(&self) -> usize {
        self.store.count()
    }

    /// Bumped on every change to images or placements.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    #[inline]
    pub fn has_sixels(&self, screen: usize) -> bool {
        self.sixels[screen] != 0
    }

    #[inline]
    pub fn is_empty(&self, screen: usize) -> bool {
        self.placements[screen].is_empty()
    }

    fn changed(&mut self) {
        self.generation += 1;
    }

    fn next_serial(&mut self) -> u64 {
        self.serial += 1;
        self.serial
    }

    /// Recounts the sixel and virtual placements of `screen` after placements went.
    fn recount(&mut self, screen: usize) {
        self.sixels[screen] = self.placements[screen].iter().filter(|p| p.sixel).count();
        self.virtuals[screen] = self.placements[screen]
            .iter()
            .filter(|p| p.is_virtual)
            .count();
    }

    fn add_placement(&mut self, screen: usize, p: Placement) {
        let list = &mut self.placements[screen];
        if list.len() >= MAX_PLACEMENTS {
            list.remove(0);
        }
        list.push(p);
        self.recount(screen);
        self.changed();
    }

    /// Removes placements matching `remove`, then relative placements whose parent went, then
    /// images left without placements that `free` allows (anonymous ones always).
    fn retain_placements(
        &mut self,
        screen: usize,
        mut remove: impl FnMut(&Placement) -> bool,
        free: impl Fn(ImageId) -> bool,
    ) {
        let before = self.placements[screen].len();
        let mut touched = Vec::new();
        let mut orphaned = Vec::new();
        self.placements[screen].retain(|p| {
            let gone = remove(p);
            if gone {
                touched.push(p.image);
            }
            !gone
        });
        loop {
            let list = &self.placements[screen];
            let orphan = |p: &Placement| {
                p.parent.is_some_and(|(img, serial)| {
                    !list.iter().any(|q| q.image == img && q.serial == serial)
                })
            };
            let orphans: Vec<ImageId> =
                list.iter().filter(|p| orphan(p)).map(|p| p.image).collect();
            if orphans.is_empty() {
                break;
            }
            orphaned.extend(orphans);
            let keep: Vec<bool> = list.iter().map(|p| !orphan(p)).collect();
            let mut it = keep.into_iter();
            self.placements[screen].retain(|_| it.next().unwrap_or(true));
        }
        if self.placements[screen].len() != before {
            self.recount(screen);
            self.changed();
        }
        // Kitty drops a placement whose parent is gone when it next draws, and with it an image
        // left without placements, whatever its id.
        orphaned.sort_unstable();
        orphaned.dedup();
        touched.extend(&orphaned);
        touched.sort_unstable();
        touched.dedup();
        for image in touched {
            let unplaced = !self.placements[screen].iter().any(|p| p.image == image);
            let anonymous = self.store.get(image).is_some_and(|i| i.client_id == 0);
            let orphan = orphaned.binary_search(&image).is_ok();
            if unplaced && (anonymous || orphan || free(image)) {
                self.store.remove(image);
                self.changed();
            }
        }
    }

    /// Drops every placement (and image) of `screen`, as when the alternate screen is entered.
    pub fn clear_screen(&mut self, screen: usize) {
        self.placements[screen].clear();
        self.store.clear_screen(screen);
        self.unloaded[screen] = None;
        if self.upload.as_ref().is_some_and(|u| u.screen == screen) {
            self.upload = None;
        }
        self.recount(screen);
        self.changed();
    }

    /// ED 2 and 3: placements on the screen go (`all`: in scrollback too), and with them every
    /// image of the screen left without a placement, as kitty's clear does.
    pub fn erase_display(&mut self, s: &ScreenInfo, all: bool) {
        let top = s.top;
        self.retain_placements(
            s.index,
            |p| !p.is_virtual && (all || p.end_line() > top),
            |_| true,
        );
        for image in self.store.on_screen(s.index) {
            if !self.placements[s.index].iter().any(|p| p.image == image) {
                self.store.remove(image);
                self.changed();
            }
        }
    }

    /// Placements wholly above line `first`.
    pub fn drop_lines_before(&mut self, screen: usize, first: i64) {
        if self.placements[screen]
            .iter()
            .any(|p| !p.is_virtual && p.end_line() <= first)
        {
            self.retain_placements(
                screen,
                |p| !p.is_virtual && p.end_line() <= first,
                |_| false,
            );
        }
    }

    /// Kitty's scroll of the region of screen rows `top..=bottom` by `delta` lines. Placements
    /// are taken to screen rows from screen-top line `old` and back from `new` (they differ by
    /// the lines that went to scrollback).
    pub fn scroll_region(
        &mut self,
        screen: usize,
        (old, new): (i64, i64),
        (top, bottom): (u16, u16),
        delta: i64,
        cell: CellSize,
    ) {
        if self.placements[screen].is_empty() {
            return;
        }
        let keep: Vec<bool> = self.placements[screen]
            .iter_mut()
            .map(|p| {
                if p.is_virtual {
                    return true;
                }
                p.line -= old;
                let keep = placement::scroll_in_region(p, top as i64, bottom as i64, delta, cell);
                p.line += new;
                keep
            })
            .collect();
        let mut keep = keep.into_iter();
        self.retain_placements(screen, |_| !keep.next().unwrap_or(true), |_| false);
        self.changed();
    }

    /// Reverse scrolling inserts blank rows at `top` without pulling history back onto the screen.
    pub fn scroll_all(&mut self, screen: usize, delta: i64, top: i64, limit: i64) {
        for p in self.placements[screen].iter_mut().filter(|p| !p.is_virtual) {
            if delta < 0 || p.end_line() > top {
                p.line += delta;
            }
        }
        self.retain_placements(
            screen,
            |p| !p.is_virtual && p.end_line() <= limit,
            |_| false,
        );
        self.changed();
    }

    /// Absolute anchors of the placements of `screen`, for a reflow to move.
    pub fn anchors(&self, screen: usize) -> Vec<(i64, u16)> {
        self.placements[screen]
            .iter()
            .map(|p| (p.line, p.col.clamp(0, u16::MAX as i32) as u16))
            .collect()
    }

    /// Takes the anchors back from a reflow, in the order `anchors` gave them.
    pub fn set_anchors(&mut self, screen: usize, anchors: &[(i64, u16)]) {
        for (p, &(line, col)) in self.placements[screen].iter_mut().zip(anchors) {
            p.line = line;
            p.col = col as i32;
        }
        self.changed();
    }

    /// Recomputes every footprint for a new cell size, as kitty's rescale does.
    pub fn rescale(&mut self, cell: CellSize) {
        for list in &mut self.placements {
            for p in list.iter_mut().filter(|p| !p.is_virtual) {
                p.fit(cell);
            }
        }
        self.changed();
    }
}

impl Graphics {
    /// Starts receiving a sixel image whose top-left cell is (`col`, `line`); `p2` is the DCS
    /// background parameter.
    pub fn sixel_start(&mut self, p2: u16, line: i64, col: u16) {
        let decoder = sixel::Sixel::new(p2, MAX_SIDE, self.store.limit());
        self.sixel = Some(SixelUpload { decoder, line, col });
    }

    pub fn sixel_data(&mut self, bytes: &[u8]) {
        if let Some(up) = &mut self.sixel {
            up.decoder.feed(bytes);
        }
    }

    /// Finishes the sixel image as a placement on `screen`; returns the cells it covers.
    pub fn sixel_finish(&mut self, screen: usize, cell: CellSize) -> Option<(u32, u32)> {
        let up = self.sixel.take()?;
        let image = up.decoder.finish()?;
        let size = (image.width, image.height);
        let id = self.place_pixels(
            screen,
            (up.line, up.col),
            size,
            image.rgba,
            (0, 0),
            true,
            cell,
        );
        let p = self.placements[screen]
            .iter()
            .rev()
            .find(|p| p.image == id)?;
        Some((p.cols, p.rows))
    }

    /// Redraws image `id`, placed on `screen`, with new pixels of the same size (ReGIS redraws
    /// its bitmap in place). False when it is gone (evicted, erased, scrolled away) or differs
    /// in size: place it again.
    pub fn replace_pixels(&mut self, screen: usize, id: ImageId, rgba: &[u8]) -> bool {
        if !self.placements[screen].iter().any(|p| p.image == id) {
            return false;
        }
        let replaced = self.store.update(id, |img| {
            let frame = &mut img.frames[0].rgba;
            if frame.len() != rgba.len() {
                return false;
            }
            frame.copy_from_slice(rgba);
            img.version += 1;
            true
        });
        let replaced = replaced.unwrap_or(false);
        if replaced {
            self.changed();
        }
        replaced
    }

    /// Places RGBA pixels the terminal decoded or drew itself (sixel, ReGIS) with their top-left
    /// corner at absolute `line`, column `col`, stretched over `cells` (columns, rows; 0 for
    /// the image's own size). With `paint_over`, text and erasures paint over them.
    #[allow(clippy::too_many_arguments)]
    pub fn place_pixels(
        &mut self,
        screen: usize,
        at: (i64, u16),
        (width, height): (u32, u32),
        rgba: Vec<u8>,
        cells: (u32, u32),
        paint_over: bool,
        cell: CellSize,
    ) -> ImageId {
        let image = store::Image::from_frame(screen, 0, 0, width, height, rgba);
        self.place_image(at, image, (cells, None), paint_over, cell)
    }

    /// Stores `image` and places it like [`Graphics::place_pixels`], or at exactly `size`
    /// pixels when one is given.
    fn place_image(
        &mut self,
        (line, col): (i64, u16),
        image: store::Image,
        ((cols, rows), size): ((u32, u32), Option<(u32, u32)>),
        paint_over: bool,
        cell: CellSize,
    ) -> ImageId {
        let (screen, width, height) = (image.screen, image.width, image.height);
        self.drop_unreachable(screen);
        let id = self.store.insert(image);
        let serial = self.next_serial();
        let mut p = Placement {
            image: id,
            client_id: 0,
            serial,
            line,
            col: col as i32,
            req_cols: cols,
            req_rows: rows,
            cols: 0,
            rows: 0,
            cell_x: 0,
            cell_y: 0,
            src: placement::Rect {
                x: 0,
                y: 0.0,
                w: width,
                h: height as f32,
            },
            z: 0,
            is_virtual: false,
            parent: None,
            parent_offset: (0, 0),
            sixel: paint_over,
            size,
        };
        p.fit(cell);
        self.add_placement(screen, p);
        self.trim(Some(id), 0);
        id
    }

    /// Paints columns `x0..x1` of absolute line `line` transparent in the sixel images under
    /// them, as xterm does when text or an erasure covers part of an image.
    pub fn erase_cells(&mut self, screen: usize, line: i64, x0: u16, x1: u16, cell: CellSize) {
        let mut hits = Vec::new();
        for p in self.placements[screen]
            .iter()
            .filter(|p| p.sixel && p.covers_line(line))
        {
            let (c0, c1) = (
                (x0 as i32).max(p.col),
                (x1 as i32).min(p.col + p.cols as i32),
            );
            if c0 < c1 {
                hits.push((
                    p.image,
                    p.src,
                    (line - p.line) as u32,
                    (c0 - p.col) as u32,
                    (c1 - p.col) as u32,
                ));
            }
        }
        if hits.is_empty() {
            return;
        }
        for (image, src, row, c0, c1) in hits {
            self.store.update(image, |img| {
                let y0 = src.y as u32 + row * cell.height;
                let y1 = (y0 + cell.height)
                    .min((src.y + src.h) as u32)
                    .min(img.height);
                let xa = (src.x + c0 * cell.width).min(img.width);
                let xb = (src.x + c1 * cell.width).min(src.x + src.w).min(img.width);
                let width = img.width as usize;
                let pixels = &mut img.frames[0].rgba;
                if xa >= xb {
                    return;
                }
                for y in y0..y1 {
                    let at = y as usize * width;
                    pixels[(at + xa as usize) * 4..(at + xb as usize) * 4].fill(0);
                }
                img.version += 1;
            });
        }
        self.changed();
    }
}
