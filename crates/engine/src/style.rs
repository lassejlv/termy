//! Cell styles: colors and attributes, referenced from cells by interned id.

/// Interned style handle stored in every cell, 18 bits. 0 is the default style.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StyleId(pub u32);

impl StyleId {
    pub const DEFAULT: StyleId = StyleId(0);
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Color {
    #[default]
    Default,
    /// Palette index: 0-15 ANSI colors, 16-231 color cube, 232-255 grays.
    Indexed(u8),
    Rgb(u8, u8, u8),
}

impl Color {
    /// RGB as the nearest color of the xterm 256-color palette's 6x6x6 cube
    /// and gray ramp (standard values, whatever the current palette says);
    /// other colors as they are.
    pub(crate) fn reduced(self) -> Color {
        let Color::Rgb(r, g, b) = self else {
            return self;
        };
        const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
        let level = |v: u8| match v {
            0..48 => 0,
            48..115 => 1,
            _ => (v as usize - 35) / 40,
        };
        let (ri, gi, bi) = (level(r), level(g), level(b));
        let avg = (r as u32 + g as u32 + b as u32) / 3;
        let gray = (avg.saturating_sub(3) / 10).min(23) as u8;
        let level_of = |i: usize| LEVELS[i];
        let gray_value = 8 + 10 * gray;
        let distance = |x: u8, y: u8, z: u8| {
            let d = |a: u8, b: u8| (a as i32 - b as i32).pow(2);
            d(r, x) + d(g, y) + d(b, z)
        };
        let cube = distance(level_of(ri), level_of(gi), level_of(bi));
        if distance(gray_value, gray_value, gray_value) < cube {
            Color::Indexed(232 + gray)
        } else {
            Color::Indexed((16 + 36 * ri + 6 * gi + bi) as u8)
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Underline {
    #[default]
    None,
    Single,
    Double,
    Curly,
    Dotted,
    Dashed,
}

impl Underline {
    const ALL: [Underline; 6] = [
        Underline::None,
        Underline::Single,
        Underline::Double,
        Underline::Curly,
        Underline::Dotted,
        Underline::Dashed,
    ];
}

/// Text attributes: flag bits plus the underline kind in bits 8-10.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Attrs(u16);

impl Attrs {
    pub const BOLD: Attrs = Attrs(1);
    pub const FAINT: Attrs = Attrs(1 << 1);
    pub const ITALIC: Attrs = Attrs(1 << 2);
    pub const BLINK: Attrs = Attrs(1 << 3);
    pub const INVERSE: Attrs = Attrs(1 << 4);
    pub const INVISIBLE: Attrs = Attrs(1 << 5);
    pub const STRIKE: Attrs = Attrs(1 << 6);
    pub const OVERLINE: Attrs = Attrs(1 << 7);
    const UNDERLINE_SHIFT: u16 = 8;
    const UNDERLINE_MASK: u16 = 0b111 << Self::UNDERLINE_SHIFT;

    pub const fn contains(self, flag: Attrs) -> bool {
        self.0 & flag.0 == flag.0
    }

    pub fn set(&mut self, flag: Attrs, on: bool) {
        if on {
            self.0 |= flag.0;
        } else {
            self.0 &= !flag.0;
        }
    }

    pub fn underline(self) -> Underline {
        Underline::ALL[((self.0 & Self::UNDERLINE_MASK) >> Self::UNDERLINE_SHIFT) as usize]
    }

    pub fn set_underline(&mut self, underline: Underline) {
        self.0 = (self.0 & !Self::UNDERLINE_MASK) | (underline as u16) << Self::UNDERLINE_SHIFT;
    }

    pub const fn bits(self) -> u16 {
        self.0
    }
}

/// Visual style of a cell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Style {
    pub fg: Color,
    pub bg: Color,
    pub underline_color: Color,
    pub attrs: Attrs,
}

crate::snapshot::variants!(Color { 0=>Default, 1=>Indexed(i), 2=>Rgb(r,g,b) });
crate::snapshot::record!(Style {
    fg,
    bg,
    underline_color,
    attrs
});

impl crate::snapshot::Wire for Attrs {
    fn encode(&self, w: &mut crate::snapshot::Writer) {
        w.put(&self.0);
    }
    fn decode(r: &mut crate::snapshot::Reader<'_>) -> crate::snapshot::Result<Self> {
        let bits = r.get::<u16>()?;
        crate::snapshot::check(bits >> Self::UNDERLINE_SHIFT <= 5)?;
        Ok(Self(bits))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb_reduces_to_the_nearest_cube_or_gray_color() {
        let cases = [
            ((0, 0, 0), 16),
            ((255, 255, 255), 231),
            ((255, 0, 0), 196),
            ((95, 135, 175), 67),
            ((128, 128, 128), 244),
            ((8, 8, 8), 232),
        ];
        for ((r, g, b), index) in cases {
            assert_eq!(
                Color::Rgb(r, g, b).reduced(),
                Color::Indexed(index),
                "{r},{g},{b}"
            );
        }
        assert_eq!(Color::Indexed(3).reduced(), Color::Indexed(3));
        assert_eq!(Color::Default.reduced(), Color::Default);
    }

    #[test]
    fn underline_kind_round_trips_without_touching_flags() {
        let mut a = Attrs::default();
        a.set(Attrs::BOLD, true);
        a.set(Attrs::OVERLINE, true);
        for u in Underline::ALL {
            a.set_underline(u);
            assert_eq!(a.underline(), u);
            assert!(a.contains(Attrs::BOLD) && a.contains(Attrs::OVERLINE));
        }
        a.set(Attrs::BOLD, false);
        assert!(!a.contains(Attrs::BOLD));
        assert_eq!(std::mem::size_of::<Style>(), 14);
    }
}
