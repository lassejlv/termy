//! Resolved placements and committed RGBA only. Placements are relative to
//! the first retained line. Each update replaces the set, reusing unchanged
//! bitmaps by ID and version; nothing accumulates as images scroll away.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::sync::Arc;

use super::{INVALID, LIMIT, Reader, Result, Terminal, Window};
use crate::image::{CellSize, ImageId, ImagePlacement, ImageView, Viewport, placeholder::Run};
use crate::terminal::graphics::size_from_pixels;

const MAX_RGBA: usize = 8 << 20;
const MAX_SIDE: u32 = 8192;
const MAX_IMAGES: usize = 128;
const MAX_PLACEMENTS: usize = 512;
const PLACEMENT_BYTES: usize = 64;
const MAX_RECT: f32 = 262_144.0;
const MAX_SCALED_IMAGE: f32 = 1_048_576.0;

#[derive(Default)]
pub(super) struct Encoder {
    generation: u64,
    versions: HashMap<ImageId, u32>,
    screen_runs: Vec<(u16, Run)>,
}

impl Encoder {
    pub fn encode(&mut self, t: &Terminal, w: Window, base: Option<Window>, out: &mut Vec<u8>) {
        if base.is_some() && self.versions.is_empty() && t.graphics.is_empty(t.screen_index()) {
            out.push(0);
            return;
        }
        let view = Viewport {
            top: w.first as i64,
            rows: w.rows + w.history as u16,
            screen: t.screen_index(),
            cell: t.cell_size(),
        };
        let screen = Viewport {
            top: w.top() as i64,
            rows: w.rows,
            ..view
        };
        let screen_runs = t.placeholder_runs(&screen, MAX_PLACEMENTS);
        if base == Some(w)
            && self.generation == t.images_generation()
            && screen_runs == self.screen_runs
        {
            out.push(0);
            return;
        }
        self.screen_runs = screen_runs;
        self.generation = t.images_generation();
        let history = Viewport {
            rows: w.history as u16,
            ..view
        };
        let mut runs = t.placeholder_runs(&history, MAX_PLACEMENTS - self.screen_runs.len());
        runs.extend(
            self.screen_runs
                .iter()
                .map(|&(y, run)| (history.rows + y, run)),
        );
        let mut candidates = Vec::new();
        let mut ordinal = 0;
        t.graphics.visit_visible(&view, &runs, |rank, serial, p| {
            let Some(image) = t.image(p.image) else {
                return;
            };
            if image.rgba.len() > MAX_RGBA || !valid(&p, image, w, view.cell) {
                return;
            }
            let order = (p.z, rank, serial, ordinal);
            ordinal += 1;
            let onscreen = visible(&p, w.history, w.rows, view.cell);
            candidates.push(((onscreen, order), p, image));
            if candidates.len() == 2 * MAX_PLACEMENTS {
                candidates.select_nth_unstable_by_key(MAX_PLACEMENTS, |(key, ..)| Reverse(*key));
                candidates.truncate(MAX_PLACEMENTS);
            }
        });
        candidates.sort_unstable_by_key(|(key, ..)| Reverse(*key));
        let mut selected = Vec::new();
        let mut images = HashMap::new();
        let mut remaining = MAX_RGBA;
        for ((_, order), p, image) in candidates {
            if selected.len() == MAX_PLACEMENTS {
                break;
            }
            if !images.contains_key(&p.image) {
                if images.len() >= MAX_IMAGES || image.rgba.len() > remaining {
                    continue;
                }
                remaining -= image.rgba.len();
                images.insert(p.image, image);
            }
            selected.push((order, p));
        }
        selected.sort_unstable_by_key(|(order, _)| *order);
        let reuse = |image: &ImageView<'_>| {
            base.is_some() && self.versions.get(&image.id) == Some(&image.version)
        };
        let pixels: usize = images
            .values()
            .filter(|v| !reuse(v))
            .map(|v| 4 + v.rgba.len())
            .sum();
        out.reserve_exact(3 + selected.len() * PLACEMENT_BYTES + images.len() + pixels);
        out.push(1);
        out.extend((selected.len() as u16).to_le_bytes());
        let mut versions = HashMap::new();
        for (_, p) in selected {
            out.extend(p.image.get().to_le_bytes());
            out.extend(p.id.to_le_bytes());
            out.extend(p.placement.to_le_bytes());
            out.extend(p.x.to_le_bytes());
            out.extend(p.y.to_le_bytes());
            out.extend((p.cols as u16).to_le_bytes());
            out.extend((p.rows as u16).to_le_bytes());
            out.extend(p.z.to_le_bytes());
            for value in p.dest.into_iter().chain(p.src) {
                out.extend(value.to_le_bytes());
            }
            if let Some(image) = images.remove(&p.image) {
                let cached = reuse(&image);
                out.push(cached as u8);
                if !cached {
                    out.extend((image.width as u16).to_le_bytes());
                    out.extend((image.height as u16).to_le_bytes());
                    out.extend_from_slice(image.rgba);
                }
                versions.insert(p.image, image.version);
            }
        }
        self.versions = versions;
    }
}

#[derive(Clone)]
struct Bitmap {
    width: u32,
    height: u32,
    /// A renderer may skip intermediate frames. Neither a reused owner
    /// version nor a new attachment may alias its last uploaded pixels.
    version: u32,
    rgba: Arc<[u8]>,
}

impl Bitmap {
    fn read(
        r: &mut Reader<'_>,
        old: Option<&Self>,
        remaining: usize,
        generation: u64,
    ) -> Result<Self> {
        if r.boolean()? {
            let old = old.ok_or(INVALID)?;
            if old.rgba.len() > remaining {
                return Err(LIMIT);
            }
            return Ok(old.clone());
        }
        let version = u32::try_from(generation).map_err(|_| LIMIT)?;
        let width = u32::from(r.u16()?);
        let height = u32::from(r.u16()?);
        if !(1..=MAX_SIDE).contains(&width) || !(1..=MAX_SIDE).contains(&height) {
            return Err(LIMIT);
        }
        let n = (width * height * 4) as usize;
        if n > remaining {
            return Err(LIMIT);
        }
        let rgba = Arc::from(r.take(n)?);
        Ok(Self {
            width,
            height,
            version,
            rgba,
        })
    }

    fn view(&self, id: ImageId) -> ImageView<'_> {
        ImageView {
            id,
            width: self.width,
            height: self.height,
            version: self.version,
            rgba: &self.rgba,
        }
    }
}

pub(in crate::terminal) struct Images {
    images: HashMap<ImageId, Bitmap>,
    placements: Vec<ImagePlacement>,
    pub generation: u64,
}

impl Images {
    pub(super) fn read(
        r: &mut Reader<'_>,
        w: Window,
        pixels: (u16, u16),
        full: bool,
        t: &Terminal,
    ) -> Result<Option<Box<Self>>> {
        if !r.boolean()? {
            if full || t.image_count() != 0 && (w != Window::of(t) || pixels != t.cell_pixels) {
                return Err(INVALID);
            }
            return Ok(None);
        }
        let count = r.u16()? as usize;
        if count > MAX_PLACEMENTS {
            return Err(LIMIT);
        }
        let mut next = Self {
            images: HashMap::new(),
            placements: Vec::with_capacity(count),
            generation: t.images_generation().wrapping_add(1),
        };
        let cell = size_from_pixels(pixels);
        let mut remaining = MAX_RGBA;
        for _ in 0..count {
            let p = ImagePlacement {
                image: ImageId::from_raw(r.u64()?),
                id: r.u32()?,
                placement: r.u32()?,
                x: i32::from_le_bytes(r.bytes()?),
                y: i32::from_le_bytes(r.bytes()?),
                cols: u32::from(r.u16()?),
                rows: u32::from(r.u16()?),
                z: i32::from_le_bytes(r.bytes()?),
                dest: rect(r)?,
                src: rect(r)?,
            };
            let bitmap = if let Some(bitmap) = next.images.get(&p.image) {
                bitmap
            } else {
                if next.images.len() >= MAX_IMAGES {
                    return Err(LIMIT);
                }
                let old = t
                    .display
                    .as_ref()
                    .filter(|_| !full)
                    .and_then(|d| d.images.get(&p.image));
                let bitmap = Bitmap::read(r, old, remaining, next.generation)?;
                remaining -= bitmap.rgba.len();
                next.images.entry(p.image).or_insert(bitmap)
            };
            if !valid(&p, bitmap.view(p.image), w, cell)
                || next.placements.last().is_some_and(|last| last.z > p.z)
            {
                return Err(INVALID);
            }
            next.placements.push(p);
        }
        Ok(Some(Box::new(next)))
    }

    pub fn len(&self) -> usize {
        self.images.len()
    }

    pub fn image(&self, id: ImageId) -> Option<ImageView<'_>> {
        self.images.get(&id).map(|image| image.view(id))
    }

    pub fn visible(&self, t: &Terminal, out: &mut Vec<ImagePlacement>) {
        let start = t.history_len() - t.display_offset;
        out.clear();
        for mut p in self.placements.iter().copied() {
            if visible(&p, start, t.rows(), t.cell_size()) {
                p.y -= start as i32;
                out.push(p);
            }
        }
    }
}

fn rect(r: &mut Reader<'_>) -> Result<[f32; 4]> {
    let mut values = [0.0; 4];
    for v in &mut values {
        *v = f32::from_le_bytes(r.bytes()?);
    }
    Ok(values)
}

fn visible(p: &ImagePlacement, start: usize, rows: u16, cell: CellSize) -> bool {
    let top = (p.y as f64 - start as f64) * cell.height as f64 + p.dest[1] as f64;
    top < rows as f64 * cell.height as f64 && top + p.dest[3] as f64 > 0.0
}

fn valid(p: &ImagePlacement, image: ImageView<'_>, w: Window, cell: CellSize) -> bool {
    let [dx, dy, dw, dh] = p.dest;
    let [sx, sy, sw, sh] = p.src;
    let max = i32::from(Terminal::MAX_SIZE);
    let rows = w.rows + w.history as u16;
    p.image.get() != 0
        && (1..=MAX_SIDE).contains(&image.width)
        && (1..=MAX_SIDE).contains(&image.height)
        && image.rgba.len() == (image.width * image.height * 4) as usize
        && (-max..i32::from(w.cols)).contains(&p.x)
        && (-max..i32::from(rows)).contains(&p.y)
        && (1..=max as u32).contains(&p.cols)
        && (1..=max as u32).contains(&p.rows)
        && (0.0..cell.width as f32).contains(&dx)
        && (0.0..cell.height as f32).contains(&dy)
        && (0.0..image.width as f32).contains(&sx)
        && (0.0..image.height as f32).contains(&sy)
        && [dw, dh, sw, sh]
            .iter()
            .all(|v| (1.0 / 1024.0..=MAX_RECT).contains(v))
        && image.width as f32 * (dw / sw) <= MAX_SCALED_IMAGE
        && image.height as f32 * (dh / sh) <= MAX_SCALED_IMAGE
        && p.x as f32 * cell.width as f32 + dx + dw > 0.0
        && visible(p, 0, rows, cell)
}
