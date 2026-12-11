//! The built-in color themes `[theme] name` selects.
//!
//! Termy's themes from before the rewrite come first and keep their exact colors, so existing
//! configs look as before: `termy`, `termy-light` and its earlier built-ins (`themes/termy.tsv`),
//! then 818 themes from iTerm2-Color-Schemes (`themes/collection.tsv`, MIT, see
//! `themes/collection-LICENSE`). One theme per line: id, display name, background, foreground,
//! cursor and the 16 ANSI colors as hex. [`THEMES`] adds the themes the rewrite chose; an id the
//! old set already has keeps the old colors. Names match in any spelling `normalize` accepts.

use super::{Theme, hex};
use crate::Rgb;

const TERMY: &str = include_str!("themes/termy.tsv");
const COLLECTION: &str = include_str!("themes/collection.tsv");

/// The themes added in the rewrite, by name. Ids the TSV themes also have use those colors.
pub const THEMES: &[(&str, Theme)] = &[
    (
        "tokyo-night",
        theme(
            0xc0caf5,
            0x1a1b26,
            0xc0caf5,
            0x33467c,
            [
                0x15161e, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff,
                0xa9b1d6, //
                0x414868, 0xff899d, 0x9fe044, 0xfaba4a, 0x8db0ff, 0xc7a9ff, 0xa4daff, 0xc0caf5,
            ],
        ),
    ),
    (
        "catppuccin-mocha",
        theme(
            0xcdd6f4,
            0x1e1e2e,
            0xf5e0dc,
            0x585b70,
            [
                0x45475a, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5,
                0xbac2de, //
                0x585b70, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xa6adc8,
            ],
        ),
    ),
    (
        "catppuccin-latte",
        theme(
            0x4c4f69,
            0xeff1f5,
            0xdc8a78,
            0xacb0be,
            [
                0x5c5f77, 0xd20f39, 0x40a02b, 0xdf8e1d, 0x1e66f5, 0xea76cb, 0x179299,
                0xacb0be, //
                0x6c6f85, 0xd20f39, 0x40a02b, 0xdf8e1d, 0x1e66f5, 0xea76cb, 0x179299, 0xbcc0cc,
            ],
        ),
    ),
    (
        "gruvbox-dark",
        theme(
            0xebdbb2,
            0x282828,
            0xebdbb2,
            0x504945,
            [
                0x282828, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a,
                0xa89984, //
                0x928374, 0xfb4934, 0xb8bb26, 0xfabd2f, 0x83a598, 0xd3869b, 0x8ec07c, 0xebdbb2,
            ],
        ),
    ),
    (
        "nord",
        theme(
            0xd8dee9,
            0x2e3440,
            0xd8dee9,
            0x434c5e,
            [
                0x3b4252, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x88c0d0,
                0xe5e9f0, //
                0x4c566a, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x8fbcbb, 0xeceff4,
            ],
        ),
    ),
    (
        "solarized-light",
        theme(
            0x657b83,
            0xfdf6e3,
            0x586e75,
            0xeee8d5,
            [
                0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198,
                0xeee8d5, //
                0x002b36, 0xcb4b16, 0x586e75, 0x657b83, 0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3,
            ],
        ),
    ),
    (
        "one-dark",
        theme(
            0xabb2bf,
            0x282c34,
            0x528bff,
            0x3e4451,
            [
                0x282c34, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2,
                0xabb2bf, //
                0x5c6370, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xffffff,
            ],
        ),
    ),
];

impl Theme {
    /// The built-in theme called `name` (`Tokyo_Night`, `tokyo night` and `tokyo-night` are
    /// the same; `shell-decide` is not a theme but a light/dark pair, see [`shell_decide`]).
    pub fn named(name: &str) -> Option<Theme> {
        let id = normalize(name);
        let id = if id == "termylight" {
            "termy-light".to_owned()
        } else {
            id
        };
        TERMY
            .lines()
            .chain(COLLECTION.lines())
            .find(|line| line.split('\t').next() == Some(id.as_str()))
            .and_then(parse_row)
            .or_else(|| THEMES.iter().find(|(n, _)| *n == id).map(|(_, t)| *t))
    }
}

/// Every built-in theme id with its display name: Termy's own and earlier ones, the rewrite's
/// additions, then the collection.
pub fn theme_names() -> impl Iterator<Item = (&'static str, &'static str)> {
    fn rows(tsv: &'static str) -> impl Iterator<Item = (&'static str, &'static str)> {
        tsv.lines().filter_map(|line| {
            let mut fields = line.split('\t');
            Some((fields.next()?, fields.next()?))
        })
    }
    let added = THEMES
        .iter()
        .filter(|(id, _)| {
            !rows(TERMY)
                .chain(rows(COLLECTION))
                .any(|(old, _)| old == *id)
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|(id, _)| (*id, *id));
    rows(TERMY).chain(added).chain(rows(COLLECTION))
}

/// The old `shell-decide` theme: Termy Light under a light system appearance, Termy otherwise.
pub fn shell_decide() -> (Theme, Theme) {
    let named = |name| Theme::named(name).expect("built in");
    (named("termy-light"), named("termy"))
}

/// Lowercases and turns runs of `-`, `_` and spaces into one `-`; `+` becomes `-plus`; other
/// characters are dropped (as Termy always matched theme names).
pub fn normalize(name: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in name.trim().chars().map(|c| c.to_ascii_lowercase()) {
        match c {
            'a'..='z' | '0'..='9' => {
                out.push(c);
                dash = false;
            }
            '-' | '_' | ' ' if !out.is_empty() && !dash => {
                out.push('-');
                dash = true;
            }
            '+' => {
                if !out.is_empty() && !dash {
                    out.push('-');
                }
                out.push_str("plus");
                dash = false;
            }
            _ => {}
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// A TSV row as a theme. Its selection color is the foreground at 30% over the background.
fn parse_row(line: &str) -> Option<Theme> {
    let mut colors = line
        .split('\t')
        .skip(2)
        .map(|h| u32::from_str_radix(h, 16).ok().map(hex));
    let mut next = || colors.next().flatten();
    let (background, foreground, cursor) = (next()?, next()?, next()?);
    let mut palette = [Rgb::default(); 16];
    for slot in &mut palette {
        *slot = next()?;
    }
    let mix = |a: u8, b: u8| ((u16::from(a) * 7 + u16::from(b) * 3 + 5) / 10) as u8;
    let selection = Rgb::new(
        mix(background.r, foreground.r),
        mix(background.g, foreground.g),
        mix(background.b, foreground.b),
    );
    Some(Theme {
        foreground,
        background,
        cursor,
        selection,
        palette,
    })
}

const fn theme(
    foreground: u32,
    background: u32,
    cursor: u32,
    selection: u32,
    colors: [u32; 16],
) -> Theme {
    let mut palette = [hex(0); 16];
    let mut i = 0;
    while i < 16 {
        palette[i] = hex(colors[i]);
        i += 1;
    }
    Theme {
        foreground: hex(foreground),
        background: hex(background),
        cursor: hex(cursor),
        selection: hex(selection),
        palette,
    }
}
