//! A TOML subset: comments, bare/quoted/dotted keys, `[tables]`, basic and literal strings,
//! integers (decimal, hex, octal, binary), floats, booleans, arrays (multi-line, trailing
//! comma) and inline tables. Multi-line strings, dates and arrays of tables are rejected
//! with an error. Every key and value keeps its line and column for diagnostics.

use std::cell::Cell;
use std::fmt;

/// 1-based line and column (in characters) of a key or value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pos {
    pub line: u32,
    pub col: u32,
}

impl fmt::Display for Pos {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.line, self.col)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    String(String),
    Integer(i64),
    Float(f64),
    Boolean(bool),
    Array(Vec<Item>),
    Table(Table),
}

impl Value {
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::String(_) => "a string",
            Value::Integer(_) => "an integer",
            Value::Float(_) => "a float",
            Value::Boolean(_) => "a boolean",
            Value::Array(_) => "an array",
            Value::Table(_) => "a table",
        }
    }
}

/// A value and where it starts.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub value: Value,
    pub pos: Pos,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Table {
    /// Entries in source order: key, key position, value.
    pub entries: Vec<(String, Pos, Item)>,
    /// Defined by a `[header]`; a second header for it is an error.
    header: bool,
    /// An inline table, which cannot be extended afterwards.
    inline: bool,
}

impl Table {
    pub fn get(&self, key: &str) -> Option<&Item> {
        self.entries
            .iter()
            .find(|(k, _, _)| k == key)
            .map(|(_, _, item)| item)
    }

    fn get_mut(&mut self, key: &str) -> Option<&mut Item> {
        self.entries
            .iter_mut()
            .find(|(k, _, _)| k == key)
            .map(|(_, _, item)| item)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub pos: Pos,
    pub message: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.pos, self.message)
    }
}

impl std::error::Error for ParseError {}

type Result<T> = std::result::Result<T, ParseError>;

/// Deepest nesting of tables and arrays, each part of a dotted key counting as
/// a level, so that no file can overflow the stack while parsing or dropping it.
const MAX_DEPTH: usize = 64;
/// Most keys in one table: keys are looked up by a linear scan.
const MAX_KEYS: usize = 1024;

pub fn parse(src: &str) -> Result<Table> {
    let mut p = Parser {
        src,
        i: 0,
        line: 1,
        line_start: 0,
        counted: Cell::new((0, 1)),
        depth: 0,
    };
    let mut root = Table::default();
    let mut current: Vec<String> = Vec::new();
    loop {
        p.skip_trivia()?;
        let Some(c) = p.peek() else { break };
        if c == '[' {
            current = p.header(&mut root)?;
        } else {
            let pos = p.pos();
            let keys = p.key()?;
            p.skip_ws();
            p.expect('=')?;
            p.skip_ws();
            let item = p.value()?;
            let table = table_at(&mut root, &current, pos)?;
            insert(table, keys, item)?;
        }
        p.end_of_line()?;
    }
    Ok(root)
}

/// The table a `[header]` named, which must still exist as a table.
fn table_at<'t>(root: &'t mut Table, path: &[String], pos: Pos) -> Result<&'t mut Table> {
    let mut table = root;
    for name in path {
        table = match table.get_mut(name).map(|item| &mut item.value) {
            Some(Value::Table(t)) => t,
            _ => {
                return Err(ParseError {
                    pos,
                    message: format!("`{name}` is not a table"),
                });
            }
        };
    }
    Ok(table)
}

/// Inserts `keys = item` into `table`, creating implicit tables for dotted keys.
fn insert(mut table: &mut Table, keys: Vec<(String, Pos)>, item: Item) -> Result<()> {
    let last = keys.len() - 1;
    for (n, (key, pos)) in keys.into_iter().enumerate() {
        if n == last {
            if table.get(&key).is_some() {
                return Err(ParseError {
                    pos,
                    message: format!("duplicate key `{key}`"),
                });
            }
            push(table, key, pos, item)?;
            return Ok(());
        }
        table = descend(table, key, pos)?;
    }
    unreachable!("keys is never empty")
}

/// The sub-table `key` of `table`, created if missing; fails if `key` holds a non-table
/// or a closed inline table.
fn descend(table: &mut Table, key: String, pos: Pos) -> Result<&mut Table> {
    let idx = match table.entries.iter().position(|(k, _, _)| *k == key) {
        Some(idx) => idx,
        None => {
            let value = Value::Table(Table::default());
            push(table, key, pos, Item { value, pos })?;
            table.entries.len() - 1
        }
    };
    let (key, _, item) = &mut table.entries[idx];
    match &mut item.value {
        Value::Table(t) if !t.inline => Ok(t),
        _ => Err(ParseError {
            pos,
            message: format!("`{key}` is already defined as a value"),
        }),
    }
}

fn push(table: &mut Table, key: String, pos: Pos, item: Item) -> Result<()> {
    if table.entries.len() == MAX_KEYS {
        return Err(ParseError {
            pos,
            message: format!("more than {MAX_KEYS} keys in one table"),
        });
    }
    table.entries.push((key, pos, item));
    Ok(())
}

struct Parser<'a> {
    src: &'a str,
    i: usize,
    line: u32,
    line_start: usize,
    /// The last position whose column was counted, and that column.
    counted: Cell<(usize, u32)>,
    /// Arrays and inline tables open around the current position.
    depth: usize,
}

impl Parser<'_> {
    /// Line and column of the current position. Columns are counted on from the
    /// last position asked for on the same line, so long lines cost linear time.
    fn pos(&self) -> Pos {
        let (mut at, mut col) = self.counted.get();
        if !(self.line_start..=self.i).contains(&at) {
            (at, col) = (self.line_start, 1);
        }
        col += self.src[at..self.i].chars().count() as u32;
        self.counted.set((self.i, col));
        Pos {
            line: self.line,
            col,
        }
    }

    fn error<T>(&self, message: impl Into<String>) -> Result<T> {
        Err(ParseError {
            pos: self.pos(),
            message: message.into(),
        })
    }

    fn peek(&self) -> Option<char> {
        self.src[self.i..].chars().next()
    }

    fn rest(&self) -> &str {
        &self.src[self.i..]
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.i += c.len_utf8();
        if c == '\n' {
            self.line += 1;
            self.line_start = self.i;
        }
        Some(c)
    }

    fn eat(&mut self, c: char) -> bool {
        let found = self.peek() == Some(c);
        if found {
            self.bump();
        }
        found
    }

    fn expect(&mut self, c: char) -> Result<()> {
        if self.eat(c) {
            return Ok(());
        }
        match self.peek() {
            Some(found) => self.error(format!("expected `{c}`, found `{}`", found.escape_debug())),
            None => self.error(format!("expected `{c}`, found end of file")),
        }
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t')) {
            self.bump();
        }
    }

    fn skip_comment(&mut self) -> Result<()> {
        if self.peek() != Some('#') {
            return Ok(());
        }
        while let Some(c) = self.peek() {
            match c {
                '\n' => break,
                '\r' if self.rest().starts_with("\r\n") => break,
                '\t' => {}
                c if c.is_control() => return self.error("control character in comment"),
                _ => {}
            }
            self.bump();
        }
        Ok(())
    }

    /// Whitespace, newlines and comments.
    fn skip_trivia(&mut self) -> Result<()> {
        loop {
            self.skip_ws();
            self.skip_comment()?;
            match self.peek() {
                Some('\n') => {
                    self.bump();
                }
                Some('\r') if self.rest().starts_with("\r\n") => {
                    self.bump();
                    self.bump();
                }
                _ => return Ok(()),
            }
        }
    }

    fn end_of_line(&mut self) -> Result<()> {
        self.skip_ws();
        self.skip_comment()?;
        match self.peek() {
            None => Ok(()),
            Some('\n') => {
                self.bump();
                Ok(())
            }
            Some('\r') if self.rest().starts_with("\r\n") => {
                self.bump();
                self.bump();
                Ok(())
            }
            Some(c) => self.error(format!(
                "expected end of line, found `{}`",
                c.escape_debug()
            )),
        }
    }

    /// `[a.b]`: creates the table (and implicit parents) and returns its path.
    fn header(&mut self, root: &mut Table) -> Result<Vec<String>> {
        let start = self.pos();
        self.bump();
        if self.peek() == Some('[') {
            return self.error("arrays of tables (`[[...]]`) are not supported");
        }
        self.skip_ws();
        let keys = self.key()?;
        self.skip_ws();
        self.expect(']')?;
        let mut table = root;
        let path: Vec<String> = keys.iter().map(|(k, _)| k.clone()).collect();
        for (key, pos) in keys {
            table = descend(table, key, pos)?;
        }
        if table.header {
            return Err(ParseError {
                pos: start,
                message: format!("table `[{}]` defined twice", path.join(".")),
            });
        }
        table.header = true;
        Ok(path)
    }

    /// A possibly dotted key: `a`, `"quoted key"`, `a.'b'.c`.
    fn key(&mut self) -> Result<Vec<(String, Pos)>> {
        let mut keys = Vec::new();
        loop {
            let pos = self.pos();
            let key = match self.peek() {
                Some('"') => self.basic_string()?,
                Some('\'') => self.literal_string()?,
                _ => {
                    let len = self
                        .rest()
                        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'));
                    let len = len.unwrap_or(self.rest().len());
                    if len == 0 {
                        return match self.peek() {
                            Some(c) => {
                                self.error(format!("expected a key, found `{}`", c.escape_debug()))
                            }
                            None => self.error("expected a key, found end of file"),
                        };
                    }
                    let key = self.rest()[..len].to_owned();
                    self.i += len;
                    key
                }
            };
            keys.push((key, pos));
            if self.depth + keys.len() > MAX_DEPTH {
                return self.error("nested too deeply");
            }
            self.skip_ws();
            if !self.eat('.') {
                return Ok(keys);
            }
            self.skip_ws();
        }
    }

    fn value(&mut self) -> Result<Item> {
        let pos = self.pos();
        let value = match self.peek() {
            Some('"') => Value::String(self.basic_string()?),
            Some('\'') => Value::String(self.literal_string()?),
            Some('[' | '{') if self.depth == MAX_DEPTH => return self.error("nested too deeply"),
            Some('[') => self.nested(|p| p.array().map(Value::Array))?,
            Some('{') => self.nested(|p| p.inline_table().map(Value::Table))?,
            Some('t') if self.rest().starts_with("true") => {
                self.i += 4;
                Value::Boolean(true)
            }
            Some('f') if self.rest().starts_with("false") => {
                self.i += 5;
                Value::Boolean(false)
            }
            Some(c) if c.is_ascii_digit() || matches!(c, '+' | '-' | 'i' | 'n') => self.number()?,
            Some(c) => {
                return self.error(format!("expected a value, found `{}`", c.escape_debug()));
            }
            None => return self.error("expected a value, found end of file"),
        };
        Ok(Item { value, pos })
    }

    /// Parses an array or inline table one level deeper.
    fn nested(&mut self, f: impl FnOnce(&mut Self) -> Result<Value>) -> Result<Value> {
        self.depth += 1;
        let value = f(self);
        self.depth -= 1;
        value
    }

    fn basic_string(&mut self) -> Result<String> {
        if self.rest().starts_with("\"\"\"") {
            return self.error("multi-line strings are not supported");
        }
        self.bump();
        let mut out = String::new();
        loop {
            let Some(c) = self.peek() else {
                return self.error("unterminated string");
            };
            match c {
                '"' => {
                    self.bump();
                    return Ok(out);
                }
                '\\' => {
                    self.bump();
                    out.push(self.escape()?);
                }
                '\n' | '\r' => return self.error("unterminated string"),
                c if c.is_control() && c != '\t' => {
                    return self.error("control character in string");
                }
                c => {
                    self.bump();
                    out.push(c);
                }
            }
        }
    }

    fn escape(&mut self) -> Result<char> {
        let c = match self.bump() {
            Some('b') => '\u{8}',
            Some('t') => '\t',
            Some('n') => '\n',
            Some('f') => '\u{c}',
            Some('r') => '\r',
            Some('e') => '\u{1b}',
            Some('"') => '"',
            Some('\\') => '\\',
            Some('u') => return self.unicode_escape(4),
            Some('U') => return self.unicode_escape(8),
            Some(c) => return self.error(format!("invalid escape `\\{}`", c.escape_debug())),
            None => return self.error("unterminated string"),
        };
        Ok(c)
    }

    fn unicode_escape(&mut self, digits: usize) -> Result<char> {
        let hex = self
            .rest()
            .get(..digits)
            .filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()));
        let Some(hex) = hex else {
            return self.error(format!("expected {digits} hex digits in unicode escape"));
        };
        let code = u32::from_str_radix(hex, 16).expect("validated hex");
        let Some(c) = char::from_u32(code) else {
            return self.error(format!("U+{code:X} is not a unicode scalar value"));
        };
        self.i += digits;
        Ok(c)
    }

    fn literal_string(&mut self) -> Result<String> {
        if self.rest().starts_with("'''") {
            return self.error("multi-line strings are not supported");
        }
        self.bump();
        let len = self.rest().find(['\'', '\n', '\r']);
        match len {
            Some(len) if self.rest()[len..].starts_with('\'') => {
                let s = self.rest()[..len].to_owned();
                if let Some(c) = s.chars().find(|&c| c.is_control() && c != '\t') {
                    self.i += s.find(c).unwrap_or(0);
                    return self.error("control character in string");
                }
                self.i += len + 1;
                Ok(s)
            }
            _ => {
                self.i += len.unwrap_or(self.rest().len());
                self.error("unterminated string")
            }
        }
    }

    fn number(&mut self) -> Result<Value> {
        let len = self.rest().find(|c: char| {
            !(c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-' | '.' | ':'))
        });
        let token = &self.rest()[..len.unwrap_or(self.rest().len())];
        let value = parse_number(token);
        match value {
            Some(value) => {
                self.i += token.len();
                Ok(value)
            }
            None if token.contains(':')
                || token[1..].contains('-') && !token.contains(['e', 'E']) =>
            {
                self.error("dates and times are not supported")
            }
            None => self.error(format!("invalid number `{token}`")),
        }
    }

    fn array(&mut self) -> Result<Vec<Item>> {
        self.bump();
        let mut items = Vec::new();
        loop {
            self.skip_trivia()?;
            if self.eat(']') {
                return Ok(items);
            }
            items.push(self.value()?);
            self.skip_trivia()?;
            if !self.eat(',') {
                self.skip_trivia()?;
                self.expect(']')?;
                return Ok(items);
            }
        }
    }

    fn inline_table(&mut self) -> Result<Table> {
        self.bump();
        let mut table = Table::default();
        loop {
            self.skip_trivia()?;
            if self.eat('}') {
                break;
            }
            let keys = self.key()?;
            self.skip_ws();
            self.expect('=')?;
            self.skip_ws();
            let item = self.value()?;
            insert(&mut table, keys, item)?;
            self.skip_trivia()?;
            if !self.eat(',') {
                self.skip_trivia()?;
                self.expect('}')?;
                break;
            }
        }
        table.inline = true;
        Ok(table)
    }
}

fn parse_number(token: &str) -> Option<Value> {
    let (sign, digits) = match token.as_bytes().first()? {
        b'+' => (1, &token[1..]),
        b'-' => (-1, &token[1..]),
        _ => (1, token),
    };
    match digits {
        "inf" => return Some(Value::Float(f64::INFINITY * f64::from(sign))),
        "nan" => return Some(Value::Float(f64::NAN)),
        _ => {}
    }
    for (prefix, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
        if let Some(rest) = digits.strip_prefix(prefix) {
            if sign != 1 || token.starts_with('+') {
                return None;
            }
            return i64::from_str_radix(&strip_underscores(rest, radix)?, radix)
                .ok()
                .map(Value::Integer);
        }
    }
    let clean = strip_underscores(digits, 10)?;
    let leading_zero =
        clean.len() > 1 && clean.starts_with('0') && clean.as_bytes()[1].is_ascii_digit();
    if leading_zero {
        return None;
    }
    if clean.contains(['.', 'e', 'E']) {
        let mantissa_ok = clean.split(['e', 'E']).next().is_some_and(|m| {
            let mut parts = m.split('.');
            parts.all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        });
        if !mantissa_ok {
            return None;
        }
        return clean
            .parse::<f64>()
            .ok()
            .map(|f| Value::Float(f * f64::from(sign)));
    }
    if !clean.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let magnitude = clean.parse::<i128>().ok()?;
    i64::try_from(magnitude * i128::from(sign))
        .ok()
        .map(Value::Integer)
}

/// Removes `_` separators, which must sit between two digits of `radix`.
fn strip_underscores(s: &str, radix: u32) -> Option<String> {
    let bytes = s.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'_' {
            let around = |j: Option<usize>| {
                j.and_then(|j| bytes.get(j))
                    .is_some_and(|c| (*c as char).is_digit(radix))
            };
            if !around(i.checked_sub(1)) || !around(Some(i + 1)) {
                return None;
            }
        }
    }
    (!s.is_empty()).then(|| s.replace('_', ""))
}

#[cfg(test)]
#[path = "toml_tests.rs"]
mod tests;
