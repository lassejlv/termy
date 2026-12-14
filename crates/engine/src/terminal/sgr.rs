//! SGR: select graphic rendition, and its DECRQSS report.

use std::fmt::Write;

use super::Terminal;
use super::cursor::PenCell;
use crate::parser::{Params, ParamsIter};
use crate::style::{Attrs, Color, Style, StyleId, Underline};

/// Results of recent SGR sequences: (style id before, parameters) -> (style, id)
/// after. Colored output repeats a handful of sequences, and a hit skips both
/// applying the parameters and interning the style. Only ids below 2^16 are
/// cached, so an id fits the key beside the parameters. Cleared when ids are
/// collected.
#[derive(Clone, Debug)]
pub(super) struct SgrCache {
    slots: [(u64, Style, u16); 64],
}

impl Default for SgrCache {
    fn default() -> Self {
        SgrCache {
            slots: [(0, Style::default(), 0); 64],
        }
    }
}

impl SgrCache {
    /// Cache key, when the parameters and the id fit; never 0, which empty slots hold.
    fn key(before: StyleId, params: &Params) -> Option<u64> {
        let before = u16::try_from(before.0).ok()?;
        Some(params.packed()? | (before as u64) << 48)
    }

    /// Folds the bytes of the key (each parameter and the style id) without a
    /// multiply: each SGR waits on the previous one's id.
    #[inline]
    fn slot(key: u64) -> usize {
        let fold = key ^ key >> 32;
        let fold = fold ^ fold >> 16;
        ((fold ^ fold >> 8) & 63) as usize
    }

    fn get(&self, key: u64) -> Option<(Style, StyleId)> {
        let (k, style, id) = self.slots[Self::slot(key)];
        (k == key).then_some((style, StyleId(id as u32)))
    }

    fn put(&mut self, key: u64, style: Style, id: StyleId) {
        if let Ok(id) = u16::try_from(id.0) {
            self.slots[Self::slot(key)] = (key, style, id);
        }
    }
}

impl Terminal {
    pub(super) fn sgr(&mut self, params: &Params) {
        // A plain reset needs neither the cache nor the previous style.
        if self.cursor.pen.link == 0 && params.plain_reset() {
            self.cursor.pen.style = Style::default();
            self.cursor.pen.id = PenCell::new(StyleId::DEFAULT, self.cursor.pen.flags());
            return;
        }
        let before = self.pen_style();
        let key = SgrCache::key(before, params);
        if let Some((style, id)) = key.and_then(|key| self.sgr_cache.get(key)) {
            self.cursor.pen.style = style;
            self.cursor.pen.id = PenCell::new(id, self.cursor.pen.flags());
            return;
        }
        let style = self.cursor.pen.style;
        apply(&mut self.cursor.pen.style, params);
        if self.cursor.pen.style != style {
            self.cursor.pen.id = PenCell::NONE;
        }
        if let Some(key) = key {
            let id = self.pen_style();
            self.sgr_cache.put(key, self.cursor.pen.style, id);
        }
    }
}

fn apply(style: &mut Style, params: &Params) {
    if params.is_empty() {
        *style = Style::default();
        return;
    }
    let mut groups = params.iter();
    while let Some(group) = groups.next() {
        if group.len() > 1 && !matches!(group[0], 4 | 38 | 48 | 58) {
            continue;
        }
        let a = &mut style.attrs;
        match group[0] {
            0 => *style = Style::default(),
            1 => a.set(Attrs::BOLD, true),
            2 => a.set(Attrs::FAINT, true),
            3 => a.set(Attrs::ITALIC, true),
            4 if group.len() <= 2 => a.set_underline(match group.get(1) {
                Some(0) if groups.omitted(1) => Underline::Single,
                None | Some(1) => Underline::Single,
                Some(0) => Underline::None,
                Some(2) => Underline::Double,
                Some(3) => Underline::Curly,
                Some(4) => Underline::Dotted,
                Some(5) => Underline::Dashed,
                Some(_) => continue,
            }),
            5 | 6 => a.set(Attrs::BLINK, true),
            7 => a.set(Attrs::INVERSE, true),
            8 => a.set(Attrs::INVISIBLE, true),
            9 => a.set(Attrs::STRIKE, true),
            21 => a.set_underline(Underline::Double),
            22 => {
                a.set(Attrs::BOLD, false);
                a.set(Attrs::FAINT, false);
            }
            23 => a.set(Attrs::ITALIC, false),
            24 => a.set_underline(Underline::None),
            25 => a.set(Attrs::BLINK, false),
            27 => a.set(Attrs::INVERSE, false),
            28 => a.set(Attrs::INVISIBLE, false),
            29 => a.set(Attrs::STRIKE, false),
            53 => a.set(Attrs::OVERLINE, true),
            55 => a.set(Attrs::OVERLINE, false),
            n @ 30..=37 => style.fg = Color::Indexed((n - 30) as u8),
            n @ 40..=47 => style.bg = Color::Indexed((n - 40) as u8),
            n @ 90..=97 => style.fg = Color::Indexed((n - 90 + 8) as u8),
            n @ 100..=107 => style.bg = Color::Indexed((n - 100 + 8) as u8),
            38 => style.fg = extended(group, &mut groups).unwrap_or(style.fg),
            48 => style.bg = extended(group, &mut groups).unwrap_or(style.bg),
            58 => {
                style.underline_color =
                    extended(group, &mut groups).unwrap_or(style.underline_color)
            }
            39 => style.fg = Color::Default,
            49 => style.bg = Color::Default,
            59 => style.underline_color = Color::Default,
            _ => {}
        }
    }
}

/// Extended color after 38/48/58: colon form inside `group` (`38:5:n`, `38:2:cs:r:g:b`,
/// `38:2:r:g:b`), or semicolon form taking the following groups (`38;5;n`, `38;2;r;g;b`).
fn extended(group: &[u32], groups: &mut ParamsIter<'_>) -> Option<Color> {
    let byte = |v: u32| u8::try_from(v).ok();
    // A semicolon may introduce a whole colon group (38;2:r:g:b).
    let spec = if group.len() > 1 {
        &group[1..]
    } else {
        groups.next()?
    };
    let rgb = |r, g, b| Some(Color::Rgb(byte(r)?, byte(g)?, byte(b)?));
    match spec {
        [5, n] if !groups.omitted(1) => byte(*n).map(Color::Indexed),
        [2, r, g, b] | [2, _, r, g, b] if !groups.omitted(3) => rgb(*r, *g, *b),
        [kind] if group.len() == 1 => {
            let mut next = || {
                let v = groups.next()?;
                (v.len() == 1 && !groups.omitted(1)).then_some(v[0])
            };
            match kind {
                5 => byte(next()?).map(Color::Indexed),
                2 => {
                    let (r, g, b) = (next(), next(), next());
                    rgb(r?, g?, b?)
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// SGR parameters that reproduce `style` from the default, starting with `0`.
pub(super) fn describe(style: &Style) -> String {
    let mut out = String::from("0");
    let a = style.attrs;
    for (flag, code) in [
        (Attrs::BOLD, 1),
        (Attrs::FAINT, 2),
        (Attrs::ITALIC, 3),
        (Attrs::BLINK, 5),
        (Attrs::INVERSE, 7),
        (Attrs::INVISIBLE, 8),
        (Attrs::STRIKE, 9),
        (Attrs::OVERLINE, 53),
    ] {
        if a.contains(flag) {
            let _ = write!(out, ";{code}");
        }
    }
    match a.underline() {
        Underline::None => {}
        Underline::Single => out.push_str(";4"),
        u => {
            let _ = write!(out, ";4:{}", u as u8);
        }
    }
    color(&mut out, style.fg, 30, 90, 38);
    color(&mut out, style.bg, 40, 100, 48);
    color(&mut out, style.underline_color, 0, 0, 58);
    out
}

fn color(out: &mut String, color: Color, base: u16, bright: u16, extended: u16) {
    match color {
        Color::Default => {}
        Color::Indexed(i) if i < 8 && base != 0 => {
            let _ = write!(out, ";{}", base + i as u16);
        }
        Color::Indexed(i) if i < 16 && bright != 0 => {
            let _ = write!(out, ";{}", bright + i as u16 - 8);
        }
        Color::Indexed(i) => {
            let _ = write!(out, ";{extended}:5:{i}");
        }
        Color::Rgb(r, g, b) => {
            let _ = write!(out, ";{extended}:2::{r}:{g}:{b}");
        }
    }
}
