//! Terminal colours as Rune draws them: a cell's style through the palette and inverse video,
//! then sRGB bytes to Rune's linear colour.

use std::sync::LazyLock;

use rune::Color;
use termy_engine::{Attrs, Color as Ink, Palette, Rgb, Style};

/// sRGB byte to linear light, once per process.
static LINEAR: LazyLock<[f32; 256]> =
    LazyLock::new(|| std::array::from_fn(|i| rune::color::srgb_decode(i as f32 / 255.0)));

/// `a` moved `t` of the way to `b`.
pub fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let m = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8;
    Rgb::new(m(a.r, b.r), m(a.g, b.g), m(a.b, b.b))
}

pub fn color(c: Rgb) -> Color {
    let l = &*LINEAR;
    Color {
        r: l[c.r as usize],
        g: l[c.g as usize],
        b: l[c.b as usize],
        a: 1.0,
    }
}

pub fn ink(pal: &Palette, c: Ink, default: Rgb) -> Rgb {
    match c {
        Ink::Default => default,
        Ink::Indexed(i) => pal.colors[i as usize],
        Ink::Rgb(r, g, b) => Rgb::new(r, g, b),
    }
}

/// The colour behind every cell that has no background of its own: the palette's background,
/// or its foreground while the whole screen is in reverse video (DECSCNM).
pub fn window_bg(pal: &Palette, reverse: bool) -> Rgb {
    if reverse {
        pal.foreground
    } else {
        pal.background
    }
}

/// A cell's foreground and background after the palette, SGR 7 and DECSCNM.
pub fn resolve(style: &Style, pal: &Palette, reverse: bool) -> (Rgb, Rgb) {
    let fg = ink(pal, style.fg, pal.foreground);
    let bg = ink(pal, style.bg, pal.background);
    if style.attrs.contains(Attrs::INVERSE) != reverse {
        (bg, fg)
    } else {
        (fg, bg)
    }
}
