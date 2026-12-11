//! `prettify_config`: the config file rewritten canonically formatted, comments kept.
//!
//! Only layout changes, never meaning: keys lose needless quotes and spaces around dots,
//! `key = value` gets one space each side of `=`, arrays and inline tables get canonical
//! spacing (an array that fits on one line and holds no comments goes on one line, otherwise
//! one element per line, indented four spaces, with trailing commas), a header loses inner
//! spaces, trailing comments in a block of lines line up, runs of blank lines become one, each
//! header (with the comments right above it) follows one blank line, and the file ends with one
//! newline. Strings, numbers and comment text stay exactly as written, and entries keep their
//! order. A file that doesn't parse is left alone.

use super::toml::{self, ParseError};

/// The widest array printed on one line, in characters.
const LINE: usize = 100;
/// Code wider than this keeps its trailing comment two spaces away instead of lining it up.
const ALIGN_MAX: usize = 64;

/// `src` canonically formatted, or why it doesn't parse.
pub fn prettify(src: &str) -> Result<String, ParseError> {
    toml::parse(src)?;
    let src = src.replace("\r\n", "\n");
    let tokens = lex(&src);
    let lines = Parser { tokens, at: 0 }.lines();
    Ok(print(&lines))
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Tok<'a> {
    /// A quoted string, quotes included.
    Str(&'a str),
    /// A run of anything else that isn't space or punctuation: numbers, booleans, bare keys.
    Word(&'a str),
    Punct(char),
    /// A comment from `#` to the end of the line, trailing spaces dropped.
    Comment(&'a str),
    Newline,
}

fn is_word(b: u8) -> bool {
    !matches!(
        b,
        b' ' | b'\t'
            | b'\r'
            | b'\n'
            | b'#'
            | b'"'
            | b'\''
            | b'['
            | b']'
            | b'{'
            | b'}'
            | b','
            | b'='
    )
}

fn lex(src: &str) -> Vec<Tok<'_>> {
    let bytes = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        match b {
            b'\n' => {
                out.push(Tok::Newline);
                i += 1;
            }
            b' ' | b'\t' | b'\r' => i += 1,
            b'#' => {
                let end = src[i..].find('\n').map_or(src.len(), |n| i + n);
                out.push(Tok::Comment(src[i..end].trim_end()));
                i = end;
            }
            b'"' | b'\'' => {
                let mut j = i + 1;
                while j < bytes.len() && bytes[j] != b && bytes[j] != b'\n' {
                    j += if b == b'"' && bytes[j] == b'\\' { 2 } else { 1 };
                }
                let end = (j + 1).min(bytes.len());
                out.push(Tok::Str(&src[i..end]));
                i = end;
            }
            b'[' | b']' | b'{' | b'}' | b',' | b'=' => {
                out.push(Tok::Punct(b as char));
                i += 1;
            }
            _ => {
                let mut j = i;
                while j < bytes.len() && is_word(bytes[j]) {
                    j += 1;
                }
                out.push(Tok::Word(&src[i..j]));
                i = j;
            }
        }
    }
    out
}

/// A value as it will be printed.
#[derive(Debug, PartialEq)]
enum Val {
    Atom(String),
    Array(Vec<Elem>),
    Table(Vec<(String, Val)>),
}

#[derive(Debug, PartialEq)]
enum Elem {
    Value(Val, Option<String>),
    Comment(String),
}

#[derive(Debug, PartialEq)]
enum Line {
    Blank,
    Comment(String),
    Header(String, Option<String>),
    Pair(String, Val, Option<String>),
}

struct Parser<'a> {
    tokens: Vec<Tok<'a>>,
    at: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<Tok<'a>> {
        self.tokens.get(self.at).copied()
    }

    fn next(&mut self) -> Option<Tok<'a>> {
        let t = self.peek();
        self.at += 1;
        t
    }

    /// Each statement eats the newline that ends it, so a newline met at the start of one is
    /// a blank line.
    fn lines(mut self) -> Vec<Line> {
        let mut lines = Vec::new();
        while let Some(tok) = self.next() {
            let line = match tok {
                Tok::Newline => {
                    lines.push(Line::Blank);
                    continue;
                }
                Tok::Comment(c) => Line::Comment(c.to_owned()),
                Tok::Punct('[') => {
                    let mut name = String::new();
                    while let Some(t) = self.next() {
                        match t {
                            Tok::Punct(']') => break,
                            t => push_key_part(&mut name, t),
                        }
                    }
                    Line::Header(name, self.trailing_comment())
                }
                t => {
                    let mut key = String::new();
                    push_key_part(&mut key, t);
                    while let Some(t) = self.next() {
                        match t {
                            Tok::Punct('=') => break,
                            t => push_key_part(&mut key, t),
                        }
                    }
                    let value = self.value();
                    Line::Pair(key, value, self.trailing_comment())
                }
            };
            lines.push(line);
            if self.peek() == Some(Tok::Newline) {
                self.at += 1;
            }
        }
        lines
    }

    fn trailing_comment(&mut self) -> Option<String> {
        match self.peek() {
            Some(Tok::Comment(c)) => {
                self.at += 1;
                Some(c.to_owned())
            }
            _ => None,
        }
    }

    fn value(&mut self) -> Val {
        match self.next() {
            Some(Tok::Punct('[')) => {
                let mut elems = Vec::new();
                loop {
                    match self.peek() {
                        None => break,
                        Some(Tok::Punct(']')) => {
                            self.at += 1;
                            break;
                        }
                        Some(Tok::Comment(c)) => {
                            self.at += 1;
                            elems.push(Elem::Comment(c.to_owned()));
                        }
                        Some(Tok::Punct(',') | Tok::Newline) => self.at += 1,
                        Some(_) => {
                            let v = self.value();
                            if self.peek() == Some(Tok::Punct(',')) {
                                self.at += 1;
                            }
                            let comment = self.trailing_comment();
                            elems.push(Elem::Value(v, comment));
                        }
                    }
                }
                Val::Array(elems)
            }
            Some(Tok::Punct('{')) => {
                let mut pairs = Vec::new();
                let mut key = String::new();
                while let Some(t) = self.next() {
                    match t {
                        Tok::Punct('}') => break,
                        Tok::Punct(',') | Tok::Newline => {}
                        Tok::Punct('=') => {
                            let v = self.value();
                            pairs.push((std::mem::take(&mut key), v));
                        }
                        t => push_key_part(&mut key, t),
                    }
                }
                Val::Table(pairs)
            }
            Some(Tok::Str(s) | Tok::Word(s)) => Val::Atom(s.to_owned()),
            _ => Val::Atom(String::new()),
        }
    }
}

/// Adds a token of a key or header to `key`: a quoted part loses its quotes when it could be a
/// bare key; spaces around dots are already gone.
fn push_key_part(key: &mut String, tok: Tok) {
    match tok {
        Tok::Str(s) if s.len() >= 2 => {
            let inner = &s[1..s.len() - 1];
            let bare = !inner.is_empty()
                && inner
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
            key.push_str(if bare { inner } else { s });
        }
        Tok::Str(s) | Tok::Word(s) => key.push_str(s),
        Tok::Punct(c) => key.push(c),
        Tok::Comment(_) | Tok::Newline => {}
    }
}

/// The value on one line, if it can be: no comments inside.
fn inline(v: &Val) -> Option<String> {
    match v {
        Val::Atom(a) => Some(a.clone()),
        Val::Array(elems) => {
            let mut parts = Vec::with_capacity(elems.len());
            for e in elems {
                match e {
                    Elem::Value(v, None) => parts.push(inline(v)?),
                    _ => return None,
                }
            }
            Some(format!("[{}]", parts.join(", ")))
        }
        Val::Table(pairs) if pairs.is_empty() => Some("{}".into()),
        Val::Table(pairs) => {
            let parts: Option<Vec<String>> = pairs
                .iter()
                .map(|(k, v)| Some(format!("{k} = {}", inline(v)?)))
                .collect();
            Some(format!("{{ {} }}", parts?.join(", ")))
        }
    }
}

/// The value as printed `lead` characters into a line indented `indent` spaces; an array too
/// long for one line, or with comments in it, takes a line per element and ends on its own.
fn value(v: &Val, indent: usize, lead: usize) -> String {
    let one = inline(v);
    let Val::Array(elems) = v else {
        return one.unwrap_or_default();
    };
    if let Some(one) = one
        && indent + lead + one.len() <= LINE
    {
        return one;
    }
    let pad = " ".repeat(indent + 4);
    let mut out = String::from("[\n");
    for e in elems {
        out.push_str(&pad);
        match e {
            Elem::Comment(c) => out.push_str(c),
            Elem::Value(v, comment) => {
                out.push_str(&value(v, indent + 4, 0));
                out.push(',');
                if let Some(c) = comment {
                    out.push_str("  ");
                    out.push_str(c);
                }
            }
        }
        out.push('\n');
    }
    out.push_str(&" ".repeat(indent));
    out.push(']');
    out
}

/// Blank lines: none at the ends, never two in a row, one before each header and the comments
/// right above it, none right after a header.
fn tidy(lines: &[Line]) -> Vec<&Line> {
    let mut tidy: Vec<&Line> = Vec::with_capacity(lines.len());
    for (i, line) in lines.iter().enumerate() {
        let opens_header = || {
            lines[i..]
                .iter()
                .find(|l| !matches!(l, Line::Comment(_)))
                .is_some_and(|l| matches!(l, Line::Header(..)))
        };
        match line {
            Line::Blank => {
                if !matches!(tidy.last(), None | Some(Line::Blank | Line::Header(..))) {
                    tidy.push(line);
                }
            }
            Line::Header(..) | Line::Comment(_)
                if !matches!(tidy.last(), None | Some(Line::Blank | Line::Comment(_)))
                    && opens_header() =>
            {
                tidy.push(&Line::Blank);
                tidy.push(line);
            }
            _ => tidy.push(line),
        }
    }
    while matches!(tidy.last(), Some(Line::Blank)) {
        tidy.pop();
    }
    tidy
}

fn print(lines: &[Line]) -> String {
    let lines = tidy(lines);
    let codes: Vec<String> = lines
        .iter()
        .map(|l| match l {
            Line::Blank => String::new(),
            Line::Comment(c) => c.clone(),
            Line::Header(name, _) => format!("[{name}]"),
            Line::Pair(key, v, _) => format!("{key} = {}", value(v, 0, key.len() + 3)),
        })
        .collect();
    let mut out = String::new();
    let mut i = 0;
    while i < lines.len() {
        if matches!(lines[i], Line::Blank | Line::Comment(_)) {
            out.push_str(&codes[i]);
            out.push('\n');
            i += 1;
            continue;
        }
        // A block of code lines with nothing between them lines its trailing comments up.
        let start = i;
        while i < lines.len() && matches!(lines[i], Line::Pair(..) | Line::Header(..)) {
            i += 1;
        }
        let align = (start..i)
            .filter(|&j| comment_of(lines[j]).is_some())
            .map(|j| last_line_width(&codes[j]))
            .filter(|&w| w <= ALIGN_MAX)
            .max()
            .map(|w| w + 2);
        for j in start..i {
            out.push_str(&codes[j]);
            if let Some(c) = comment_of(lines[j]) {
                let w = last_line_width(&codes[j]);
                let col = align.filter(|&a| w <= ALIGN_MAX && a > w).unwrap_or(w + 2);
                out.push_str(&" ".repeat(col - w));
                out.push_str(c);
            }
            out.push('\n');
        }
    }
    out
}

fn comment_of<'l>(line: &'l Line) -> Option<&'l str> {
    match line {
        Line::Header(_, c) | Line::Pair(_, _, c) => c.as_deref(),
        _ => None,
    }
}

fn last_line_width(code: &str) -> usize {
    code.rsplit('\n').next().map_or(0, |l| l.chars().count())
}

#[cfg(test)]
#[path = "pretty_tests.rs"]
mod tests;
