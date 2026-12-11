//! ReGIS lexing: commands, option groups, coordinates, strings, pixel vectors and
//! macrographs, from a byte stream that may stop anywhere.

/// Longest option group, coordinate or string; longer ones are dropped.
const MAX_TOKEN: usize = 16 << 10;

/// A coordinate component: a value, and whether it is relative (`+n` / `-n`).
pub(super) type Component = Option<(i32, bool)>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Coord {
    pub x: Component,
    pub y: Component,
}

/// One element of an option group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Item {
    Letter(u8),
    Number(i32),
    Group(Vec<Item>),
    Coord(Coord),
    Str(Vec<u8>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Token {
    /// A command letter, upper case.
    Command(u8),
    /// An option group: its items and its raw text (F runs it as commands).
    Options(Vec<Item>, Vec<u8>),
    Coord(Coord),
    Str(Vec<u8>),
    /// A pixel vector direction, 0-7.
    Digit(u8),
    /// After a string in a Load command: one row of a character's bitmap.
    Hex(u8),
    /// `;`: ends the command.
    End,
    /// `@X`: run macrograph X.
    Invoke(u8),
    /// `@.`: forget every macrograph.
    ClearMacros,
}

#[derive(Debug, Default)]
enum State {
    #[default]
    Top,
    /// Inside `( ... )`: nesting depth, the quote a string inside uses.
    Group {
        depth: u32,
        quote: Option<u8>,
        bracket: bool,
    },
    Bracket,
    Str(u8),
    /// A quote closed a string: the same quote again is a literal one.
    StrQuote(u8),
    At,
    /// `@:`: the macrograph letter comes next.
    DefineName,
    /// Inside a definition, `@` was seen: `;` ends it.
    Define(u8, bool),
    /// After a Load string: hex digits, pairs of them a row.
    Hex(Option<u8>),
}

#[derive(Debug, Default)]
pub(super) struct Lexer {
    state: State,
    buf: Vec<u8>,
    overflow: bool,
    /// The current command, for Load's hex data.
    command: u8,
    /// Finished macrograph definitions, for the interpreter to store.
    pub defined: Vec<(u8, Vec<u8>)>,
}

impl Lexer {
    pub fn push(&mut self, b: u8, out: &mut Vec<Token>) {
        match std::mem::take(&mut self.state) {
            State::Top => self.top(b, out),
            State::Group {
                mut depth,
                mut quote,
                mut bracket,
            } => {
                match (quote, b) {
                    (Some(q), _) if b == q => quote = None,
                    (Some(_), _) => {}
                    (None, b'\'' | b'"') => quote = Some(b),
                    (None, b'[') => bracket = true,
                    (None, b']') => bracket = false,
                    (None, b'(') if !bracket => depth += 1,
                    (None, b')') if !bracket => depth -= 1,
                    _ => {}
                }
                if depth == 0 {
                    let raw = std::mem::take(&mut self.buf);
                    if !std::mem::take(&mut self.overflow) {
                        out.push(Token::Options(items(&raw), raw));
                    }
                    return;
                }
                self.keep(b);
                self.state = State::Group {
                    depth,
                    quote,
                    bracket,
                };
            }
            State::Bracket => {
                if b == b']' {
                    let raw = std::mem::take(&mut self.buf);
                    if !std::mem::take(&mut self.overflow) {
                        out.push(Token::Coord(coord(&raw)));
                    }
                } else {
                    self.keep(b);
                    self.state = State::Bracket;
                }
            }
            State::Str(q) => {
                if b == q {
                    self.state = State::StrQuote(q);
                } else {
                    self.keep(b);
                    self.state = State::Str(q);
                }
            }
            State::StrQuote(q) => {
                if b == q {
                    self.keep(b);
                    self.state = State::Str(q);
                } else {
                    let s = std::mem::take(&mut self.buf);
                    if !std::mem::take(&mut self.overflow) {
                        out.push(Token::Str(s));
                    }
                    if self.command == b'L' {
                        self.state = State::Hex(None);
                    }
                    self.push(b, out);
                }
            }
            State::At => match b {
                b':' => self.state = State::DefineName,
                b'.' => out.push(Token::ClearMacros),
                b'A'..=b'Z' | b'a'..=b'z' => out.push(Token::Invoke(b.to_ascii_uppercase())),
                _ => {}
            },
            State::DefineName => {
                if b.is_ascii_alphabetic() {
                    self.buf.clear();
                    self.state = State::Define(b.to_ascii_uppercase(), false);
                }
            }
            State::Define(name, at) => match (at, b) {
                (true, b';') => {
                    let body = std::mem::take(&mut self.buf);
                    if !std::mem::take(&mut self.overflow) {
                        self.defined.push((name, body));
                    }
                }
                (true, _) => {
                    self.keep(b'@');
                    self.keep(b);
                    self.state = State::Define(name, b == b'@');
                }
                (false, b'@') => self.state = State::Define(name, true),
                (false, _) => {
                    self.keep(b);
                    self.state = State::Define(name, false);
                }
            },
            State::Hex(high) => match ((b as char).to_digit(16), high) {
                (Some(d), Some(h)) => {
                    out.push(Token::Hex(h << 4 | d as u8));
                    self.state = State::Hex(None);
                }
                (Some(d), None) => self.state = State::Hex(Some(d as u8)),
                (None, _) if matches!(b, b',' | b' ' | b'\r' | b'\n') => {
                    self.state = State::Hex(None)
                }
                (None, _) => self.top(b, out),
            },
        }
    }

    fn top(&mut self, b: u8, out: &mut Vec<Token>) {
        self.buf.clear();
        self.overflow = false;
        match b {
            b'(' => {
                self.state = State::Group {
                    depth: 1,
                    quote: None,
                    bracket: false,
                }
            }
            b'[' => self.state = State::Bracket,
            b'\'' | b'"' => self.state = State::Str(b),
            b'0'..=b'7' => out.push(Token::Digit(b - b'0')),
            b';' => out.push(Token::End),
            b'@' => self.state = State::At,
            b'A'..=b'Z' | b'a'..=b'z' => {
                self.command = b.to_ascii_uppercase();
                out.push(Token::Command(self.command));
            }
            _ => {}
        }
    }

    fn keep(&mut self, b: u8) {
        if self.buf.len() < MAX_TOKEN {
            self.buf.push(b);
        } else {
            self.overflow = true;
        }
    }
}

/// `x,y` with either part empty, signed for relative.
fn coord(raw: &[u8]) -> Coord {
    let mut parts = raw.split(|&b| b == b',');
    let mut component = || {
        let part: Vec<u8> = parts
            .next()?
            .iter()
            .copied()
            .filter(|b| !b.is_ascii_whitespace())
            .collect();
        let relative = matches!(part.first(), Some(b'+' | b'-'));
        let value = std::str::from_utf8(&part).ok()?.parse::<i64>().ok()?;
        Some((value.clamp(-1_000_000, 1_000_000) as i32, relative))
    };
    Coord {
        x: component(),
        y: component(),
    }
}

/// The items of an option group's text.
pub(super) fn items(raw: &[u8]) -> Vec<Item> {
    nested_items(raw, 0)
}

fn nested_items(raw: &[u8], depth: usize) -> Vec<Item> {
    if depth >= 16 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i < raw.len() && out.len() < 1024 {
        let b = raw[i];
        match b {
            b'(' => {
                let end = matching(raw, i, b'(', b')');
                out.push(Item::Group(nested_items(&raw[i + 1..end], depth + 1)));
                i = end + 1;
            }
            b'[' => {
                let end = raw[i..]
                    .iter()
                    .position(|&c| c == b']')
                    .map_or(raw.len(), |p| i + p);
                out.push(Item::Coord(coord(&raw[i + 1..end])));
                i = end + 1;
            }
            b'\'' | b'"' => {
                let mut s = Vec::new();
                let mut j = i + 1;
                while j < raw.len() {
                    if raw[j] == b {
                        if raw.get(j + 1) == Some(&b) {
                            s.push(b);
                            j += 2;
                            continue;
                        }
                        break;
                    }
                    s.push(raw[j]);
                    j += 1;
                }
                out.push(Item::Str(s));
                i = j + 1;
            }
            b'+' | b'-' | b'0'..=b'9' => {
                let start = i;
                i += 1;
                while i < raw.len() && raw[i].is_ascii_digit() {
                    i += 1;
                }
                // A fraction (H120.5) is cut to its integer part.
                if raw.get(i) == Some(&b'.') {
                    let int_end = i;
                    i += 1;
                    while i < raw.len() && raw[i].is_ascii_digit() {
                        i += 1;
                    }
                    push_number(&raw[start..int_end], &mut out);
                } else {
                    push_number(&raw[start..i], &mut out);
                }
            }
            b'A'..=b'Z' | b'a'..=b'z' => {
                out.push(Item::Letter(b.to_ascii_uppercase()));
                i += 1;
            }
            _ => i += 1,
        }
    }
    out
}

fn push_number(text: &[u8], out: &mut Vec<Item>) {
    if let Some(n) = std::str::from_utf8(text)
        .ok()
        .and_then(|t| t.parse::<i64>().ok())
    {
        out.push(Item::Number(n.clamp(-1_000_000, 1_000_000) as i32));
    }
}

/// The index of the bracket closing the one at `open`, or the end.
fn matching(raw: &[u8], open: usize, l: u8, r: u8) -> usize {
    let mut depth = 0;
    for (i, &b) in raw.iter().enumerate().skip(open) {
        if b == l {
            depth += 1;
        } else if b == r {
            depth -= 1;
            if depth == 0 {
                return i;
            }
        }
    }
    raw.len()
}

crate::snapshot::variants!(State { 0=>Top, 1=>Group {depth,quote,bracket}, 2=>Bracket, 3=>Str(q), 4=>StrQuote(q), 5=>At, 6=>DefineName, 7=>Define(c,b), 8=>Hex(n) });
crate::snapshot::record!(
    Lexer {
        state,
        buf,
        overflow,
        command,
        defined
    },
    |v| v.buf.len() <= MAX_TOKEN
        && v.defined.is_empty()
        && match v.state {
            State::Define(c, _) => c.is_ascii_uppercase(),
            State::Group { depth, .. } => depth > 0 && depth <= 1 << 24,
            State::Hex(Some(n)) => n <= 15,
            _ => true,
        }
);
