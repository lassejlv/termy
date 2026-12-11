//! Programs setting, querying and resetting colors: xterm's OSC 4, 5, 10-19, 104, 105 and
//! 110-119, kitty's OSC 21, and the color stack (XTPUSHCOLORS / XTPOPCOLORS /
//! XTREPORTCOLORS, kitty's OSC 30001 / 30101).

use super::Terminal;
use super::base64;
use super::osc::number;
use super::palette::{Palette, Rgb, parse_color};
use crate::parser::Params;

/// Slots of the color stack (xterm's limit).
const STACK: usize = 10;

/// Saved palettes: the stack is `slots[..depth]`; a slot may also be filled directly.
#[derive(Clone, Debug, Default)]
pub(super) struct ColorStack {
    slots: [Option<Box<Palette>>; STACK],
    depth: usize,
}

/// A color an OSC 10-19 or OSC 21 key names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    Index(u8),
    Foreground,
    Background,
    Cursor,
    CursorText,
    SelectionBackground,
    SelectionForeground,
    VisualBell,
    PointerForeground,
    PointerBackground,
    TekForeground,
    TekBackground,
    TekCursor,
    Special(usize),
}

impl Slot {
    /// xterm's dynamic color `n` (OSC 10-19).
    fn dynamic(n: u16) -> Option<Slot> {
        Some(match n {
            10 => Slot::Foreground,
            11 => Slot::Background,
            12 => Slot::Cursor,
            13 => Slot::PointerForeground,
            14 => Slot::PointerBackground,
            15 => Slot::TekForeground,
            16 => Slot::TekBackground,
            17 => Slot::SelectionBackground,
            18 => Slot::TekCursor,
            19 => Slot::SelectionForeground,
            _ => return None,
        })
    }

    /// The color as set; `None` for a dynamic one.
    fn get(self, p: &Palette) -> Option<Rgb> {
        match self {
            Slot::Index(i) => Some(p.colors[i as usize]),
            Slot::Foreground => Some(p.foreground),
            Slot::Background => Some(p.background),
            Slot::Cursor => p.cursor,
            Slot::CursorText => p.cursor_text,
            Slot::SelectionBackground => p.selection_background,
            Slot::SelectionForeground => p.selection_foreground,
            Slot::VisualBell => p.visual_bell,
            Slot::PointerForeground => p.pointer_foreground,
            Slot::PointerBackground => p.pointer_background,
            Slot::TekForeground => p.tek_foreground,
            Slot::TekBackground => p.tek_background,
            Slot::TekCursor => p.tek_cursor,
            Slot::Special(i) => p.special[i],
        }
    }

    /// The color xterm-style queries report: a dynamic one as what it looks like.
    fn shown(self, p: &Palette) -> Rgb {
        self.get(p).unwrap_or(match self {
            Slot::Cursor | Slot::TekCursor => p.cursor.unwrap_or(p.foreground),
            Slot::PointerBackground
            | Slot::TekBackground
            | Slot::SelectionForeground
            | Slot::CursorText => p.background,
            _ => p.foreground,
        })
    }

    /// Sets the color; `None` makes it dynamic where that means something.
    fn set(self, p: &mut Palette, color: Option<Rgb>) {
        match (self, color) {
            (Slot::Index(i), Some(c)) => p.colors[i as usize] = c,
            (Slot::Foreground, Some(c)) => p.foreground = c,
            (Slot::Background, Some(c)) => p.background = c,
            (Slot::Index(_) | Slot::Foreground | Slot::Background, None) => {}
            (Slot::Cursor, c) => p.cursor = c,
            (Slot::CursorText, c) => p.cursor_text = c,
            (Slot::SelectionBackground, c) => p.selection_background = c,
            (Slot::SelectionForeground, c) => p.selection_foreground = c,
            (Slot::VisualBell, c) => p.visual_bell = c,
            (Slot::PointerForeground, c) => p.pointer_foreground = c,
            (Slot::PointerBackground, c) => p.pointer_background = c,
            (Slot::TekForeground, c) => p.tek_foreground = c,
            (Slot::TekBackground, c) => p.tek_background = c,
            (Slot::TekCursor, c) => p.tek_cursor = c,
            (Slot::Special(i), c) => p.special[i] = c,
        }
    }

    /// The kitty OSC 21 key.
    fn kitty(key: &[u8]) -> Option<Option<Slot>> {
        let slot = match key {
            b"foreground" => Slot::Foreground,
            b"background" => Slot::Background,
            b"selection_background" => Slot::SelectionBackground,
            b"selection_foreground" => Slot::SelectionForeground,
            b"cursor" => Slot::Cursor,
            b"cursor_text" => Slot::CursorText,
            b"visual_bell" => Slot::VisualBell,
            // Known but not kept: per-color background opacity is a renderer feature.
            _ if key
                .strip_prefix(b"transparent_background_color")
                .is_some_and(|n| matches!(n, [b'1'..=b'7'])) =>
            {
                return Some(None);
            }
            _ => Slot::Index(number(key).filter(|&n| n < 256)? as u8),
        };
        Some(Some(slot))
    }
}

fn fields(rest: &[u8]) -> impl Iterator<Item = &[u8]> {
    rest.split(|&b| b == b';')
}

impl Terminal {
    fn colors_changed(&mut self) {
        self.damage.mark_all();
    }

    /// `ESC ] prefix ; rgb:rrrr/gggg/bbbb ST`, as xterm answers.
    fn color_reply(&mut self, prefix: std::fmt::Arguments<'_>, c: Rgb, st: &str) {
        let (r, g, b) = (c.r as u16 * 257, c.g as u16 * 257, c.b as u16 * 257);
        self.reply(format_args!(
            "\x1b]{prefix};rgb:{r:04x}/{g:04x}/{b:04x}{st}"
        ));
    }

    /// OSC 4 ; index ; spec [; index ; spec ...] — indices 256-260 are the special colors.
    pub(super) fn osc_palette(&mut self, rest: &[u8], st: &str) {
        self.indexed_colors(rest, st, 4, |i| match i {
            0..=255 => Some(Slot::Index(i as u8)),
            256..=260 => Some(Slot::Special(i as usize - 256)),
            _ => None,
        });
    }

    /// OSC 1337 SetColors=key=value (iTerm2): `fg`, `bg`, `bold`, `selbg`, `selfg`,
    /// `curbg`, `curfg`, `underline` and the 16 ANSI colors by name; values `rgb`,
    /// `rrggbb`, either after a color space (`srgb:`, `rgb:`, `p3:`, taken as sRGB) or
    /// `i:N` (palette entry N's color now; iTerm2 keeps following it). Its link, match,
    /// badge and tab colors and presets have no counterpart here.
    pub(super) fn iterm_set_colors(&mut self, assignment: &[u8]) {
        const ANSI: [&[u8]; 16] = [
            b"black",
            b"red",
            b"green",
            b"yellow",
            b"blue",
            b"magenta",
            b"cyan",
            b"white",
            b"br_black",
            b"br_red",
            b"br_green",
            b"br_yellow",
            b"br_blue",
            b"br_magenta",
            b"br_cyan",
            b"br_white",
        ];
        let (key, value) = super::osc::split_once(assignment, b'=');
        let slot = match key {
            b"fg" => Slot::Foreground,
            b"bg" => Slot::Background,
            b"bold" => Slot::Special(0),
            b"underline" => Slot::Special(1),
            b"selbg" => Slot::SelectionBackground,
            b"selfg" => Slot::SelectionForeground,
            b"curbg" => Slot::Cursor,
            b"curfg" => Slot::CursorText,
            _ => match ANSI.iter().position(|&name| name == key) {
                Some(i) => Slot::Index(i as u8),
                None => return,
            },
        };
        let color = match value.strip_prefix(b"i:") {
            Some(index) => number(index)
                .filter(|&n| n < 256)
                .map(|n| self.palette.colors[n as usize]),
            None => {
                let hex = match value.iter().position(|&b| b == b':') {
                    Some(i) if matches!(&value[..i], b"srgb" | b"rgb" | b"p3") => &value[i + 1..],
                    _ => value,
                };
                iterm_hex(hex)
            }
        };
        if let Some(color) = color {
            slot.set(&mut self.palette, Some(color));
            self.colors_changed();
        }
    }

    /// OSC 6 / OSC 106 ; c ; f [; c ; f ...]: special color `c` (0-4, 5 colorAttrMode) in use
    /// when `f` isn't 0. iTerm2's `OSC 6 ; 1 ; bg ; ...` is its tab color.
    pub(super) fn osc_special_modes(&mut self, command: u16, rest: &[u8]) {
        if command == 6 && rest.starts_with(b"1;bg;") {
            return self.osc_tab_color(&rest[5..]);
        }
        let mut parts = fields(rest);
        let mut modes = self.palette.special_modes;
        while let (Some(c), Some(f)) = (parts.next(), parts.next()) {
            if let (Some(c @ 0..=5), Some(f)) = (number(c), number(f)) {
                modes = modes & !(1 << c) | u8::from(f != 0) << c;
            }
        }
        if modes != self.palette.special_modes {
            self.palette.special_modes = modes;
            self.colors_changed();
        }
    }

    /// OSC 5 ; index ; spec [...] — special colors 0-4.
    pub(super) fn osc_special_colors(&mut self, rest: &[u8], st: &str) {
        self.indexed_colors(rest, st, 5, |i| {
            (i < 5).then_some(Slot::Special(i as usize))
        });
    }

    fn indexed_colors(
        &mut self,
        rest: &[u8],
        st: &str,
        command: u16,
        slot: fn(u16) -> Option<Slot>,
    ) {
        let mut parts = fields(rest);
        while let (Some(index), Some(spec)) = (parts.next(), parts.next()) {
            let Some((index, slot)) = number(index).and_then(|i| Some((i, slot(i)?))) else {
                continue;
            };
            if spec == b"?" {
                let color = slot.shown(&self.palette);
                self.color_reply(format_args!("{command};{index}"), color, st);
            } else if let Some(color) = parse_color(spec) {
                slot.set(&mut self.palette, Some(color));
                self.colors_changed();
            }
        }
    }

    /// OSC 10-19 ; spec [; spec ...]: each further spec is the next color.
    pub(super) fn osc_dynamic_colors(&mut self, command: u16, rest: &[u8], st: &str) {
        for (n, spec) in (command..=19).zip(fields(rest)) {
            let Some(slot) = Slot::dynamic(n) else {
                break;
            };
            if spec == b"?" {
                let color = slot.shown(&self.palette);
                self.color_reply(format_args!("{n}"), color, st);
            } else if let Some(color) = parse_color(spec) {
                slot.set(&mut self.palette, Some(color));
                self.colors_changed();
            }
        }
    }

    /// OSC 104 [; index ...]: palette entries (and 256-260, the special colors) back to
    /// their defaults; all of them without an index.
    pub(super) fn osc_reset_palette(&mut self, rest: &[u8]) {
        if rest.is_empty() {
            self.palette.colors = self.default_palette.colors;
        } else {
            for index in fields(rest).filter_map(number) {
                let slot = match index {
                    0..=255 => Slot::Index(index as u8),
                    256..=260 => Slot::Special(index as usize - 256),
                    _ => continue,
                };
                self.reset_slot(slot);
            }
        }
        self.colors_changed();
    }

    /// OSC 105 [; index ...]: special colors back to their defaults.
    pub(super) fn osc_reset_special(&mut self, rest: &[u8]) {
        if rest.is_empty() {
            self.palette.special = self.default_palette.special;
        } else {
            for index in fields(rest).filter_map(number).filter(|&i| i < 5) {
                self.reset_slot(Slot::Special(index as usize));
            }
        }
        self.colors_changed();
    }

    /// OSC 110-119: dynamic color `command - 100` back to its default.
    pub(super) fn osc_reset_dynamic(&mut self, command: u16) {
        if let Some(slot) = Slot::dynamic(command - 100) {
            self.reset_slot(slot);
            self.colors_changed();
        }
    }

    fn reset_slot(&mut self, slot: Slot) {
        let default = slot.get(&self.default_palette);
        slot.set(&mut self.palette, default);
    }

    /// kitty's OSC 21 ; key=value ; ...: `key=?` queries, `key=spec` sets, `key=` makes a
    /// color dynamic and a bare `key` resets it. Queries and unknown keys are answered in one
    /// reply, unknown keys by their base64 name so nothing is echoed raw.
    pub(super) fn osc_kitty_colors(&mut self, rest: &[u8], st: &str) {
        let mut answer = b"\x1b]21".to_vec();
        let limit = super::MAX_OUTPUT.saturating_sub(self.output.len() + st.len());
        let mut overflow = false;
        let mut changed = false;
        for field in fields(rest).filter(|f| !f.is_empty()) {
            let (key, value) = match field.iter().position(|&b| b == b'=') {
                Some(eq) => (&field[..eq], Some(&field[eq + 1..])),
                None => (field, None),
            };
            let Some(slot) = Slot::kitty(key) else {
                if overflow || answer.len() + 9 + (key.len() * 4).div_ceil(3) > limit {
                    overflow = true;
                    continue;
                }
                answer.extend_from_slice(b";unknown=");
                base64::encode(key, &mut answer);
                while answer.last() == Some(&b'=') {
                    answer.pop();
                }
                continue;
            };
            match (slot, value) {
                (slot, Some(b"?")) => {
                    let color = slot.and_then(|s| s.get(&self.palette));
                    if overflow
                        || answer.len() + key.len() + 2 + if color.is_some() { 12 } else { 0 }
                            > limit
                    {
                        overflow = true;
                        continue;
                    }
                    answer.push(b';');
                    answer.extend_from_slice(key);
                    answer.push(b'=');
                    if let Some(c) = color {
                        let hex = format!("rgb:{:02x}/{:02x}/{:02x}", c.r, c.g, c.b);
                        answer.extend_from_slice(hex.as_bytes());
                    }
                }
                (None, _) => {}
                (Some(slot), None) => {
                    self.reset_slot(slot);
                    changed = true;
                }
                (Some(slot), Some(b"")) => {
                    slot.set(&mut self.palette, None);
                    changed = true;
                }
                (Some(slot), Some(spec)) => {
                    if let Some(color) = parse_color(spec) {
                        slot.set(&mut self.palette, Some(color));
                        changed = true;
                    }
                }
            }
        }
        if changed {
            self.colors_changed();
        }
        if !overflow && answer.len() > 4 {
            answer.extend_from_slice(st.as_bytes());
            self.reply_bytes(&answer);
        }
    }

    /// XTPUSHCOLORS `CSI # P` (kitty: OSC 30001): pushes the palette; with a slot number
    /// 1-10, stores it there without pushing.
    pub(super) fn push_colors(&mut self, params: &Params) {
        let saved = Box::new(self.palette.clone());
        let stack = &mut self.color_stack;
        match params.get(0).unwrap_or(0) {
            0 if stack.depth < STACK => {
                stack.slots[stack.depth] = Some(saved);
                stack.depth += 1;
            }
            n @ 1..=10 => stack.slots[n as usize - 1] = Some(saved),
            _ => {}
        }
    }

    /// XTPOPCOLORS `CSI # Q` (kitty: OSC 30101): pops the palette; with a slot number 1-10,
    /// restores it from there without popping.
    pub(super) fn pop_colors(&mut self, params: &Params) {
        let stack = &mut self.color_stack;
        let saved = match params.get(0).unwrap_or(0) {
            0 if stack.depth > 0 => {
                stack.depth -= 1;
                stack.slots[stack.depth].take()
            }
            n @ 1..=10 => stack.slots[n as usize - 1].clone(),
            _ => None,
        };
        if let Some(palette) = saved {
            self.palette = *palette;
            self.colors_changed();
        }
    }

    /// XTREPORTCOLORS `CSI # R`: `CSI depth ; stored # Q`.
    pub(super) fn report_colors(&mut self) {
        let stack = &self.color_stack;
        let stored = stack.slots.iter().filter(|s| s.is_some()).count();
        let depth = stack.depth;
        self.reply(format_args!("\x1b[{depth};{stored}#Q"));
    }
}

/// iTerm2's `rgb` (each digit doubled) or `rrggbb`.
fn iterm_hex(hex: &[u8]) -> Option<Rgb> {
    if !hex.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let digits = std::str::from_utf8(hex).ok()?;
    let n = match digits.len() {
        3 | 6 => digits.len() / 3,
        _ => return None,
    };
    let channel = |i: usize| {
        let v = u8::from_str_radix(&digits[i * n..(i + 1) * n], 16).ok()?;
        Some(if n == 1 { v * 17 } else { v })
    };
    Some(Rgb::new(channel(0)?, channel(1)?, channel(2)?))
}

crate::snapshot::record!(ColorStack { slots, depth }, |v| v.depth <= STACK);
