//! Inline images (kitty graphics, sixel, iTerm2): one Rune `Pixels` per engine image, uploaded
//! again only when the image's version changes (an animation frame, text painted over a
//! sixel), and each placement the engine reports drawn as an element of the pane, cropped to
//! its source rectangle. Kitty has layers below backgrounds, below text and above text.

use std::collections::HashMap;
use std::time::Duration;

use rune::{El, Pixels, PixelsWrap, Tx, el};
use termy_engine::{ImageId, ImagePlacement, Terminal};

use crate::app::Term;
use crate::layout::PaneId;

/// A pane's images as last read from its terminal.
#[derive(Default)]
pub struct Images {
    /// What the placements were read at: the terminal's image generation, the line at the top
    /// of its viewport, which screen is up and the screen size.
    read_at: (u64, u64, bool, u16, u16),
    placements: Vec<ImagePlacement>,
    /// The placements read before, kept for their allocation.
    spare: Vec<ImagePlacement>,
    /// Pixels by image, with the version they hold.
    textures: HashMap<ImageId, (u32, Pixels, [u32; 2])>,
}

/// Where a placement draws relative to the text.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    Behind,
    Under,
    Over,
}

impl Layer {
    fn at(z: i32) -> Self {
        match z {
            ..-1_073_741_824 => Self::Behind,
            -1_073_741_824..0 => Self::Under,
            _ => Self::Over,
        }
    }
}

impl Images {
    pub fn split_background(&self) -> bool {
        self.placements
            .iter()
            .any(|p| Layer::at(p.z) == Layer::Under)
    }

    /// Re-reads the placements when the terminal's images changed, its viewport moved (output
    /// or the view scrolled it), its screen switched or resized, or `screen_changed` (Unicode
    /// placeholders are text), keeping the pixels of the images they show. Returns whether
    /// what the images draw changed.
    pub fn sync(&mut self, t: &Terminal, screen_changed: bool) -> bool {
        let read_at = (
            t.images_generation(),
            t.viewport_line(0),
            t.is_alt_screen(),
            t.cols(),
            t.rows(),
        );
        if read_at == self.read_at && !screen_changed {
            return false;
        }
        let images_changed = read_at.0 != self.read_at.0;
        self.read_at = read_at;
        let mut fresh = std::mem::take(&mut self.spare);
        t.image_placements(&mut fresh);
        let moved = fresh != self.placements;
        self.spare = std::mem::replace(&mut self.placements, fresh);
        if !images_changed && !moved {
            return false;
        }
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
        let wanted = |p: &&ImagePlacement| Layer::at(p.z) == layer;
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
        images.sync(&t, true);
        assert!(!images.sync(&t, false));
        // Two RGB pixels as image 1, placed twice.
        t.feed(b"\x1b_Ga=T,f=24,s=2,v=1,i=1,q=2;/wAAAP8A\x1b\\\x1b_Ga=p,i=1,p=2,q=2\x1b\\");
        assert!(images.sync(&t, true));
        assert_eq!((images.placements.len(), images.textures.len()), (2, 1));
        assert!(!images.sync(&t, false), "nothing changed");
        assert!(!images.sync(&t, true), "text changed, the images did not");
        t.feed(b"\x1b_Ga=d,d=A\x1b\\");
        assert!(images.sync(&t, true));
        assert!(images.textures.is_empty());
    }

    #[test]
    fn reset_replaces_cached_pixels_even_without_an_intermediate_frame() {
        let mut t = terminal();
        let mut images = Images::default();
        for (payload, expected) in [("/wAA", [255, 0, 0, 255]), ("AP8A", [0, 255, 0, 255])] {
            // Same client ID, placement and dimensions. RIS and the upload
            // arrive together, so the renderer never sees an empty screen.
            t.feed(format!("\x1bc\x1b_Ga=T,f=24,s=1,v=1,i=1,q=2;{payload}\x1b\\").as_bytes());
            assert!(images.sync(&t, false));
            assert_eq!(images.placements.len(), 1);
            assert_eq!(images.textures.len(), 1);
            let id = images.placements[0].image;
            assert_eq!(images.textures[&id].1.rgba(), expected);
            assert!(!images.sync(&t, false));
        }
    }

    #[test]
    fn scrolling_alone_brings_history_images_back_into_view() {
        let mut t = terminal();
        let mut images = Images::default();
        t.feed(b"\x1b_Ga=T,f=24,s=1,v=1,i=1,q=2;/wAA\x1b\\\n\n\n\n\n\n");
        images.sync(&t, false);
        assert!(images.placements.is_empty());
        t.scroll_display(2);
        assert!(images.sync(&t, false));
        assert_eq!(images.placements[0].y, 0);
        t.scroll_display(-2);
        assert!(images.sync(&t, false));
        assert!(images.textures.is_empty());
    }

    #[test]
    fn placements_follow_scrolling_and_placeholder_text() {
        let mut t = terminal();
        let mut images = Images::default();
        t.feed(b"\x1b_Ga=T,f=24,s=2,v=1,i=1,r=2,q=2;/wAAAP8A\x1b\\");
        images.sync(&t, true);
        assert_eq!(images.placements[0].y, 0);
        // Output scrolls the screen: the image moves up with its line.
        t.feed(b"\r\n\n\n\n");
        assert!(images.sync(&t, false));
        assert_eq!(images.placements[0].y, -1);
        // Viewing the scrollback brings it back.
        t.scroll_display(1);
        assert!(images.sync(&t, false));
        assert_eq!(images.placements[0].y, 0);
        t.scroll_display(-1);
        // A virtual placement shows where its placeholder cells are, until text covers them.
        t.feed(b"\x1b_Ga=T,U=1,f=24,s=2,v=1,i=2,c=1,r=1,q=2;/wAAAP8A\x1b\\");
        t.feed("\x1b[3;1H\x1b[38;5;2m\u{10EEEE}\u{305}\u{305}".as_bytes());
        images.sync(&t, true);
        assert!(images.placements.iter().any(|p| p.id == 2 && p.y == 2));
        t.feed(b"\x1b[3;1H ");
        assert!(images.sync(&t, true));
        assert!(images.placements.iter().all(|p| p.id != 2));
    }

    #[test]
    fn layers_split_on_z_and_crop_to_the_image() {
        assert!(Layer::at(-1_073_741_825) == Layer::Behind);
        assert!(Layer::at(-1_073_741_824) == Layer::Under);
        assert!(Layer::at(-1) == Layer::Under);
        assert!(Layer::at(0) == Layer::Over);
        let mut t = terminal();
        let mut images = Images::default();
        t.feed(b"\x1b_Ga=T,f=24,s=2,v=1,i=1,z=-1,q=2;/wAAAP8A\x1b\\");
        t.feed(b"\x1b_Ga=T,f=24,s=2,v=1,i=2,q=2;/wAAAP8A\x1b\\");
        images.sync(&t, true);
        let under = images.elements(Layer::Under, [4.0, 4.0], [5.0, 10.0], 2.0);
        let over = images.elements(Layer::Over, [4.0, 4.0], [5.0, 10.0], 2.0);
        assert_eq!((under.len(), over.len()), (1, 1));
    }
}
