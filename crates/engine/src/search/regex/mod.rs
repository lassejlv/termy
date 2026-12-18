//! Regular expressions for search: a pattern ([`parse`]) compiled to a Thompson NFA
//! ([`compile`]) and run by a Pike VM ([`vm`]), so time is linear in the text times the
//! pattern's size and no pattern can make it backtrack. Matching runs over the code points of
//! a logical line ([`scan`]) and only starts and ends on cell boundaries.
//!
//! Case-insensitive matching folds each code point to its lowercase form when that is one
//! code point, as the literal search does. `\d` is a decimal digit in any script (Unicode
//! Nd); `\s` is Unicode white space; `\w` is Unicode letters and numbers
//! (`char::is_alphanumeric`), marks, `_` and the other connector punctuation.

mod compile;
mod parse;
pub(super) mod scan;
pub(super) mod vm;

use std::fmt;

use super::fold_char as fold;
use crate::width::{ClusterClass, props};
use parse::{Class, Perl};

pub(crate) use compile::Program;

/// Most instructions a compiled pattern may have; `a{1000}{1000}` is refused, not built.
const MAX_INSTS: usize = 10_000;

/// A pattern the regex syntax doesn't accept: what is wrong and where (a byte offset into
/// the pattern).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegexError {
    pub pos: usize,
    pub msg: String,
}

impl fmt::Display for RegexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} at byte {}", self.msg, self.pos)
    }
}

impl std::error::Error for RegexError {}

/// A compiled pattern.
#[derive(Clone, Debug)]
pub(crate) struct Regex {
    pub program: Program,
    /// The text the pattern matches when it is plain text, and whether case-insensitively.
    pub literal: Option<(String, bool)>,
}

impl Regex {
    /// Compiles `pattern`; `fold` is the case-insensitive flag before any `(?i)`, or `None`
    /// for smart case (insensitive unless a literal has an uppercase letter).
    pub fn new(pattern: &str, fold: Option<bool>) -> Result<Regex, RegexError> {
        if pattern.is_empty() {
            return Err(RegexError {
                pos: 0,
                msg: "empty pattern".to_owned(),
            });
        }
        let parsed = match fold {
            Some(fold) => parse::parse(pattern, fold)?,
            None => {
                let sensitive = parse::parse(pattern, false)?;
                if sensitive.uppercase {
                    sensitive
                } else {
                    parse::parse(pattern, true)?
                }
            }
        };
        let program = compile::compile(&parsed.node, pattern.len())?;
        Ok(Regex {
            program,
            literal: literal(&parsed.node),
        })
    }
}

/// `\w`: letters, digits, marks, joiners and connector punctuation.
#[inline]
pub(crate) fn is_word(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_alphanumeric() || c == '_';
    }
    c.is_alphanumeric()
        || matches!(
            c,
            '\u{203f}' | '\u{2040}' | '\u{2054}' | '\u{fe33}' | '\u{fe34}' | '\u{fe4d}'
                ..='\u{fe4f}' | '\u{ff3f}'
        )
        || matches!(
            props(c as u32).class(),
            ClusterClass::Extend
                | ClusterClass::ExtendNoConjunct
                | ClusterClass::Linker
                | ClusterClass::Zwj
                | ClusterClass::SpacingMark
        )
}

/// The text a pattern of plain characters (all folded or none) matches.
fn literal(node: &parse::Node) -> Option<(String, bool)> {
    let chars: Vec<(char, bool)> = match node {
        parse::Node::Char(c, fold) => vec![(*c, *fold)],
        parse::Node::Concat(items) => items
            .iter()
            .map(|item| match item {
                parse::Node::Char(c, fold) => Some((*c, *fold)),
                _ => None,
            })
            .collect::<Option<_>>()?,
        _ => return None,
    };
    let fold = chars[0].1;
    chars
        .iter()
        .all(|&(_, f)| f == fold)
        .then(|| (chars.iter().map(|&(c, _)| c).collect(), fold))
}

/// The zero of every run of ten decimal digits (general category Nd) in Unicode 17, from
/// UnicodeData.txt.
const DIGIT_ZEROS: [u32; 77] = [
    0x30, 0x660, 0x6f0, 0x7c0, 0x966, 0x9e6, 0xa66, 0xae6, 0xb66, 0xbe6, 0xc66, 0xce6, 0xd66,
    0xde6, 0xe50, 0xed0, 0xf20, 0x1040, 0x1090, 0x17e0, 0x1810, 0x1946, 0x19d0, 0x1a80, 0x1a90,
    0x1b50, 0x1bb0, 0x1c40, 0x1c50, 0xa620, 0xa8d0, 0xa900, 0xa9d0, 0xa9f0, 0xaa50, 0xabf0, 0xff10,
    0x104a0, 0x10d30, 0x10d40, 0x11066, 0x110f0, 0x11136, 0x111d0, 0x112f0, 0x11450, 0x114d0,
    0x11650, 0x116c0, 0x116d0, 0x116da, 0x11730, 0x118e0, 0x11950, 0x11bf0, 0x11c50, 0x11d50,
    0x11da0, 0x11de0, 0x11f50, 0x16130, 0x16a60, 0x16ac0, 0x16b50, 0x16d70, 0x1ccf0, 0x1d7ce,
    0x1d7d8, 0x1d7e2, 0x1d7ec, 0x1d7f6, 0x1e140, 0x1e2f0, 0x1e4f0, 0x1e5f1, 0x1e950, 0x1fbf0,
];

/// `\d`: a decimal digit in any script.
#[inline]
pub(crate) fn is_digit(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_digit();
    }
    let c = c as u32;
    let i = DIGIT_ZEROS.partition_point(|&zero| zero <= c);
    i > 0 && c - DIGIT_ZEROS[i - 1] < 10
}

fn perl_matches(perl: Perl, c: char) -> bool {
    match perl {
        Perl::Digit => is_digit(c),
        Perl::Word => is_word(c),
        Perl::Space => c.is_whitespace(),
    }
}

impl Class {
    fn contains_raw(&self, c: char) -> bool {
        let in_ranges = self
            .ranges
            .binary_search_by(|&(lo, hi)| {
                if hi < c {
                    std::cmp::Ordering::Less
                } else if lo > c {
                    std::cmp::Ordering::Greater
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .is_ok();
        in_ranges
            || self
                .perls
                .iter()
                .any(|&(perl, negated)| perl_matches(perl, c) != negated)
    }

    /// Whether the class matches `c`; a case-insensitive class also through `c`'s other
    /// case.
    #[inline]
    pub(crate) fn matches(&self, c: char) -> bool {
        let mut hit = self.contains_raw(c);
        if !hit && self.fold {
            let lower = fold(c);
            hit = (lower != c && self.contains_raw(lower))
                || {
                    let mut upper = c.to_uppercase();
                    matches!((upper.next(), upper.next()), (Some(u), None) if u != c && self.contains_raw(u))
                };
        }
        hit != self.negated
    }
}

#[cfg(test)]
mod tests {
    use super::super::Query;
    use super::Regex;
    use crate::{Terminal, TerminalOptions};

    /// The skip to the literal prefix finds what reading every code point finds.
    #[test]
    fn the_prefix_scan_agrees_with_the_full_scan() {
        const PIECES: &[&str] = &[
            "ab",
            "Ab",
            "a b",
            " ",
            "  ",
            "ba",
            "aB",
            "\u{4e2d}",
            "e\u{301}",
            "a\u{301}",
            "\u{212a}",
            "k",
            "\r\n",
            "\x1b[3C",
            "x",
            "bb",
            "\u{1f600}",
        ];
        const PATTERNS: &[&str] = &[
            "ab", "a.", "ab+", "b a", " a", "a\\w", "\\bab", "^ab", "a\\b", "e.", "k", "ka", "  ",
            " ", "ab|x", "x\\s*b", "a.*b",
        ];
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as usize % n
        };
        for _ in 0..300 {
            let cols = 3 + next(10) as u16;
            let mut t = Terminal::new(TerminalOptions {
                cols,
                rows: 4,
                scrollback_lines: 20,
                ..Default::default()
            });
            let input: String = (0..80).map(|_| PIECES[next(PIECES.len())]).collect();
            t.feed(input.as_bytes());
            for pattern in PATTERNS {
                for fold in [false, true] {
                    let fast = Query {
                        chars: Vec::new(),
                        prefix: Vec::new(),
                        fold: false,
                        ascii: None,
                        regex: Some(Box::new(Regex::new(pattern, Some(fold)).unwrap())),
                    };
                    let mut slow = fast.clone();
                    let program = &mut slow.regex.as_mut().unwrap().program;
                    program.prefixes.clear();
                    program.first = None;
                    let haystack = t.haystack();
                    assert_eq!(
                        haystack.find_all(&fast),
                        haystack.find_all(&slow),
                        "/{pattern}/ fold {fold} in {input:?} at {cols} columns"
                    );
                }
            }
        }
    }
}
