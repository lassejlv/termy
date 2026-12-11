//! G0-G3 character set designation and invocation (ASCII, DEC special
//! graphics, UK, ISO Latin-1 supplemental).

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Charset {
    #[default]
    Ascii,
    DecSpecial,
    Uk,
    /// 96-character ISO Latin-1 supplemental set: GL 0x20-0x7f shows U+00A0-U+00FF.
    Latin1,
}

impl Charset {
    /// Charset for the final byte of a designation (`ESC ( 0`).
    pub fn from_final(byte: u8) -> Charset {
        match byte {
            b'0' => Charset::DecSpecial,
            b'A' => Charset::Uk,
            _ => Charset::Ascii,
        }
    }

    /// Charset for the final byte of a 96-character designation (`ESC - A`).
    pub fn from_final_96(byte: u8) -> Charset {
        if byte == b'A' {
            Charset::Latin1
        } else {
            Charset::Ascii
        }
    }

    /// The final byte that designates it (DECCIR's Sdesig).
    pub fn designator(self) -> char {
        match self {
            Charset::Ascii => 'B',
            Charset::DecSpecial => '0',
            Charset::Uk | Charset::Latin1 => 'A',
        }
    }

    /// A 96-character set.
    pub fn is_96(self) -> bool {
        self == Charset::Latin1
    }

    fn map(self, c: char) -> char {
        match self {
            Charset::Latin1 => match c {
                ' '..='\u{7f}' => char::from_u32(c as u32 + 0x80).unwrap_or(c),
                _ => c,
            },
            Charset::Ascii => c,
            Charset::Uk => {
                if c == '#' {
                    '£'
                } else {
                    c
                }
            }
            Charset::DecSpecial => match c {
                '_'..='~' => DEC_SPECIAL[c as usize - '_' as usize],
                _ => c,
            },
        }
    }
}

/// DEC special graphics for 0x5f..=0x7e.
const DEC_SPECIAL: [char; 32] = [
    '\u{a0}', '◆', '▒', '␉', '␌', '␍', '␊', '°', '±', '␤', '␋', '┘', '┐', '┌', '└', '┼', '⎺', '⎻',
    '─', '⎼', '⎽', '├', '┤', '┴', '┬', '│', '≤', '≥', 'π', '≠', '£', '·',
];

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Charsets {
    g: [Charset; 4],
    /// Charset invoked into GL (0-3).
    gl: u8,
    /// SS2/SS3: charset for the next character only.
    single_shift: Option<u8>,
    /// Printed characters need mapping; kept up to date by every change.
    active: bool,
}

impl Charsets {
    /// Printed characters need mapping.
    #[inline]
    pub fn active(&self) -> bool {
        self.active
    }

    fn update(&mut self) {
        self.active = self.g[self.gl as usize & 3] != Charset::Ascii || self.single_shift.is_some();
    }

    /// Designates `set` into G`g`.
    pub fn designate(&mut self, g: usize, set: Charset) {
        self.g[g & 3] = set;
        self.update();
    }

    /// Invokes G`g` into GL (SI, SO, LS2, LS3).
    pub fn invoke(&mut self, g: u8) {
        self.gl = g & 3;
        self.update();
    }

    /// Uses G`g` for the next character only (SS2, SS3).
    pub fn single_shift(&mut self, g: u8) {
        self.single_shift = Some(g & 3);
        self.update();
    }

    /// GL, a pending single shift and G0-G3 (DECCIR).
    pub fn state(&self) -> (u8, Option<u8>, [Charset; 4]) {
        (self.gl, self.single_shift, self.g)
    }

    /// Puts back what [`Charsets::state`] gave (DECRSPS).
    pub fn restore(&mut self, gl: u8, single_shift: Option<u8>, g: [Charset; 4]) {
        (self.gl, self.single_shift, self.g) = (gl & 3, single_shift, g);
        self.update();
    }

    pub fn map(&mut self, c: char) -> char {
        let set = self.single_shift.take().unwrap_or(self.gl);
        self.update();
        self.g[set as usize & 3].map(c)
    }
}

crate::snapshot::tags!(Charset {
    Ascii,
    DecSpecial,
    Uk,
    Latin1
});
crate::snapshot::record!(
    Charsets {
        g,
        gl,
        single_shift,
        active
    },
    |v| v.gl < 4
        && v.single_shift.is_none_or(|s| s < 4)
        && v.active == (v.g[v.gl as usize] != Charset::Ascii || v.single_shift.is_some())
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dec_special_and_single_shift() {
        let mut cs = Charsets::default();
        cs.designate(0, Charset::DecSpecial);
        assert!(cs.active());
        assert_eq!(cs.map('q'), '─');
        assert_eq!(cs.map('A'), 'A');
        cs.designate(0, Charset::Ascii);
        cs.designate(2, Charset::Uk);
        assert!(!cs.active());
        cs.single_shift(2);
        assert!(cs.active());
        assert_eq!(cs.map('#'), '£');
        assert_eq!(cs.map('#'), '#');
        assert!(!cs.active());
        cs.designate(1, Charset::from_final_96(b'A'));
        cs.invoke(1);
        assert_eq!(cs.map('#'), '£');
        assert_eq!(cs.map(' '), '\u{a0}');
    }
}
