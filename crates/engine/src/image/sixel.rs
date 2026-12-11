//! Sixel decoding (DCS P1;P2;P3 q ... ST) into RGBA, fed as the data arrives: raster attributes,
//! 1024 color registers set in RGB or DEC HLS, repeats, graphics carriage return and new line.
//! The image grows as it is drawn, never past the size and byte limits; pixels outside them are
//! dropped. Pixel aspect ratios are ignored (pixels are square), as in foot and WezTerm.

const REGISTERS: usize = 1024;

/// The VT340 palette for the first 16 registers, in percent (xterm's defaults).
const VT340: [[u8; 3]; 16] = [
    [0, 0, 0],
    [20, 20, 80],
    [80, 13, 13],
    [20, 80, 20],
    [80, 20, 80],
    [20, 80, 80],
    [80, 80, 20],
    [53, 53, 53],
    [26, 26, 26],
    [33, 33, 60],
    [60, 26, 26],
    [33, 60, 33],
    [60, 33, 60],
    [33, 60, 60],
    [60, 60, 33],
    [80, 80, 80],
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Data,
    /// `!` read; parameters collect the count.
    Repeat,
    /// `#` read.
    Color,
    /// `"` read.
    Raster,
}

/// A sixel image being decoded.
#[derive(Debug)]
pub struct Sixel {
    palette: Box<[u32; REGISTERS]>,
    register: usize,
    transparent: bool,
    state: State,
    params: [u32; 5],
    nparams: usize,
    /// Pixel column of the next sixel, and top row of the current band.
    x: u32,
    y: u32,
    /// Size drawn or declared so far.
    width: u32,
    height: u32,
    /// Packed RGBA (`u32::from_le_bytes([r, g, b, a])`), `stride` pixels per row; 0 is unset.
    pixels: Vec<u32>,
    stride: u32,
    max_side: u32,
    max_bytes: usize,
}

/// A finished sixel image.
#[derive(Debug)]
pub struct Decoded {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

fn rgb_percent(r: u32, g: u32, b: u32) -> u32 {
    let c = |v: u32| ((v.min(100) * 255 + 50) / 100) as u8;
    u32::from_le_bytes([c(r), c(g), c(b), 255])
}

/// DEC HLS (hue 0 is blue, 120 red, 240 green) in degrees and percent, as xterm converts it.
fn hls(h: u32, l: u32, s: u32) -> u32 {
    if s == 0 {
        return rgb_percent(l, l, l);
    }
    let h = (h as i32 - 120).rem_euclid(360);
    let (lv, sv) = (l as f64 / 100.0, s as f64 / 100.0);
    let hs = ((h % 120) - 60).abs();
    let c = (1.0 - (2.0 * lv - 1.0).abs()) * sv;
    let x = (60 - hs) as f64 / 60.0 * c;
    let m = lv - 0.5 * c;
    let (r, g, b) = match h / 60 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let pct = |v: f64| ((v + m) * 100.0 + 0.5).clamp(0.0, 100.0) as u32;
    rgb_percent(pct(r), pct(g), pct(b))
}

impl Sixel {
    pub(super) fn restore_limit(&mut self, budget: usize) -> crate::snapshot::Result<()> {
        use crate::snapshot::{check, limit};
        self.max_bytes = budget;
        self.max_side = super::MAX_SIDE;
        limit(self.pixels.len() <= budget / 4)?;
        check(
            self.register < REGISTERS
                && self.nparams <= self.params.len()
                && self.params.iter().all(|&p| p <= 1 << 20)
                && self.width <= self.stride
                && self.stride <= self.max_side
                && self.height <= self.max_side
                && self.pixels.len() >= (self.stride * self.height) as usize
                && self.pixels.len() <= (self.stride * self.max_side) as usize
                && self
                    .pixels
                    .len()
                    .is_multiple_of(self.stride.max(1) as usize),
        )
    }

    /// Starts an image for DCS parameters `P2` (1 = unset pixels stay transparent) within the
    /// given limits.
    pub fn new(p2: u16, max_side: u32, max_bytes: usize) -> Self {
        let mut palette = Box::new([u32::from_le_bytes([0, 0, 0, 255]); REGISTERS]);
        for (slot, [r, g, b]) in palette.iter_mut().zip(VT340) {
            *slot = rgb_percent(r as u32, g as u32, b as u32);
        }
        Sixel {
            palette,
            register: 3,
            transparent: p2 == 1,
            state: State::Data,
            params: [0; 5],
            nparams: 0,
            x: 0,
            y: 0,
            width: 0,
            height: 0,
            pixels: Vec::new(),
            stride: 0,
            max_side,
            max_bytes,
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        for &b in bytes {
            if self.state != State::Data {
                match b {
                    b'0'..=b'9' => {
                        self.nparams = self.nparams.max(1);
                        let p = &mut self.params[self.nparams - 1];
                        *p = (*p * 10 + (b - b'0') as u32).min(1 << 20);
                        continue;
                    }
                    b';' => {
                        self.nparams = (self.nparams.max(1) + 1).min(self.params.len());
                        continue;
                    }
                    b'?'..=b'~' if self.state == State::Repeat => {
                        self.state = State::Data;
                        self.draw(b - b'?', self.params[0].max(1));
                        continue;
                    }
                    _ => self.finish_params(),
                }
            }
            match b {
                b'?'..=b'~' => self.draw(b - b'?', 1),
                b'!' => self.begin(State::Repeat),
                b'#' => self.begin(State::Color),
                b'"' => self.begin(State::Raster),
                b'$' => self.x = 0,
                b'-' => {
                    self.x = 0;
                    self.y = self.y.saturating_add(6);
                }
                _ => {}
            }
        }
    }

    fn begin(&mut self, state: State) {
        self.state = state;
        self.params = [0; 5];
        self.nparams = 0;
    }

    /// Applies the color or raster command whose parameters just ended.
    fn finish_params(&mut self) {
        let state = std::mem::replace(&mut self.state, State::Data);
        let p = self.params;
        match state {
            State::Color if self.nparams >= 1 => {
                let register = p[0] as usize % REGISTERS;
                if self.nparams >= 5 {
                    match p[1] {
                        1 if p[2] <= 360 && p[3] <= 100 && p[4] <= 100 => {
                            self.palette[register] = hls(p[2], p[3], p[4])
                        }
                        2 if p[2] <= 100 && p[3] <= 100 && p[4] <= 100 => {
                            self.palette[register] = rgb_percent(p[2], p[3], p[4])
                        }
                        _ => {}
                    }
                }
                self.register = register;
            }
            State::Raster if self.nparams >= 4 => {
                let (w, h) = (p[2].min(self.max_side), p[3].min(self.max_side));
                if self.fits(w.max(self.width), h.max(self.height)) {
                    self.width = self.width.max(w);
                    self.height = self.height.max(h);
                    self.grow(w, h);
                }
            }
            _ => {}
        }
    }

    fn fits(&self, w: u32, h: u32) -> bool {
        w as u64 * h as u64 * 4 <= self.max_bytes as u64
    }

    /// Paints the set bits of `sixel` in `count` columns from the current position.
    fn draw(&mut self, sixel: u8, count: u32) {
        let x0 = self.x;
        self.x = self.x.saturating_add(count);
        if sixel == 0 || x0 >= self.max_side || self.y >= self.max_side {
            return;
        }
        let x1 = self.x.min(self.max_side);
        let bottom = (self.y + 6).min(self.max_side);
        if !self.fits(x1.max(self.width), bottom.max(self.height)) {
            return;
        }
        self.grow(x1, bottom);
        let color = self.palette[self.register];
        let mut drawn_bottom = 0;
        for bit in 0..6 {
            let y = self.y + bit;
            if sixel & (1 << bit) == 0 || y >= bottom {
                continue;
            }
            let row = (y * self.stride) as usize;
            self.pixels[row + x0 as usize..row + x1 as usize].fill(color);
            drawn_bottom = y + 1;
        }
        self.width = self.width.max(x1);
        self.height = self.height.max(drawn_bottom);
    }

    /// Makes room for at least `w` x `h` pixels besides what is drawn or declared, doubling so
    /// repeated growth stays linear, or taking just enough when doubling would not fit.
    fn grow(&mut self, w: u32, h: u32) {
        let (w, h) = (w.max(self.width), h.max(self.height));
        let rows = self.pixels.len() as u32 / self.stride.max(1);
        if w <= self.stride && h <= rows {
            return;
        }
        let doubled = (
            if w > self.stride {
                w.max(self.stride * 2).min(self.max_side)
            } else {
                self.stride
            },
            if h > rows {
                h.max(rows * 2).min(self.max_side)
            } else {
                rows
            },
        );
        let (stride, rows_new) = if self.fits(doubled.0, doubled.1) {
            doubled
        } else {
            (w, h)
        };
        let mut pixels = vec![0u32; stride as usize * rows_new as usize];
        if self.stride > 0 {
            let keep = self.stride.min(stride) as usize;
            let old_rows = self.pixels.chunks_exact(self.stride as usize);
            for (y, old) in old_rows.take(rows_new as usize).enumerate() {
                let at = y * stride as usize;
                pixels[at..at + keep].copy_from_slice(&old[..keep]);
            }
        }
        self.pixels = pixels;
        self.stride = stride;
    }

    /// The image drawn so far, or `None` when nothing was drawn or declared.
    pub fn finish(mut self) -> Option<Decoded> {
        self.finish_params();
        if self.width == 0 || self.height == 0 {
            return None;
        }
        let background = if self.transparent { 0 } else { self.palette[0] };
        let mut rgba = Vec::with_capacity(self.width as usize * self.height as usize * 4);
        for y in 0..self.height {
            let row = (y * self.stride) as usize;
            for &px in &self.pixels[row..row + self.width as usize] {
                let px = if px == 0 { background } else { px };
                rgba.extend_from_slice(&px.to_le_bytes());
            }
        }
        Some(Decoded {
            width: self.width,
            height: self.height,
            rgba,
        })
    }
}

crate::snapshot::tags!(State {
    Data,
    Repeat,
    Color,
    Raster
});
crate::snapshot::record!(Sixel {palette, register, transparent, state, params, nparams,
    x, y, width, height, pixels, stride} default {max_side, max_bytes});
