//! Cell styles: colors and attributes, referenced from cells by interned id.

/// Interned style handle stored in every cell. 0 is the default style.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StyleId(pub u16);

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

#[cfg(test)]
mod tests {
    use super::*;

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
