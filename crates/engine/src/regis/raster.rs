//! The ReGIS bitmap: VT340's 800 x 480 pixels of color map indices, and the drawing
//! primitives under the write controls (pattern, mode, negation).

/// The bitmap's size: VT340's ReGIS screen.
pub(super) const WIDTH: usize = 800;
pub(super) const HEIGHT: usize = 480;
/// A pixel nothing was drawn on (or that was erased): transparent, the text shows.
pub(super) const UNSET: u8 = 0xff;

/// How a pattern bit becomes a pixel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Mode {
    /// On bits paint the foreground; off bits leave the pixel.
    #[default]
    Overlay,
    /// On bits paint the foreground, off bits the background.
    Replace,
    /// Every pixel is erased.
    Erase,
    /// On bits invert the pixel's color index.
    Complement,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Write {
    pub color: u8,
    pub mode: Mode,
    /// Eight pattern bits, the first in bit 7.
    pub pattern: u8,
    /// How many pixels each pattern bit covers.
    pub multiplier: u16,
    pub negate: bool,
}

impl Default for Write {
    fn default() -> Self {
        Write {
            color: 7,
            mode: Mode::Overlay,
            pattern: 0xff,
            multiplier: 2,
            negate: false,
        }
    }
}

pub(super) struct Canvas {
    pub pixels: Vec<u8>,
    pub background: u8,
    /// Where in the pattern the next plotted pixel falls.
    step: u32,
    /// Pixel writes left before drawing stops, so no ReGIS string runs unbounded.
    pub budget: u64,
}

impl Canvas {
    pub fn new() -> Self {
        Canvas {
            pixels: vec![UNSET; WIDTH * HEIGHT],
            background: 0,
            step: 0,
            budget: 0,
        }
    }

    pub fn charge(&mut self, units: u64) -> bool {
        let ok = self.budget >= units;
        self.budget = self.budget.saturating_sub(units);
        ok
    }

    pub fn erase(&mut self) {
        if !self.charge((WIDTH * HEIGHT) as u64) {
            return;
        }
        self.pixels.fill(UNSET);
    }

    /// Restarts the pattern (each vector, circle and fill starts at its first bit).
    pub fn restart_pattern(&mut self) {
        self.step = 0;
    }

    /// One pixel under `w`; outside the bitmap it is clipped.
    pub fn plot(&mut self, x: i32, y: i32, w: &Write) {
        let bit = (self.step / w.multiplier.max(1) as u32) % 8;
        self.step = self.step.wrapping_add(1);
        if !self.charge(1) || x < 0 || y < 0 || x as usize >= WIDTH || y as usize >= HEIGHT {
            return;
        }
        let on = (w.pattern >> (7 - bit) & 1 == 1) != w.negate;
        let p = &mut self.pixels[y as usize * WIDTH + x as usize];
        match (w.mode, on) {
            (Mode::Erase, _) => *p = UNSET,
            (Mode::Overlay | Mode::Replace, true) => *p = w.color,
            (Mode::Replace, false) => *p = self.background,
            (Mode::Complement, true) => {
                *p = if *p == UNSET {
                    0xf ^ self.background
                } else {
                    *p ^ 0xf
                }
            }
            (Mode::Overlay | Mode::Complement, false) => {}
        }
    }

    /// Bresenham's line, both ends included.
    pub fn line(&mut self, (x0, y0): (i32, i32), (x1, y1): (i32, i32), w: &Write) {
        let (dx, dy) = ((x1 - x0).abs(), -(y1 - y0).abs());
        let (sx, sy) = (if x0 < x1 { 1 } else { -1 }, if y0 < y1 { 1 } else { -1 });
        let (mut x, mut y, mut err) = (x0, y0, dx + dy);
        // Lines far outside the bitmap are clipped by length, not walked.
        let limit = (WIDTH + HEIGHT) as i64 * 4;
        for _ in 0..=((dx - dy) as i64).min(limit) {
            self.plot(x, y, w);
            if self.budget == 0 || (x == x1 && y == y1) {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x += sx;
            }
            if e2 <= dx {
                err += dx;
                y += sy;
            }
        }
    }

    /// Fills a polygon (even-odd) with `w`, scan line by scan line.
    pub fn fill(&mut self, points: &[(i32, i32)], w: &Write) {
        if points.len() < 2 {
            return;
        }
        let top = points.iter().map(|p| p.1).min().unwrap_or(0).max(0);
        let bottom = points
            .iter()
            .map(|p| p.1)
            .max()
            .unwrap_or(0)
            .min(HEIGHT as i32 - 1);
        let mut xs = Vec::new();
        for y in top..=bottom {
            if !self.charge(points.len() as u64) {
                return;
            }
            xs.clear();
            for (i, &(x0, y0)) in points.iter().enumerate() {
                let (x1, y1) = points[(i + 1) % points.len()];
                if (y0 <= y) != (y1 <= y) {
                    let t = (y - y0) as f64 / (y1 - y0) as f64;
                    xs.push((x0 as f64 + t * (x1 - x0) as f64).round() as i32);
                }
            }
            xs.sort_unstable();
            for pair in xs.chunks(2) {
                if let [a, b] = *pair {
                    for x in a.max(0)..=b.min(WIDTH as i32 - 1) {
                        self.plot(x, y, w);
                    }
                }
            }
        }
    }

    /// Moves the bitmap by (dx, dy); what comes in is unset.
    pub fn scroll(&mut self, dx: i32, dy: i32) {
        if !self.charge((WIDTH * HEIGHT) as u64) {
            return;
        }
        let old = std::mem::replace(&mut self.pixels, vec![UNSET; WIDTH * HEIGHT]);
        for y in 0..HEIGHT as i32 {
            let sy = y - dy;
            if !(0..HEIGHT as i32).contains(&sy) {
                continue;
            }
            for x in 0..WIDTH as i32 {
                let sx = x - dx;
                if (0..WIDTH as i32).contains(&sx) {
                    self.pixels[y as usize * WIDTH + x as usize] =
                        old[sy as usize * WIDTH + sx as usize];
                }
            }
        }
    }
}

crate::snapshot::tags!(Mode {
    Overlay,
    Replace,
    Erase,
    Complement
});
crate::snapshot::record!(
    Write {
        color,
        mode,
        pattern,
        multiplier,
        negate
    },
    |v| v.color < 16 && (1..=16).contains(&v.multiplier)
);
crate::snapshot::record!(
    Canvas {
        pixels,
        background,
        step,
        budget
    },
    |v| v.pixels.len() == WIDTH * HEIGHT
        && v.background < 16
        && v.pixels.iter().all(|p| *p == UNSET || *p < 16)
        && v.budget <= super::PIXEL_BUDGET
);
