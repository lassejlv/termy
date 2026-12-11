//! Extended grapheme cluster state (UAX #29), advanced one code point at a
//! time in two bytes: the class of the last code point and the progress
//! through the rules that look further back (emoji ZWJ sequences, Indic
//! conjuncts, regional indicator pairs). The printer reads only the emoji
//! states (`ri_open`, `after_joiner`), since the terminal's width policy gives
//! other code points with a width cells of their own; `boundary`, the full
//! decision, proves the state machine against GraphemeBreakTest.txt.

use super::{ClusterClass as C, Props};

/// Break state after the text so far. The default is the start of text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Segmenter(u16);

/// The class of the last code point (its `ClusterClass` number).
const CLASS: u16 = 0b1111;
/// The last code point is U+000D, which U+000A joins (GB3).
const CR: u16 = 1 << 4;
/// Inside `ExtPict Extend*`, or right after `ExtPict Extend* ZWJ` (GB11).
const PICTO: u16 = 1 << 5;
/// Inside `Consonant [Extend Linker]*` (GB9c)...
const CONSONANT: u16 = 1 << 6;
/// ...which holds a linker, so a consonant joins.
const LINKED: u16 = 1 << 7;
/// Ends an odd run of regional indicators: the next one pairs (GB12, GB13).
const RI_ODD: u16 = 1 << 8;
/// Right after `ExtPict Extend* ZWJ`, where a pictograph joins (GB11).
const JOINER: u16 = 1 << 9;

impl Segmenter {
    /// The state after printable ASCII, the same as at the start of text.
    pub const ASCII: Segmenter = Segmenter(0);

    /// The state as 16 bits, for packing.
    pub fn bits(self) -> u16 {
        self.0
    }

    pub fn from_bits(bits: u16) -> Self {
        Segmenter(bits)
    }

    fn last(self) -> C {
        Props(((self.0 & CLASS) as u8) << 2).class()
    }

    /// Whether a cluster boundary falls before `c`.
    #[cfg(test)]
    pub fn boundary(self, c: char, props: Props) -> bool {
        let has = |bit| self.0 & bit != 0;
        match (self.last(), props.class()) {
            (C::Control, _) => !(has(CR) && c == '\n'),
            (_, C::Control) => true,
            (C::L, C::L | C::V | C::Lv | C::Lvt)
            | (C::Lv | C::V, C::V | C::T)
            | (C::Lvt | C::T, C::T) => false,
            (_, C::Extend | C::ExtendNoConjunct | C::Linker | C::Zwj | C::SpacingMark) => false,
            (C::Prepend, _) => false,
            (_, C::Consonant) => !has(LINKED),
            (C::Zwj, C::Pictographic) => !has(PICTO),
            (C::RegionalIndicator, C::RegionalIndicator) => !has(RI_ODD),
            _ => true,
        }
    }

    /// The state after `c`, whether or not a boundary fell before it.
    pub fn advance(&mut self, c: char, props: Props) {
        let (last, class) = (self.last(), props.class());
        let has = |bit| self.0 & bit != 0;
        let picto = match class {
            C::Pictographic => true,
            C::Extend | C::ExtendNoConjunct | C::Linker | C::Zwj => has(PICTO) && last != C::Zwj,
            _ => false,
        };
        let consonant = match class {
            C::Consonant => true,
            C::Extend | C::Linker | C::Zwj => has(CONSONANT),
            _ => false,
        };
        let linked = consonant
            && match class {
                C::Linker => true,
                C::Extend | C::Zwj => has(LINKED),
                _ => false,
            };
        let ri_odd = class == C::RegionalIndicator && !(last == class && has(RI_ODD));
        let joiner = class == C::Zwj && picto;
        let bit = |on: bool, bit: u16| if on { bit } else { 0 };
        self.0 = (props.0 >> 2 & 0b1111) as u16
            | bit(c == '\r', CR)
            | bit(picto, PICTO)
            | bit(consonant, CONSONANT)
            | bit(linked, LINKED)
            | bit(ri_odd, RI_ODD)
            | bit(joiner, JOINER);
    }

    /// The state after `c` at the start of text: `advance` from the default,
    /// spelled out for the printer, which starts a cluster per run.
    #[inline]
    pub fn start(c: char, props: Props) -> Self {
        let class = props.class();
        let first = match class {
            C::Pictographic => PICTO,
            C::Consonant => CONSONANT,
            C::RegionalIndicator => RI_ODD,
            C::Control if c == '\r' => CR,
            _ => 0,
        };
        Segmenter((props.0 >> 2 & 0b1111) as u16 | first)
    }

    /// After an emoji ZWJ, where a pictograph without join bits joins.
    #[inline]
    pub fn after_joiner(self) -> bool {
        self.0 & JOINER != 0
    }

    /// After an odd run of regional indicators, which the next one pairs with.
    #[inline]
    pub fn ri_open(self) -> bool {
        self.0 & RI_ODD != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::width::props;

    #[test]
    fn start_is_advance_from_the_start_of_text() {
        for cp in (0..0x11_0000).filter_map(char::from_u32) {
            let mut state = Segmenter::default();
            state.advance(cp, props(cp as u32));
            assert_eq!(
                Segmenter::start(cp, props(cp as u32)),
                state,
                "U+{:04X}",
                cp as u32
            );
        }
    }

    /// Every boundary of every sample in the Unicode 17.0 GraphemeBreakTest.txt.
    #[test]
    fn grapheme_break_test() {
        let data = include_str!("../../tests/data/GraphemeBreakTest.txt");
        let mut cases = 0;
        for line in data.lines().filter(|l| !l.starts_with('#')) {
            // ÷ cp op cp op ... cp ÷, each op the rule's verdict before the next cp.
            let tokens: Vec<&str> = line.split_whitespace().collect();
            assert_eq!((tokens[0], tokens[tokens.len() - 1]), ("÷", "÷"), "{line}");
            let mut state = Segmenter::default();
            for (i, pair) in tokens[1..].chunks(2).enumerate() {
                let c = char::from_u32(u32::from_str_radix(pair[0], 16).unwrap()).unwrap();
                let p = props(c as u32);
                if i > 0 {
                    let expected = tokens[2 * i] == "÷";
                    assert_eq!(state.boundary(c, p), expected, "{line}: before {}", pair[0]);
                }
                state.advance(c, p);
            }
            cases += 1;
        }
        assert_eq!(cases, 766);
    }
}
