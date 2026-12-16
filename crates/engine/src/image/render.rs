//! What a renderer reads: the placements visible in the viewport in draw order, and the pixels
//! of the images they show.

use std::collections::HashMap;

use super::placeholder::{self, Run};
use super::placement::{CellSize, Placement};
use super::{Graphics, ImageId};

/// A placement to draw, in viewport cells and pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImagePlacement {
    pub image: ImageId,
    /// The program's image id and placement id; 0 when it gave none (sixel images, anonymous
    /// kitty images).
    pub id: u32,
    pub placement: u32,
    /// Viewport cell of the top-left corner; negative or past the edge when partly visible.
    pub x: i32,
    pub y: i32,
    /// Cells covered.
    pub cols: u32,
    pub rows: u32,
    /// Where the image is drawn, in pixels from the top-left corner of cell (`x`, `y`):
    /// left, top, width, height.
    pub dest: [f32; 4],
    /// The part of the image drawn, in image pixels: x, y, width, height, scaled to `dest`. It
    /// can reach past the image's edges (placeholder slices do, as in kitty); what lies outside
    /// is transparent, so sample with a transparent border rather than clamping to the edge.
    pub src: [f32; 4],
    /// Stacking order: below 0 draws under text, below -1 073 741 824 also under cells with a
    /// non-default background. Equal z draws lower image ids first.
    pub z: i32,
}

/// The pixels an image shows now.
#[derive(Clone, Copy, Debug)]
pub struct ImageView<'a> {
    pub id: ImageId,
    pub width: u32,
    pub height: u32,
    /// `width * height` RGBA pixels, row-major, straight (not premultiplied) alpha.
    pub rgba: &'a [u8],
    /// Changes whenever `rgba` changes (an animation frame, pixels painted over).
    pub version: u32,
}

/// The viewport as rendering sees it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Viewport {
    pub screen: usize,
    /// Absolute line of viewport row 0.
    pub top: i64,
    pub rows: u16,
    pub cell: CellSize,
}

impl Graphics {
    pub fn image(&self, id: ImageId) -> Option<ImageView<'_>> {
        let image = self.store.get(id)?;
        Some(ImageView {
            id,
            width: image.width,
            height: image.height,
            rgba: image.pixels(),
            version: image.version,
        })
    }

    /// Whether `screen` has virtual placements, so the viewport must be scanned for placeholders.
    pub fn wants_placeholders(&self, screen: usize) -> bool {
        self.virtuals[screen] != 0
    }

    /// Absolute (line, col) following up to eight parents. The list stays
    /// in serial order: puts replace in place, new placements append.
    fn position(
        &self,
        screen: usize,
        p: &Placement,
        anchors: &HashMap<u64, (i64, i64)>,
    ) -> Option<(i64, i64)> {
        let (mut line, mut col) = (0i64, 0i64);
        let mut current = p;
        for _ in 0..=8 {
            if current.is_virtual {
                let at = anchors.get(&current.serial)?;
                return Some((at.0 + line, at.1 + col));
            }
            match current.parent {
                None => return Some((current.line + line, current.col as i64 + col)),
                Some((image, serial)) => {
                    line += current.parent_offset.1 as i64;
                    col += current.parent_offset.0 as i64;
                    let list = &self.placements[screen];
                    current = &list[list.binary_search_by_key(&serial, |q| q.serial).ok()?];
                    if current.image != image {
                        return None;
                    }
                }
            }
        }
        None
    }

    /// The placements visible in the viewport, in draw order, into `out`. `runs` are the
    /// placeholder runs on the viewport's rows (viewport row, run).
    pub fn visible(&self, view: &Viewport, runs: &[(u16, Run)], out: &mut Vec<ImagePlacement>) {
        out.clear();
        let mut order = Vec::new();
        self.visit_visible(view, runs, |rank, serial, p| {
            order.push((p.z, rank, serial, p))
        });
        order.sort_by_key(|&(z, image, serial, _)| (z, image, serial));
        out.extend(order.into_iter().map(|(.., p)| p));
    }

    /// Visit layers before sorting so a display projection can limit its
    /// candidates. Resolve each virtual anchor once, not once per child.
    pub fn visit_visible(
        &self,
        view: &Viewport,
        runs: &[(u16, Run)],
        mut visit: impl FnMut(u64, u64, ImagePlacement),
    ) {
        let screen = view.screen;
        let cell = view.cell;
        let key = |r: &Run| Some((self.store.by_client(screen, r.image_id)?, r.placement));
        let mut virtuals: HashMap<_, Option<&Placement>> = runs
            .iter()
            .filter_map(|(_, r)| Some((key(r)?, None)))
            .collect();
        if !virtuals.is_empty() {
            for p in self.placements[screen].iter().filter(|p| p.is_virtual) {
                for id in [0, p.client_id] {
                    if let Some(slot) = virtuals.get_mut(&(p.image, id)) {
                        slot.get_or_insert(p);
                    }
                }
            }
        }
        let virtual_for = |r: &Run| virtuals.get(&key(r)?).copied().flatten();
        let mut anchors = HashMap::new();
        for &(y, run) in runs {
            if let Some(p) = virtual_for(&run) {
                let at = (view.top + i64::from(y), i64::from(run.x));
                let origin = anchors.entry(p.serial).or_insert(at);
                origin.0 = origin.0.min(at.0);
                origin.1 = origin.1.min(at.1);
            }
        }
        let rank = |id: ImageId| self.store.get(id).map_or(0, |i| i.order);
        // Like kitty, what decides is the drawn rectangle, not the cells the placement claims.
        let ch = cell.height as f64;
        let visible = |line: i64, dest: [f32; 4]| {
            let top = (line - view.top) as f64 * ch + dest[1] as f64;
            top < view.rows as f64 * ch && top + dest[3] as f64 > 0.0
        };
        for p in self.placements[screen].iter().filter(|p| !p.is_virtual) {
            let Some((line, col)) = self.position(screen, p, &anchors) else {
                continue;
            };
            let dest = p.dest(cell);
            if !visible(line, dest) {
                continue;
            }
            let id = self.store.get(p.image).map_or(0, |i| i.client_id);
            let placed = ImagePlacement {
                image: p.image,
                id,
                placement: p.client_id,
                x: col.clamp(i32::MIN as i64, i32::MAX as i64) as i32,
                y: (line - view.top) as i32,
                cols: p.cols,
                rows: p.rows,
                dest,
                src: [p.src.x as f32, p.src.y, p.src.w as f32, p.src.h],
                z: p.z,
            };
            visit(rank(p.image), p.serial, placed);
        }
        for &(y, run) in runs {
            let Some(virt) = virtual_for(&run) else {
                continue;
            };
            let Some(image) = self.store.get(virt.image) else {
                continue;
            };
            let size = (image.width, image.height);
            let Some(s) = placeholder::slice(
                size,
                (virt.req_cols, virt.req_rows),
                (cell.width, cell.height),
                (run.img_col, run.img_row),
                (run.len, 1),
            ) else {
                continue;
            };
            let placed = ImagePlacement {
                image: virt.image,
                id: image.client_id,
                placement: virt.client_id,
                x: (run.x + s.col_offset) as i32,
                y: (u32::from(y) + s.row_offset) as i32,
                cols: s.cols,
                rows: s.rows,
                dest: [
                    s.cell_x as f32,
                    s.cell_y as f32,
                    (s.cols * cell.width - s.cell_x) as f32,
                    (s.rows * cell.height - s.cell_y) as f32,
                ],
                src: s.src,
                z: -1,
            };
            visit(rank(virt.image), u64::MAX, placed);
        }
    }

    /// Images on `screen` with a placement in the viewport, for animation.
    pub fn shown(&self, view: &Viewport, runs: &[(u16, Run)]) -> Vec<ImageId> {
        let mut out = Vec::new();
        self.visible(view, runs, &mut out);
        let mut ids: Vec<ImageId> = out.into_iter().map(|p| p.image).collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }
}
