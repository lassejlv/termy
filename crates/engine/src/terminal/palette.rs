//! Color palette and color specifications (xterm's `rgb:` and `#` forms, kitty's `rgbi:`).

/// A 24-bit color.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

checkpoint!(Rgb { r, g, b });

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Rgb { r, g, b }
    }
}

/// The 256 indexed colors, the default foreground, background and cursor colors, and the
/// rest of xterm's and kitty's settable colors. `None` means dynamic: the renderer's choice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Palette {
    pub colors: [Rgb; 256],
    pub foreground: Rgb,
    pub background: Rgb,
    /// `None`: draw the cursor in the cell's foreground color.
    pub cursor: Option<Rgb>,
    /// Text under a block cursor (kitty `cursor_text`); `None`: the cell's background.
    pub cursor_text: Option<Rgb>,
    /// Selected text (OSC 17 and 19, kitty `selection_*`); `None`: reverse video.
    pub selection_background: Option<Rgb>,
    pub selection_foreground: Option<Rgb>,
    /// xterm's special colors for bold, underlined, blinking, reverse and italic text
    /// (OSC 5, OSC 4 256-260); `None`: not used.
    pub special: [Option<Rgb>; 5],
    /// Which special colors are in use (OSC 6 / 106, xterm's colorBDMode ... colorITMode):
    /// bit `i` for `special[i]`, all on by default; bit 5 is colorAttrMode, a special color
    /// overriding the cell's SGR color (off by default).
    pub special_modes: u8,
    /// kitty's visual bell color.
    pub visual_bell: Option<Rgb>,
    /// xterm's pointer (OSC 13/14) and Tektronix (OSC 15/16/18) colors: kept so queries
    /// answer what a program set.
    pub pointer_foreground: Option<Rgb>,
    pub pointer_background: Option<Rgb>,
    pub tek_foreground: Option<Rgb>,
    pub tek_background: Option<Rgb>,
    pub tek_cursor: Option<Rgb>,
}

checkpoint!(Palette {
    colors,
    foreground,
    background,
    cursor,
    cursor_text,
    selection_background,
    selection_foreground,
    special,
    special_modes,
    visual_bell,
    pointer_foreground,
    pointer_background,
    tek_foreground,
    tek_background,
    tek_cursor
});

const ANSI: [Rgb; 16] = [
    Rgb::new(0x00, 0x00, 0x00),
    Rgb::new(0xcd, 0x00, 0x00),
    Rgb::new(0x00, 0xcd, 0x00),
    Rgb::new(0xcd, 0xcd, 0x00),
    Rgb::new(0x00, 0x00, 0xee),
    Rgb::new(0xcd, 0x00, 0xcd),
    Rgb::new(0x00, 0xcd, 0xcd),
    Rgb::new(0xe5, 0xe5, 0xe5),
    Rgb::new(0x7f, 0x7f, 0x7f),
    Rgb::new(0xff, 0x00, 0x00),
    Rgb::new(0x00, 0xff, 0x00),
    Rgb::new(0xff, 0xff, 0x00),
    Rgb::new(0x5c, 0x5c, 0xff),
    Rgb::new(0xff, 0x00, 0xff),
    Rgb::new(0x00, 0xff, 0xff),
    Rgb::new(0xff, 0xff, 0xff),
];

impl Default for Palette {
    /// xterm's colors: 16 ANSI colors, the 6x6x6 cube and a 24-step gray ramp.
    fn default() -> Self {
        let mut colors = [Rgb::default(); 256];
        colors[..16].copy_from_slice(&ANSI);
        let level = |v: usize| if v == 0 { 0 } else { (55 + v * 40) as u8 };
        for i in 0..216 {
            colors[16 + i] = Rgb::new(level(i / 36), level(i / 6 % 6), level(i % 6));
        }
        for i in 0..24 {
            let v = (8 + i * 10) as u8;
            colors[232 + i] = Rgb::new(v, v, v);
        }
        Palette {
            colors,
            foreground: Rgb::new(0xe5, 0xe5, 0xe5),
            background: Rgb::new(0, 0, 0),
            cursor: None,
            cursor_text: None,
            selection_background: None,
            selection_foreground: None,
            special: [None; 5],
            special_modes: 0x1f,
            visual_bell: None,
            pointer_foreground: None,
            pointer_background: None,
            tek_foreground: None,
            tek_background: None,
            tek_cursor: None,
        }
    }
}

/// Parses `rgb:r/g/b` (1-4 hex digits per channel), `#rgb`, `#rrggbb`, `#rrrgggbbb`,
/// `#rrrrggggbbbb` or `rgbi:r/g/b` (0.0-1.0 each, clipped), ignoring a kitty `@alpha`
/// suffix. X11 color names are not known.
pub(super) fn parse_color(spec: &[u8]) -> Option<Rgb> {
    let spec = std::str::from_utf8(spec).ok()?;
    let spec = spec.split_once('@').map_or(spec, |(color, _)| color);
    if let Some(rest) = spec.strip_prefix("rgbi:") {
        let mut parts = rest.split('/');
        let mut channel = || {
            let v: f32 = parts.next()?.parse().ok()?;
            v.is_finite()
                .then(|| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
        };
        let rgb = Rgb::new(channel()?, channel()?, channel()?);
        return parts.next().is_none().then_some(rgb);
    }
    if let Some(rest) = spec.strip_prefix("rgb:") {
        let mut parts = rest.split('/');
        let mut channel = || scale(parts.next()?);
        let rgb = Rgb::new(channel()?, channel()?, channel()?);
        return parts.next().is_none().then_some(rgb);
    }
    let hex = spec.strip_prefix('#')?;
    if hex.is_empty()
        || hex.len() % 3 != 0
        || hex.len() > 12
        || !hex.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    let n = hex.len() / 3;
    // In `#` forms the digits are the high bits of each channel.
    let channel = |i: usize| -> Option<u8> {
        let digits = &hex[i * n..(i + 1) * n];
        let v = u16::from_str_radix(digits, 16).ok()? as u32;
        Some(match n {
            1 => v << 4,
            2 => v,
            3 => v >> 4,
            _ => v >> 8,
        } as u8)
    };
    Some(Rgb::new(channel(0)?, channel(1)?, channel(2)?))
}

/// Scales a 1-4 digit hex channel to 8 bits.
fn scale(digits: &str) -> Option<u8> {
    if digits.is_empty() || digits.len() > 4 {
        return None;
    }
    let v = u32::from_str_radix(digits, 16).ok()?;
    let max = (1u32 << (4 * digits.len())) - 1;
    Some(((v * 255 + max / 2) / max) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_specs() {
        assert_eq!(parse_color(b"rgb:ff/80/00"), Some(Rgb::new(255, 128, 0)));
        assert_eq!(parse_color(b"rgb:f/8/0"), Some(Rgb::new(255, 136, 0)));
        assert_eq!(
            parse_color(b"rgb:ffff/0000/8080"),
            Some(Rgb::new(255, 0, 128))
        );
        assert_eq!(parse_color(b"#ff8000"), Some(Rgb::new(255, 128, 0)));
        assert_eq!(parse_color(b"#f80"), Some(Rgb::new(0xf0, 0x80, 0)));
        assert_eq!(parse_color(b"#ffff80000000"), Some(Rgb::new(255, 128, 0)));
        assert_eq!(parse_color(b"rgb:ff/80"), None);
        assert_eq!(parse_color(b"rgbi:1/0.5/0"), Some(Rgb::new(255, 128, 0)));
        assert_eq!(parse_color(b"rgbi:2/-1/1e-9"), Some(Rgb::new(255, 0, 0)));
        assert_eq!(parse_color(b"rgbi:nan/0/0"), None);
        assert_eq!(parse_color(b"#ff0000@0.5"), Some(Rgb::new(255, 0, 0)));
        assert_eq!(parse_color(b"red"), None);
        assert_eq!(parse_color(b"#12345"), None);
    }

    #[test]
    fn default_palette_matches_xterm() {
        let p = Palette::default();
        assert_eq!(p.colors[16], Rgb::new(0, 0, 0));
        assert_eq!(p.colors[196], Rgb::new(255, 0, 0));
        assert_eq!(p.colors[231], Rgb::new(255, 255, 255));
        assert_eq!(p.colors[232], Rgb::new(8, 8, 8));
        assert_eq!(p.colors[255], Rgb::new(238, 238, 238));
    }
}
