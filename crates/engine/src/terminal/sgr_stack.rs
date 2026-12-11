//! xterm's SGR stack: XTPUSHSGR (`CSI # {`, `CSI # p`) saves the pen's attributes, all or
//! those listed; XTPOPSGR (`CSI # }`, `CSI # q`) restores them; XTREPORTSGR (`CSI Pt;Pl;Pb;Pr
//! # |`) reports what all cells of a rectangle have in common.

use super::Terminal;
use super::sgr;
use crate::cell::CellFlags;
use crate::parser::Params;
use crate::style::{Attrs, Color, Style, Underline};

/// Deepest stack; a push beyond it drops the oldest entry.
const MAX_SGR_STACK: usize = 10;

/// What a push saved: the style, and which parts of it pop restores.
#[derive(Clone, Copy, Debug)]
pub(super) struct Saved {
    style: Style,
    attrs: u16,
    underline: bool,
    fg: bool,
    bg: bool,
}

const ATTRS: [(u16, Attrs); 7] = [
    (1, Attrs::BOLD),
    (2, Attrs::FAINT),
    (3, Attrs::ITALIC),
    (5, Attrs::BLINK),
    (7, Attrs::INVERSE),
    (8, Attrs::INVISIBLE),
    (9, Attrs::STRIKE),
];

impl Terminal {
    pub(super) fn push_sgr(&mut self, params: &Params) {
        let all = params.is_empty() || params.get(0) == Some(0) && params.len() == 1;
        let has = |code: u16| all || params.iter().any(|g| g[0] as u16 == code);
        let attrs = ATTRS
            .iter()
            .filter(|(code, _)| has(*code))
            .fold(0, |acc, (_, flag)| acc | flag.bits());
        let saved = Saved {
            style: self.cursor.pen.style,
            attrs: if all { u16::MAX } else { attrs },
            underline: has(4) || has(21),
            fg: has(30),
            bg: has(31),
        };
        if self.sgr_stack.len() == MAX_SGR_STACK {
            self.sgr_stack.remove(0);
        }
        self.sgr_stack.push(saved);
    }

    pub(super) fn pop_sgr(&mut self) {
        let Some(saved) = self.sgr_stack.pop() else {
            return;
        };
        let style = &mut self.cursor.pen.style;
        for (_, flag) in ATTRS {
            if saved.attrs & flag.bits() != 0 {
                style.attrs.set(flag, saved.style.attrs.contains(flag));
            }
        }
        if saved.attrs == u16::MAX {
            style
                .attrs
                .set(Attrs::OVERLINE, saved.style.attrs.contains(Attrs::OVERLINE));
        }
        if saved.underline {
            style.attrs.set_underline(saved.style.attrs.underline());
            style.underline_color = saved.style.underline_color;
        }
        if saved.fg {
            style.fg = saved.style.fg;
        }
        if saved.bg {
            style.bg = saved.style.bg;
        }
        self.cursor.pen.id = Default::default();
    }

    /// XTREPORTSGR: `CSI Ps... m` with the attributes and colors every cell shares.
    pub(super) fn report_sgr(&mut self, params: &Params) {
        let Some(r) = self.rect(params, 0) else {
            return;
        };
        let mut common: Option<Style> = None;
        for y in r.top..=r.bottom {
            let row = self.grid.row(y);
            for x in r.left..=r.right {
                let cell = row.cell(x);
                if cell.flags().contains(CellFlags::WIDE_SPACER) {
                    continue;
                }
                let style = *self.style(cell.style());
                common = Some(match common {
                    None => style,
                    Some(c) => intersect(c, style),
                });
            }
        }
        let style = common.unwrap_or_default();
        self.reply(format_args!("\x1b[{}m", sgr::describe(&style)));
    }
}

fn intersect(a: Style, b: Style) -> Style {
    let mut attrs = Attrs::default();
    for (_, flag) in ATTRS {
        attrs.set(flag, a.attrs.contains(flag) && b.attrs.contains(flag));
    }
    let overline = a.attrs.contains(Attrs::OVERLINE) && b.attrs.contains(Attrs::OVERLINE);
    attrs.set(Attrs::OVERLINE, overline);
    let mut style = Style {
        fg: if a.fg == b.fg { a.fg } else { Color::Default },
        bg: if a.bg == b.bg { a.bg } else { Color::Default },
        underline_color: if a.underline_color == b.underline_color {
            a.underline_color
        } else {
            Color::Default
        },
        attrs,
    };
    if a.attrs.underline() == b.attrs.underline() {
        style.attrs.set_underline(a.attrs.underline());
    } else {
        style.attrs.set_underline(Underline::None);
    }
    style
}

crate::snapshot::record!(Saved {
    style,
    attrs,
    underline,
    fg,
    bg
});
