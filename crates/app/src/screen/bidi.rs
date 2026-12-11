//! Right-to-left rows: the engine's display order ([`Terminal::visual_row`]) as the row
//! builder reads it. A row with nothing right to left costs the engine's one scan and nothing
//! here. In a reordered row every right-to-left character (classes R, AL and AN) is pinned, a
//! word of them as one pin in logical order, so the font shapes it right to left and Arabic,
//! Syriac and N'Ko letters join; what stays in the shared line then reads the same under the
//! bidi algorithm Rune runs on it as in byte order. Mirrored characters draw as their
//! counterparts.

use termy_engine::Terminal;

use crate::caret::Caret;
use termy_engine::bidi::{BidiClass, bidi_class, mirror};

/// Box drawing (U+2500..U+257F) and its horizontal mirror images, for DECSET 2500.
const BOX_MIRRORS: [(char, char); 39] = [
    ('\u{250c}', '\u{2510}'),
    ('\u{250d}', '\u{2511}'),
    ('\u{250e}', '\u{2512}'),
    ('\u{250f}', '\u{2513}'),
    ('\u{2514}', '\u{2518}'),
    ('\u{2515}', '\u{2519}'),
    ('\u{2516}', '\u{251a}'),
    ('\u{2517}', '\u{251b}'),
    ('\u{251c}', '\u{2524}'),
    ('\u{251d}', '\u{2525}'),
    ('\u{251e}', '\u{2526}'),
    ('\u{251f}', '\u{2527}'),
    ('\u{2520}', '\u{2528}'),
    ('\u{2521}', '\u{2529}'),
    ('\u{2522}', '\u{252a}'),
    ('\u{2523}', '\u{252b}'),
    ('\u{252d}', '\u{252e}'),
    ('\u{2531}', '\u{2532}'),
    ('\u{2535}', '\u{2536}'),
    ('\u{2539}', '\u{253a}'),
    ('\u{253d}', '\u{253e}'),
    ('\u{2543}', '\u{2544}'),
    ('\u{2545}', '\u{2546}'),
    ('\u{2549}', '\u{254a}'),
    ('\u{2552}', '\u{2555}'),
    ('\u{2553}', '\u{2556}'),
    ('\u{2554}', '\u{2557}'),
    ('\u{2558}', '\u{255b}'),
    ('\u{2559}', '\u{255c}'),
    ('\u{255a}', '\u{255d}'),
    ('\u{255e}', '\u{2561}'),
    ('\u{255f}', '\u{2562}'),
    ('\u{2560}', '\u{2563}'),
    ('\u{256d}', '\u{256e}'),
    ('\u{256f}', '\u{2570}'),
    ('\u{2571}', '\u{2572}'),
    ('\u{2574}', '\u{2576}'),
    ('\u{2578}', '\u{257a}'),
    ('\u{257c}', '\u{257e}'),
];

/// One row's display order, copied out of the terminal for the builder.
#[derive(Default)]
pub(super) struct Visual {
    /// The row is reordered; otherwise every column shows itself.
    on: bool,
    /// The logical column at each visual column.
    logical: Vec<u16>,
    /// Per logical column: drawn mirrored.
    mirrored: Vec<bool>,
}

impl Visual {
    /// Reads viewport row `y`'s order. Returns a hash of it when the row is reordered: its look
    /// depends on the rest of its paragraph, so the row's key includes it.
    pub fn read(&mut self, t: &mut Terminal, y: u16) -> Option<u64> {
        let cols = t.cols();
        let Some(row) = t.visual_row(y) else {
            self.on = false;
            return None;
        };
        self.on = true;
        self.logical.clear();
        self.mirrored.clear();
        let mut key = 0x9e37_79b9_7f4a_7c15u64;
        for x in 0..cols {
            let mirrored = row.is_mirrored(x);
            self.logical.push(row.logical(x));
            self.mirrored.push(mirrored);
            key = (key ^ (u64::from(row.logical(x)) | u64::from(mirrored) << 16))
                .wrapping_mul(0x0000_0100_0000_01b3);
        }
        Some(key)
    }

    pub fn is_on(&self) -> bool {
        self.on
    }

    /// The logical column drawn at visual column `x`.
    pub fn logical(&self, x: u16) -> u16 {
        if self.on {
            self.logical.get(usize::from(x)).copied().unwrap_or(x)
        } else {
            x
        }
    }

    /// `c`, at logical column `col`, as drawn: its mirror image where the row mirrors it.
    pub fn glyph(&self, c: char, col: u16) -> char {
        let mirrored = self.on && self.mirrored.get(usize::from(col)) == Some(&true);
        if !mirrored {
            return c;
        }
        mirror(c)
            .or_else(|| {
                BOX_MIRRORS.iter().find_map(|&(a, b)| match c {
                    _ if c == a => Some(b),
                    _ if c == b => Some(a),
                    _ => None,
                })
            })
            .unwrap_or(c)
    }
}

/// Whether `c` is a letter of a right-to-left script whose letters join (Arabic, Syriac,
/// Mandaic, N'Ko, Hanifi Rohingya, Adlam and the like): a word of them is one pin, shaped as a
/// whole. Hebrew and Thaana letters stand alone and keep a cell each.
pub(super) fn joins(c: char) -> bool {
    matches!(
        u32::from(c),
        0x0600..=0x08FF // Arabic, Syriac, Arabic Supplement, Thaana, N'Ko, Samaritan, Mandaic, Arabic Extended
            | 0xFB50..=0xFDFF // Arabic Presentation Forms-A
            | 0xFE70..=0xFEFF // Arabic Presentation Forms-B
            | 0x10D00..=0x10D3F // Hanifi Rohingya
            | 0x10EC0..=0x10EFF // Arabic Extended-C
            | 0x10F30..=0x10FFF // Sogdian to Elymaic, Chorasmian
            | 0x1E900..=0x1E95F // Adlam
    ) && !matches!(u32::from(c), 0x0780..=0x07BF | 0x0800..=0x083F)
        && bidi_class(c).is_rtl()
}

/// Whether `c` must be pinned in a reordered row: it reads right to left, or is an Arabic digit,
/// which the bidi algorithm would move in the shared line.
pub(super) fn is_rtl(c: char) -> bool {
    (c as u32) >= 0x590 && matches!(bidi_class(c), BidiClass::R | BidiClass::AL | BidiClass::AN)
}

/// The cursor at its cell's visual column, its I-beam on the right side of a right-to-left cell.
pub(super) fn place(t: &mut Terminal, mut caret: Caret) -> Caret {
    if let Some(row) = t.visual_row(caret.row) {
        caret.rtl = row.is_rtl(caret.col);
        caret.col = row.visual(caret.col);
    }
    caret
}

#[cfg(test)]
mod tests {
    use termy_engine::{Config, Rgb, TerminalOptions};

    use super::super::Look;
    use super::super::row::Builder;
    use crate::metrics::Metrics;

    /// The shared line and pins of row 0 after `bytes`, on 12 columns.
    fn row(bytes: &str) -> (String, Vec<(u16, u16, String)>) {
        let mut t = Terminal::new(TerminalOptions {
            cols: 12,
            rows: 2,
            ..Default::default()
        });
        t.feed(bytes.as_bytes());
        let metrics = Metrics::measure(&Config::default(), 1.0);
        let look = Look {
            metrics: &metrics,
            selection: None,
            selection_bg: Rgb::default(),
            selection_fg: None,
            hover: None,
            link: None,
            blink_off: false,
            search: None,
            cell_alpha: 1.0,
            fade: None,
        };
        let mut b = Builder::default();
        b.visual.read(&mut t, 0);
        b.scan(&t, 0, &look, Rgb::default(), None, &[]);
        let (line, pins) = b.contents();
        let pins = pins.into_iter().map(|(c, w, s)| (c, w, s.to_owned()));
        (line.to_owned(), pins.collect())
    }

    use super::*;

    #[test]
    fn left_to_right_rows_are_untouched() {
        let (line, pins) = row("hello (x)");
        assert_eq!(line, "hello (x)   ");
        assert!(pins.is_empty());
    }

    #[test]
    fn a_right_to_left_word_is_pinned_in_logical_order_where_it_shows() {
        // "ab سلام!" in a left-to-right paragraph: the Arabic word shows reversed in columns
        // 3-6, pinned whole and in logical order so it joins; "!" stays after it.
        let (line, pins) = row("ab \u{633}\u{644}\u{627}\u{645}!");
        assert_eq!(line, "ab     !    ");
        assert_eq!(pins, [(3, 4, "\u{633}\u{644}\u{627}\u{645}".to_owned())]);
    }

    #[test]
    fn hebrew_letters_keep_a_cell_each() {
        let (_, pins) = row("ab \u{5e9}\u{5dc}\u{5d5}\u{5dd}");
        let pins: Vec<(u16, &str)> = pins.iter().map(|p| (p.0, p.2.as_str())).collect();
        assert_eq!(
            pins,
            [
                (3, "\u{5dd}"),
                (4, "\u{5d5}"),
                (5, "\u{5dc}"),
                (6, "\u{5e9}")
            ]
        );
    }

    #[test]
    fn hebrew_with_marks_and_mirrored_brackets() {
        // A right-to-left paragraph: "שָׁ(ל)" shows as ")ל(שָׁ" from the right edge, the
        // brackets drawn mirrored.
        let (line, pins) = row("\x1b[2 k\u{5e9}\u{5b8}\u{5c1}(\u{5dc})");
        assert_eq!(line, "        ( ) ");
        assert_eq!(
            pins,
            [
                (9, 1, "\u{5dc}".to_owned()),
                (11, 1, "\u{5e9}\u{5b8}\u{5c1}".to_owned())
            ]
        );
    }

    #[test]
    fn arabic_digits_keep_their_order() {
        // Arabic-Indic digits after an Arabic word read left to right; each is pinned.
        let (_, pins) = row("\u{628} \u{661}\u{662}");
        let texts: Vec<&str> = pins.iter().map(|p| p.2.as_str()).collect();
        assert_eq!(texts, ["\u{661}", "\u{662}", "\u{628}"]);
        assert_eq!(pins.iter().map(|p| p.0).collect::<Vec<_>>(), [0, 1, 3]);
    }

    #[test]
    fn box_drawing_mirrors_under_decset_2500() {
        let mut v = Visual::default();
        let mut t = Terminal::new(TerminalOptions {
            cols: 4,
            rows: 1,
            ..Default::default()
        });
        t.feed("\x1b[?2500h\x1b[2 k\u{5d0}\u{250c}".as_bytes());
        v.read(&mut t, 0);
        assert_eq!(v.glyph('\u{250c}', 1), '\u{2510}');
        assert_eq!(v.glyph('(', 1), ')');
        assert_eq!(v.glyph('a', 0), 'a');
    }
}
