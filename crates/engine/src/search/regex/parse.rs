//! The pattern syntax: a subset of Rust's `regex` crate that covers what people type into a
//! terminal's search field. Literals and escapes, `.`, classes with ranges, negation and
//! `\d \w \s` (and their negations), the anchors `^ $ \A \z \b \B`, groups (plain,
//! non-capturing, named), alternation, the quantifiers `* + ? {m} {m,} {m,n}` greedy or lazy,
//! and the `i` flag (`(?i)`, `(?-i)`, `(?i:...)`). A `{` or `}` that doesn't form a
//! quantifier is a literal, as in most other tools. Backreferences, lookaround, `\p{..}`
//! classes, nested classes and set operations are reported as errors.

use super::RegexError;

/// Most repetitions a `{m,n}` asks for.
const MAX_REPEAT: u32 = 1000;
/// Deepest group nesting.
const MAX_DEPTH: usize = 96;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Node {
    Empty,
    /// A code point; folded (`fold` true) when the case-insensitive flag is on.
    Char(char, bool),
    Any,
    Class(Class),
    Look(Look),
    Concat(Vec<Node>),
    Alt(Vec<Node>),
    Repeat {
        node: Box<Node>,
        min: u32,
        max: Option<u32>,
        greedy: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Look {
    /// `^`, `\A`: the start of the line.
    Start,
    /// `$`, `\z`: the end of the line.
    End,
    WordBoundary,
    NotWordBoundary,
    /// `\<`: a word starts here.
    WordStart,
    /// `\>`: a word ends here.
    WordEnd,
}

/// `\d`, `\w`, `\s` and their negations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Perl {
    Digit,
    Word,
    Space,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Class {
    /// Inclusive ranges, sorted and merged.
    pub ranges: Vec<(char, char)>,
    /// Perl classes in the set, each possibly negated.
    pub perls: Vec<(Perl, bool)>,
    pub negated: bool,
    /// Case-insensitive: a character also matches through its other case.
    pub fold: bool,
}

/// A parsed pattern and whether it has an uppercase letter among its literals (for smart
/// case; escapes like `\W` don't count).
pub(super) struct Parsed {
    pub node: Node,
    pub uppercase: bool,
}

pub(super) fn parse(pattern: &str, fold: bool) -> Result<Parsed, RegexError> {
    let mut p = Parser {
        src: pattern,
        pos: 0,
        fold,
        depth: 0,
        repeats: 0,
        uppercase: false,
    };
    if pattern.len() > 64 * 1024 {
        return Err(p.error(0, "pattern too large"));
    }
    let node = p.alternation()?;
    if p.pos < p.src.len() {
        // Only an unmatched ')' stops an alternation early.
        return Err(p.error(p.pos, "unopened group: ')' without '('"));
    }
    Ok(Parsed {
        node,
        uppercase: p.uppercase,
    })
}

struct Parser<'a> {
    src: &'a str,
    pos: usize,
    /// The case-insensitive flag where the parser is.
    fold: bool,
    depth: usize,
    repeats: usize,
    uppercase: bool,
}

impl Parser<'_> {
    fn error(&self, pos: usize, msg: &str) -> RegexError {
        RegexError {
            pos,
            msg: msg.to_owned(),
        }
    }

    fn peek(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
    }

    fn peek_at(&self, ahead: usize) -> Option<char> {
        self.src[self.pos..].chars().nth(ahead)
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.pos += c.len_utf8();
            true
        } else {
            false
        }
    }

    fn literal(&mut self, c: char) -> Node {
        if c.is_uppercase() {
            self.uppercase = true;
        }
        Node::Char(if self.fold { super::fold(c) } else { c }, self.fold)
    }

    fn alternation(&mut self) -> Result<Node, RegexError> {
        let mut branches = vec![self.concat()?];
        while self.eat('|') {
            branches.push(self.concat()?);
        }
        Ok(if branches.len() == 1 {
            branches.pop().unwrap()
        } else {
            Node::Alt(branches)
        })
    }

    fn concat(&mut self) -> Result<Node, RegexError> {
        let mut items = Vec::new();
        while let Some(c) = self.peek() {
            if c == '|' || c == ')' {
                break;
            }
            let previous = std::mem::take(&mut self.repeats);
            let Some(atom) = self.atom()? else {
                self.repeats = previous;
                continue;
            };
            items.push(self.quantifiers(atom)?);
            self.repeats = self.repeats.max(previous);
        }
        Ok(match items.len() {
            0 => Node::Empty,
            1 => items.pop().unwrap(),
            _ => Node::Concat(items),
        })
    }

    /// One atom, or `None` for a flag group like `(?i)` that only changes flags.
    fn atom(&mut self) -> Result<Option<Node>, RegexError> {
        let start = self.pos;
        let c = self.bump().expect("caller peeked");
        Ok(Some(match c {
            '(' => return self.group(start),
            '[' => Node::Class(self.class(start)?),
            '.' => Node::Any,
            '^' => Node::Look(Look::Start),
            '$' => Node::Look(Look::End),
            '\\' => self.escape(start)?,
            '*' | '+' | '?' => {
                return Err(self.error(start, "repetition operator missing expression"));
            }
            '{' if self.repetition_ahead(start) => {
                return Err(self.error(start, "repetition operator missing expression"));
            }
            c => self.literal(c),
        }))
    }

    /// Whether a `{` at `start` (already consumed) opens a valid `{m}`, `{m,}` or `{m,n}`.
    fn repetition_ahead(&self, start: usize) -> bool {
        let rest = &self.src[start + 1..];
        let Some(close) = rest.find(|c: char| !c.is_ascii_digit() && c != ',') else {
            return false;
        };
        if rest.as_bytes()[close] != b'}' {
            return false;
        }
        let body = &rest[..close];
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        match body.split_once(',') {
            None => digits(body),
            Some((m, n)) => digits(m) && (n.is_empty() || digits(n)),
        }
    }

    fn quantifiers(&mut self, mut atom: Node) -> Result<Node, RegexError> {
        loop {
            let at = self.pos;
            let (min, max) = match self.peek() {
                Some('*') => (0, None),
                Some('+') => (1, None),
                Some('?') => (0, Some(1)),
                Some('{') if self.repetition_ahead(at) => (0, Some(0)),
                _ => return Ok(atom),
            };
            let (min, max) = if self.bump() == Some('{') {
                self.counts(at)?
            } else {
                (min, max)
            };
            let greedy = !self.eat('?');
            self.repeats += 1;
            if self.repeats > MAX_DEPTH {
                return Err(self.error(at, "repetitions nested too deep"));
            }
            atom = Node::Repeat {
                node: Box::new(atom),
                min,
                max,
                greedy,
            };
        }
    }

    /// The counts of a `{m}`, `{m,}` or `{m,n}` whose `{` (at `at`) was just read; reads
    /// through its `}`.
    fn counts(&mut self, at: usize) -> Result<(u32, Option<u32>), RegexError> {
        let close = self.src[self.pos..].find('}').expect("checked") + self.pos;
        let body = &self.src[self.pos..close];
        self.pos = close + 1;
        let number = |s: &str| {
            s.parse::<u32>()
                .ok()
                .filter(|&n| n <= MAX_REPEAT)
                .ok_or_else(|| self.error(at, "repetition count over 1000"))
        };
        let (min, max) = match body.split_once(',') {
            None => {
                let n = number(body)?;
                (n, Some(n))
            }
            Some((m, "")) => (number(m)?, None),
            Some((m, n)) => (number(m)?, Some(number(n)?)),
        };
        if max.is_some_and(|max| max < min) {
            return Err(self.error(
                at,
                "invalid repetition range: the minimum is over the maximum",
            ));
        }
        Ok((min, max))
    }

    /// After a `(` at `start`.
    fn group(&mut self, start: usize) -> Result<Option<Node>, RegexError> {
        if self.depth >= MAX_DEPTH {
            return Err(self.error(start, "groups nested too deep"));
        }
        let outer = self.fold;
        if self.eat('?') {
            match self.peek() {
                Some(':') => {
                    self.bump();
                }
                Some('P') if self.peek_at(1) == Some('<') => {
                    self.bump();
                    self.bump();
                    self.group_name(start)?;
                }
                Some('<') if !matches!(self.peek_at(1), Some('=' | '!')) => {
                    self.bump();
                    self.group_name(start)?;
                }
                Some('=' | '!' | '<') => {
                    return Err(self.error(start, "lookaround is not supported"));
                }
                _ => {
                    if self.flags(start)? {
                        // `(?flags)`: changes the flags for the rest of the enclosing group.
                        return Ok(None);
                    }
                }
            }
        }
        self.depth += 1;
        let node = self.alternation()?;
        self.depth -= 1;
        self.fold = outer;
        if !self.eat(')') {
            return Err(self.error(start, "unclosed group"));
        }
        Ok(Some(node))
    }

    fn group_name(&mut self, start: usize) -> Result<(), RegexError> {
        let name_start = self.pos;
        while let Some(c) = self.peek() {
            if c == '>' {
                if self.pos == name_start {
                    return Err(self.error(start, "empty group name"));
                }
                self.bump();
                return Ok(());
            }
            if !(c.is_alphanumeric() || c == '_' || c == '.' || c == '[' || c == ']') {
                return Err(self.error(self.pos, "invalid character in group name"));
            }
            self.bump();
        }
        Err(self.error(start, "unclosed group name"))
    }

    /// Flags after `(?`: true for `(?flags)`, false for `(?flags:` (the group goes on).
    fn flags(&mut self, start: usize) -> Result<bool, RegexError> {
        let mut negate = false;
        let mut any = false;
        loop {
            let at = self.pos;
            match self.bump() {
                Some('i') => {
                    self.fold = !negate;
                    any = true;
                }
                // Dot-matches-newline and multi-line change nothing: a line has no newlines
                // and `^`/`$` already anchor at its ends.
                Some('s' | 'm') => any = true,
                Some('-') if !negate => negate = true,
                Some(':') if any || negate => return Ok(false),
                Some(')') if any => return Ok(true),
                Some('x' | 'U' | 'u' | 'R') => {
                    return Err(self.error(at, "only the i, m and s flags are supported"));
                }
                Some(_) => return Err(self.error(at, "unrecognized flag")),
                None => return Err(self.error(start, "unclosed group")),
            }
        }
    }

    /// After a `\` at `start`, outside a class.
    fn escape(&mut self, start: usize) -> Result<Node, RegexError> {
        let Some(c) = self.bump() else {
            return Err(self.error(start, "incomplete escape at the end of the pattern"));
        };
        Ok(match c {
            'd' | 'D' | 'w' | 'W' | 's' | 'S' => Node::Class(Class {
                perls: vec![perl(c)],
                fold: false,
                ..Class::default()
            }),
            'b' => Node::Look(Look::WordBoundary),
            'B' => Node::Look(Look::NotWordBoundary),
            'A' => Node::Look(Look::Start),
            'z' => Node::Look(Look::End),
            '<' => Node::Look(Look::WordStart),
            '>' => Node::Look(Look::WordEnd),
            _ => {
                let c = self.escaped_char(c, start)?;
                self.literal(c)
            }
        })
    }

    /// The character an escape that stands for one character means (`\.`, `\t`, `\x41`).
    fn escaped_char(&mut self, c: char, start: usize) -> Result<char, RegexError> {
        Ok(match c {
            't' => '\t',
            'n' => '\n',
            'r' => '\r',
            'f' => '\x0c',
            'v' => '\x0b',
            'a' => '\x07',
            'x' => return self.hex(start, 2),
            'u' => return self.hex(start, 4),
            'U' => return self.hex(start, 8),
            '0'..='9' => {
                return Err(self.error(start, "backreferences are not supported"));
            }
            'p' | 'P' => {
                return Err(self.error(start, "Unicode classes (\\p) are not supported"));
            }
            'k' => return Err(self.error(start, "backreferences are not supported")),
            c if c.is_ascii_punctuation() || c == ' ' => c,
            _ => return Err(self.error(start, "unrecognized escape")),
        })
    }

    /// `\xHH`, `\uHHHH`, `\UHHHHHHHH` (`digits` hex digits) or `\x{H..}`.
    fn hex(&mut self, start: usize, digits: usize) -> Result<char, RegexError> {
        let text = if self.eat('{') {
            let Some(len) = self.src[self.pos..].find('}') else {
                return Err(self.error(start, "unclosed hex escape"));
            };
            let text = &self.src[self.pos..self.pos + len];
            self.pos += len + 1;
            text
        } else {
            let end = self.src[self.pos..]
                .char_indices()
                .nth(digits)
                .map_or(self.src.len(), |(i, _)| self.pos + i);
            let text = &self.src[self.pos..end];
            if text.chars().count() != digits {
                return Err(self.error(start, "incomplete hex escape"));
            }
            self.pos = end;
            text
        };
        if text.is_empty() || text.len() > 8 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(self.error(start, "invalid hex escape"));
        }
        u32::from_str_radix(text, 16)
            .ok()
            .and_then(char::from_u32)
            .ok_or_else(|| self.error(start, "hex escape is not a Unicode scalar value"))
    }

    /// After a `[` at `start`.
    fn class(&mut self, start: usize) -> Result<Class, RegexError> {
        let mut class = Class {
            fold: self.fold,
            ..Class::default()
        };
        class.negated = self.eat('^');
        let mut first = true;
        loop {
            let at = self.pos;
            let Some(c) = self.bump() else {
                return Err(self.error(start, "unclosed character class"));
            };
            let lo = match c {
                ']' if !first => break,
                '[' if self.peek() == Some(':') => {
                    self.posix(at, &mut class)?;
                    first = false;
                    continue;
                }
                '[' => {
                    return Err(self.error(at, "nested classes are not supported; escape it: \\["));
                }
                '&' | '-' | '~' if self.peek() == Some(c) && !first => {
                    return Err(self.error(at, "class set operations are not supported"));
                }
                '\\' => match self.peek() {
                    Some(e @ ('d' | 'D' | 'w' | 'W' | 's' | 'S')) => {
                        self.bump();
                        class.perls.push(perl(e));
                        first = false;
                        continue;
                    }
                    Some(e) => {
                        self.bump();
                        self.escaped_char(e, at)?
                    }
                    None => return Err(self.error(at, "incomplete escape")),
                },
                c => c,
            };
            first = false;
            let hi = if self.peek() == Some('-') && !matches!(self.peek_at(1), Some(']') | None) {
                self.bump();
                let at_hi = self.pos;
                let hi = match self.bump() {
                    Some('\\') => {
                        let Some(e) = self.bump() else {
                            return Err(self.error(at_hi, "incomplete escape"));
                        };
                        if matches!(e, 'd' | 'D' | 'w' | 'W' | 's' | 'S') {
                            return Err(self.error(at_hi, "a range can't end in a class"));
                        }
                        self.escaped_char(e, at_hi)?
                    }
                    Some('[') => {
                        return Err(self.error(at_hi, "nested classes are not supported"));
                    }
                    Some(c) => c,
                    None => return Err(self.error(start, "unclosed character class")),
                };
                if hi < lo {
                    return Err(self.error(at, "invalid class range: the start is after the end"));
                }
                hi
            } else {
                lo
            };
            if lo.is_uppercase() || hi.is_uppercase() {
                self.uppercase = true;
            }
            class.ranges.push((lo, hi));
        }
        class.ranges.sort_unstable();
        let mut merged: Vec<(char, char)> = Vec::with_capacity(class.ranges.len());
        for (lo, hi) in class.ranges.drain(..) {
            match merged.last_mut() {
                Some(last) if (lo as u32) <= (last.1 as u32).saturating_add(1) => {
                    last.1 = last.1.max(hi);
                }
                _ => merged.push((lo, hi)),
            }
        }
        class.ranges = merged;
        Ok(class)
    }
}

impl Parser<'_> {
    /// A POSIX class like `[:alpha:]` (ASCII, as in Rust's regex) whose `[` is at `at`.
    fn posix(&mut self, at: usize, class: &mut Class) -> Result<(), RegexError> {
        self.bump();
        let negated = self.eat('^');
        let Some(len) = self.src[self.pos..].find(":]") else {
            return Err(self.error(at, "unclosed POSIX class"));
        };
        let name = &self.src[self.pos..self.pos + len];
        self.pos += len + 2;
        let ranges: &[(char, char)] = match name {
            "alnum" => &[('0', '9'), ('A', 'Z'), ('a', 'z')],
            "alpha" => &[('A', 'Z'), ('a', 'z')],
            "ascii" => &[('\0', '\x7f')],
            "blank" => &[('\t', '\t'), (' ', ' ')],
            "cntrl" => &[('\0', '\x1f'), ('\x7f', '\x7f')],
            "digit" => &[('0', '9')],
            "graph" => &[('!', '~')],
            "lower" => &[('a', 'z')],
            "print" => &[(' ', '~')],
            "punct" => &[('!', '/'), (':', '@'), ('[', '`'), ('{', '~')],
            "space" => &[('\t', '\r'), (' ', ' ')],
            "upper" => &[('A', 'Z')],
            "word" => &[('0', '9'), ('A', 'Z'), ('_', '_'), ('a', 'z')],
            "xdigit" => &[('0', '9'), ('A', 'F'), ('a', 'f')],
            _ => return Err(self.error(at, "unknown POSIX class")),
        };
        if negated {
            class.ranges.extend(complement(ranges));
        } else {
            class.ranges.extend_from_slice(ranges);
        }
        Ok(())
    }
}

/// Every code point outside the sorted, disjoint `ranges`.
fn complement(ranges: &[(char, char)]) -> Vec<(char, char)> {
    let mut out = Vec::new();
    let mut next = 0u32;
    for &(lo, hi) in ranges {
        if (lo as u32) > next {
            out.push((next, lo as u32 - 1));
        }
        next = hi as u32 + 1;
    }
    out.push((next, char::MAX as u32));
    // Split around the surrogates, which aren't characters.
    out.into_iter()
        .flat_map(|(lo, hi)| {
            let below = (lo < 0xd800).then(|| (lo, hi.min(0xd7ff)));
            let above = (hi > 0xdfff).then(|| (lo.max(0xe000), hi));
            [below, above].into_iter().flatten()
        })
        .filter(|&(lo, hi)| lo <= hi)
        .map(|(lo, hi)| (char::from_u32(lo).unwrap(), char::from_u32(hi).unwrap()))
        .collect()
}

fn perl(c: char) -> (Perl, bool) {
    match c {
        'd' => (Perl::Digit, false),
        'D' => (Perl::Digit, true),
        'w' => (Perl::Word, false),
        'W' => (Perl::Word, true),
        's' => (Perl::Space, false),
        _ => (Perl::Space, true),
    }
}
