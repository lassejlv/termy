//! Inline images (kitty graphics, sixel, iTerm2): one Rune `Pixels` per engine image, uploaded
//! again only when the image's version changes (an animation frame, text painted over a
//! sixel), and each placement the engine reports drawn as an element of the pane, cropped to
//! its source rectangle. Images below z 0 draw under the grid, the rest over it.

use std::collections::HashMap;
use std::time::Duration;

use rune::{El, Pixels, PixelsWrap, Tx, el};
use termy_engine::{ImageId, ImagePlacement, Terminal};

use crate::app::Term;
use crate::layout::PaneId;

/// A pane's images as last read from its terminal.
#[derive(Default)]
pub struct Images {
    generation: (u64, u64, bool, u16, u16),
    placements: Vec<ImagePlacement>,
    /// Pixels by image, with the version they hold.
    textures: HashMap<ImageId, (u32, Pixels, [u32; 2])>,
}

/// Where a placement draws relative to the text.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    Under,
    Over,
}

impl Images {
    /// Re-reads placements and pixels when the terminal's images changed; whether they did.
    pub fn sync(&mut self, t: &Terminal) -> bool {
        let generation = (
            t.images_generation(),
            t.viewport_line(0),
            t.is_alt_screen(),
            t.cols(),
            t.rows(),
        );
        if generation == self.generation {
            return false;
        }
        self.generation = generation;
        t.image_placements(&mut self.placements);
        let visible: std::collections::HashSet<_> =
            self.placements.iter().map(|p| p.image).collect();
        self.textures.retain(|id, _| visible.contains(id));
        for id in visible {
            let Some(view) = t.image(id) else {
                continue;
            };
            let size = [view.width, view.height];
            match self.textures.get_mut(&id) {
                Some((version, _, _)) if *version == view.version => {}
                Some((version, pixels, held)) => {
                    pixels.set(view.width, view.height, view.rgba.to_vec());
                    (*version, *held) = (view.version, size);
                }
                None => {
                    let pixels = Pixels::from_rgba(view.width, view.height, view.rgba.to_vec());
                    self.textures.insert(id, (view.version, pixels, size));
                }
            }
        }
        true
    }

    /// The placements of `layer`, in draw order, as elements of a pane whose grid starts at
    /// `origin` (points) with cells of `cell` points, at `scale` device pixels a point (the
    /// engine's pixels).
    pub fn elements(&self, layer: Layer, origin: [f32; 2], cell: [f32; 2], scale: f32) -> Vec<El> {
        let wanted = |p: &&ImagePlacement| (p.z < 0) == (layer == Layer::Under);
        let scale = scale.max(f32::EPSILON);
        self.placements
            .iter()
            .filter(wanted)
            .enumerate()
            .filter_map(|(i, p)| {
                let (_, pixels, [iw, ih]) = self.textures.get(&p.image)?;
                let [dx, dy, dw, dh] = p.dest;
                let [sx, sy, sw, sh] = p.src;
                if sw <= 0.0 || sh <= 0.0 || dw <= 0.0 || dh <= 0.0 {
                    return None;
                }
                // Device pixels a source pixel covers, and the part of the source inside the
                // image: what lies past its edges is transparent.
                let (kx, ky) = (dw / sw, dh / sh);
                let (x0, x1) = (sx.max(0.0), (sx + sw).min(*iw as f32));
                let (y0, y1) = (sy.max(0.0), (sy + sh).min(*ih as f32));
                if x1 <= x0 || y1 <= y0 {
                    return None;
                }
                let left = origin[0] + p.x as f32 * cell[0] + (dx + (x0 - sx) * kx) / scale;
                let top = origin[1] + p.y as f32 * cell[1] + (dy + (y0 - sy) * ky) / scale;
                let image = [
                    -x0 * kx / scale,
                    -y0 * ky / scale,
                    *iw as f32 * kx / scale,
                    *ih as f32 * ky / scale,
                ];
                Some(
                    el().key(format!("image-{}-{i}", p.image.get()))
                        .absolute(left, top)
                        .size((x1 - x0) * kx / scale, (y1 - y0) * ky / scale)
                        .pixels_wrap(pixels, image, PixelsWrap::Extend),
                )
            })
            .collect()
    }
}

impl Term {
    /// Steps the animations of images on the panes shown, waking when the next frame is due;
    /// nothing animates (and nothing wakes) for a pane out of sight.
    pub fn animate_images(&mut self, now: f64, tx: &mut Tx) {
        let ms = (now * 1000.0) as u64;
        let ids: Vec<PaneId> = self.tab().visible().map(|p| p.id).collect();
        let next = ids
            .into_iter()
            .filter_map(|id| {
                self.on_pane(id, |s| {
                    s.pane_mut()
                        .backend
                        .with_terminal(|t| t.animate_images(ms))
                        .flatten()
                })
            })
            .min();
        if let Some(wait) = next {
            tx.wake_after(Duration::from_millis(wait.max(1)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use termy_engine::TerminalOptions;

    fn terminal() -> Terminal {
        let mut t = Terminal::new(TerminalOptions {
            cols: 20,
            rows: 5,
            ..Default::default()
        });
        t.set_cell_pixel_size(10, 20);
        t
    }

    #[test]
    fn sync_uploads_once_per_version_and_drops_unused_images() {
        let mut t = terminal();
        let mut images = Images::default();
        images.sync(&t);
        assert!(!images.sync(&t));
        // Two RGB pixels as image 1, placed twice.
        t.feed(b"\x1b_Ga=T,f=24,s=2,v=1,i=1,q=2;/wAAAP8A\x1b\\\x1b_Ga=p,i=1,p=2,q=2\x1b\\");
        assert!(images.sync(&t));
        assert_eq!((images.placements.len(), images.textures.len()), (2, 1));
        assert!(!images.sync(&t), "nothing changed");
        t.feed(b"\x1b_Ga=d,d=A\x1b\\");
        assert!(images.sync(&t));
        assert!(images.textures.is_empty());
    }

    #[test]
    fn scrolling_alone_brings_history_images_back_into_view() {
        let mut t = terminal();
        let mut images = Images::default();
        t.feed(b"\x1b_Ga=T,f=24,s=1,v=1,i=1,q=2;/wAA\x1b\\\n\n\n\n\n\n");
        images.sync(&t);
        assert!(images.placements.is_empty());
        t.scroll_display(2);
        assert!(images.sync(&t));
        assert_eq!(images.placements[0].y, 0);
        t.scroll_display(-2);
        assert!(images.sync(&t));
        assert!(images.textures.is_empty());
    }

    #[test]
    fn layers_split_on_z_and_crop_to_the_image() {
        let mut t = terminal();
        let mut images = Images::default();
        t.feed(b"\x1b_Ga=T,f=24,s=2,v=1,i=1,z=-1,q=2;/wAAAP8A\x1b\\");
        t.feed(b"\x1b_Ga=T,f=24,s=2,v=1,i=2,q=2;/wAAAP8A\x1b\\");
        images.sync(&t);
        let under = images.elements(Layer::Under, [4.0, 4.0], [5.0, 10.0], 2.0);
        let over = images.elements(Layer::Over, [4.0, 4.0], [5.0, 10.0], 2.0);
        assert_eq!((under.len(), over.len()), (1, 1));
    }
}
