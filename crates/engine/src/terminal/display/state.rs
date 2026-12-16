//! Explicit allowlist of presentation and input-encoding state.

use super::{DisplayEncoder, INVALID, Reader, Result, Terminal, Window};
use crate::terminal::{CursorShape, CursorState, Modes, Palette, Rgb};

const MAX_TITLE: usize = 512;

impl DisplayEncoder {
    /// Whether a character can be shown in a projected title or tab label.
    pub fn allows_title_char(c: char) -> bool {
        !c.is_control()
            && !matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    }

    pub(super) fn encode_state(&mut self, t: &Terminal, full: bool, out: &mut Vec<u8>) {
        let c = t.cursor();
        out.extend(c.x.to_le_bytes());
        out.extend(c.y.to_le_bytes());
        out.push(match c.shape {
            CursorShape::Block => 0,
            CursorShape::Underline => 1,
            CursorShape::Bar => 2,
        });
        let m = t.input_modes();
        out.extend(
            [
                c.visible,
                c.blinking,
                t.bidi.enabled,
                t.reverse_video(),
                m.app_cursor,
                m.app_keypad,
                m.bracketed_paste,
                m.focus_events,
                m.newline,
                m.alternate_scroll,
                m.mouse_shift,
                m.alt_escape,
                m.app_escape,
                m.format_other_keys,
                m.backarrow_bs,
            ]
            .map(u8::from),
        );
        out.extend(t.modes.mouse_tracking.to_le_bytes());
        out.extend(t.modes.mouse_format.to_le_bytes());
        out.push(m.modify_other_keys);
        out.push(m.kitty_flags & crate::KittyFlags::ALL);
        out.extend(m.cell_size.0.to_le_bytes());
        out.extend(m.cell_size.1.to_le_bytes());

        let title = &t.title[..t.title.floor_char_boundary(MAX_TITLE)];
        let title = if title.chars().all(Self::allows_title_char) {
            title
        } else {
            ""
        };
        let changed = full || title != self.title;
        out.push(changed as u8);
        if changed {
            out.extend((title.len() as u16).to_le_bytes());
            out.extend_from_slice(title.as_bytes());
            title.clone_into(&mut self.title);
        }
        let changed = full || self.palette.as_ref() != Some(t.palette());
        out.push(changed as u8);
        if changed {
            let p = t.palette();
            let rgb = |c: Rgb| [c.r, c.g, c.b];
            for color in p.colors {
                out.extend(rgb(color));
            }
            out.extend(rgb(p.foreground));
            out.extend(rgb(p.background));
            for color in [
                p.cursor,
                p.cursor_text,
                p.selection_background,
                p.selection_foreground,
            ]
            .into_iter()
            .chain(p.special)
            {
                out.push(color.is_some() as u8);
                if let Some(color) = color {
                    out.extend(rgb(color));
                }
            }
            out.push(p.special_modes & 0x3f);
            self.palette = Some(p.clone());
        }
    }
}

pub(super) struct State<'a> {
    pub cursor: CursorState,
    modes: Modes,
    kitty: u8,
    pub pixels: (u16, u16),
    pub bidi: bool,
    title: Option<&'a str>,
    palette: Option<Palette>,
}

impl<'a> State<'a> {
    pub fn read(r: &mut Reader<'a>, window: Window, full: bool) -> Result<Self> {
        let cursor = CursorState {
            x: r.u16()?,
            y: r.u16()?,
            shape: match r.byte()? {
                0 => CursorShape::Block,
                1 => CursorShape::Underline,
                2 => CursorShape::Bar,
                _ => return Err(INVALID),
            },
            visible: r.boolean()?,
            blinking: r.boolean()?,
        };
        let bidi = r.boolean()?;
        let modes = Modes {
            cursor_visible: cursor.visible,
            reverse_video: r.boolean()?,
            app_cursor: r.boolean()?,
            app_keypad: r.boolean()?,
            bracketed_paste: r.boolean()?,
            focus_events: r.boolean()?,
            newline: r.boolean()?,
            alternate_scroll: r.boolean()?,
            mouse_shift: r.boolean()?,
            alt_escape: r.boolean()?,
            app_escape: r.boolean()?,
            format_other_keys: r.boolean()?,
            backarrow_bs: r.boolean()?,
            mouse_tracking: r.u16()?,
            mouse_format: r.u16()?,
            modify_other_keys: r.byte()?,
            ..Default::default()
        };
        let kitty = r.byte()?;
        let pixels = (r.u16()?, r.u16()?);
        if cursor.x >= window.cols
            || cursor.y >= window.rows
            || !matches!(modes.mouse_tracking, 0 | 9 | 1000..=1003)
            || !matches!(modes.mouse_format, 0 | 1005 | 1006 | 1015 | 1016)
            || modes.modify_other_keys > 2
            || kitty & !crate::KittyFlags::ALL != 0
        {
            return Err(INVALID);
        }
        let title = if r.boolean()? {
            let n = r.u16()? as usize;
            let title = r.text(n)?;
            if n > MAX_TITLE || !title.chars().all(DisplayEncoder::allows_title_char) {
                return Err(INVALID);
            }
            Some(title)
        } else {
            None
        };
        let palette = r.boolean()?.then(|| read_palette(r)).transpose()?;
        if full && (palette.is_none() || title.is_none()) {
            return Err(INVALID);
        }
        Ok(Self {
            cursor,
            modes,
            kitty,
            pixels,
            bidi,
            title,
            palette,
        })
    }

    pub fn apply(self, t: &mut Terminal) {
        if let Some(palette) = self.palette {
            t.palette = palette;
            t.damage.mark_all();
        }
        if let Some(title) = self.title {
            title.clone_into(&mut t.title);
        }
        if t.bidi.enabled != self.bidi || t.reverse_video() != self.modes.reverse_video {
            t.damage.mark_all();
        }
        t.bidi.enabled = self.bidi;
        t.cursor.x = self.cursor.x;
        t.cursor.y = self.cursor.y;
        t.cursor_shape = self.cursor.shape;
        t.cursor_blink = self.cursor.blinking;
        t.modes = self.modes;
        t.kitty[t.alt_active as usize].modify(self.kitty, 1);
        t.cell_pixels = self.pixels;
    }
}

fn read_palette(r: &mut Reader<'_>) -> Result<Palette> {
    fn rgb(r: &mut Reader<'_>) -> Result<Rgb> {
        let [red, green, blue] = r.bytes()?;
        Ok(Rgb::new(red, green, blue))
    }
    let mut p = Palette::default();
    for color in &mut p.colors {
        *color = rgb(r)?;
    }
    p.foreground = rgb(r)?;
    p.background = rgb(r)?;
    for color in [
        &mut p.cursor,
        &mut p.cursor_text,
        &mut p.selection_background,
        &mut p.selection_foreground,
    ]
    .into_iter()
    .chain(&mut p.special)
    {
        *color = r.boolean()?.then(|| rgb(r)).transpose()?;
    }
    p.special_modes = r.byte()?;
    if p.special_modes & !0x3f != 0 {
        return Err(INVALID);
    }
    Ok(p)
}
