//! VT500-series parser after Paul Williams' DEC ANSI parser
//! (<https://vt100.net/emu/dec_ansi_parser>), with UTF-8 decoding in the
//! ground state and colon sub-parameters.
//!
//! The parser is a byte-at-a-time state machine, so input split at any point
//! produces the same characters as the unsplit input. In the ground state, runs
//! of printable ASCII go to `print_ascii` and runs of valid UTF-8 text to
//! `print_chars`, decoded in one pass; only malformed or split sequences go
//! through the byte-wise UTF-8 decoder.
//!
//! Deviations from the DEC diagram, all for a UTF-8 environment:
//! - 8-bit C1 controls are not recognized. Bytes >= 0x80 are UTF-8 in the
//!   ground state, string data in OSC/DCS/SOS/PM/APC strings, and ignored
//!   inside escape and control sequence headers.
//! - `:` separates sub-parameters instead of sending the sequence to ignore.
//! - OSC strings also end at BEL, as in xterm.

mod params;
mod scan;
#[cfg(test)]
mod tests;

pub use params::{MAX_PARAMS, Params, ParamsIter};

/// Maximum number of intermediate bytes (including a private marker) kept per sequence.
pub const MAX_INTERMEDIATES: usize = 2;
/// Longest OSC payload accepted; longer strings are dropped without dispatch.
pub const MAX_OSC_LEN: usize = 1 << 22;
/// OSC buffers above this capacity are released after dispatch.
const OSC_KEEP_CAPACITY: usize = 1 << 16;
/// Most characters handed to one `print_chars` call.
const CHAR_BATCH: usize = 1024;

/// Receives the actions recognized by [`Parser::advance`].
pub trait Perform {
    /// A printable character (not ASCII printables when `print_ascii` is overridden).
    fn print(&mut self, c: char);

    /// A run of printable ASCII (0x20..=0x7e).
    fn print_ascii(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.print(b as char);
        }
    }

    /// A run of printable characters decoded from UTF-8 text (no C0 controls or
    /// DEL; ASCII may be mixed in). Runs may be split anywhere between characters.
    fn print_chars(&mut self, chars: &[char]) {
        for &c in chars {
            self.print(c);
        }
    }

    /// A C0 control.
    fn execute(&mut self, byte: u8);

    /// A control sequence. `intermediates` includes a leading private marker (`?`, `>`, `<`, `=`).
    /// `ignore` is set when parameters or intermediates overflowed.
    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], ignore: bool, action: u8);

    /// An escape sequence.
    fn esc_dispatch(&mut self, intermediates: &[u8], ignore: bool, byte: u8);

    /// An operating system command: the raw payload between `ESC ]` and the terminator.
    fn osc_dispatch(&mut self, data: &[u8], bell_terminated: bool);

    /// Start of a device control string; data follows through `put`, then `unhook`.
    fn hook(&mut self, _params: &Params, _intermediates: &[u8], _ignore: bool, _action: u8) {}

    fn put(&mut self, _byte: u8) {}

    fn unhook(&mut self) {}
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum State {
    #[default]
    Ground,
    Escape,
    EscapeIntermediate,
    CsiEntry,
    CsiParam,
    CsiIntermediate,
    CsiIgnore,
    DcsEntry,
    DcsParam,
    DcsIntermediate,
    DcsPassthrough,
    DcsIgnore,
    OscString,
    SosPmApcString,
}

/// Incremental UTF-8 decoder state.
#[derive(Clone, Copy, Debug, Default)]
struct Utf8 {
    codepoint: u32,
    /// Continuation bytes still expected.
    needed: u8,
    /// Valid range for the next continuation byte.
    lower: u8,
    upper: u8,
}

/// Escape sequence parser. Fixed-size parameter storage; the OSC buffer is reused across sequences.
#[derive(Default)]
pub struct Parser {
    state: State,
    params: Params,
    param: u16,
    /// A parameter is open: digits or a separator were seen since the sequence started.
    param_open: bool,
    /// The open parameter follows a `:`.
    param_sub: bool,
    intermediates: [u8; MAX_INTERMEDIATES],
    intermediate_len: u8,
    /// Parameters or intermediates overflowed.
    ignoring: bool,
    osc: Vec<u8>,
    osc_overflow: bool,
    utf8: Utf8,
    /// Characters decoded from the current UTF-8 run.
    chars: Vec<char>,
}

impl Parser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Parses `bytes`, calling `performer` for every recognized action.
    pub fn advance<P: Perform>(&mut self, performer: &mut P, bytes: &[u8]) {
        let mut i = 0;
        while i < bytes.len() {
            i = match self.state {
                State::Ground => self.ground(performer, bytes, i),
                State::CsiEntry | State::CsiParam => self.csi_params(performer, bytes, i),
                State::OscString => self.osc_string(performer, bytes, i),
                _ => {
                    self.step(performer, bytes[i]);
                    i + 1
                }
            };
        }
    }

    fn ground<P: Perform>(&mut self, p: &mut P, bytes: &[u8], mut i: usize) -> usize {
        while i < bytes.len() {
            let b = bytes[i];
            if self.utf8.needed > 0 {
                if self.utf8_continue(p, b) {
                    i += 1;
                }
                continue;
            }
            match b {
                0x20..=0x7e => {
                    let n = scan::printable_run(&bytes[i..]);
                    p.print_ascii(&bytes[i..i + n]);
                    i += n;
                }
                0x1b => {
                    if bytes.get(i + 1) != Some(&b'[') {
                        self.enter_escape();
                        return i + 1;
                    }
                    // Complete control sequences are handled without leaving the ground loop.
                    self.enter_params(State::CsiEntry);
                    i = self.csi_params(p, bytes, i + 2);
                    if self.state != State::Ground {
                        return i;
                    }
                }
                0x00..=0x1f => {
                    p.execute(b);
                    i += 1;
                }
                0x7f => i += 1,
                _ => match self.decode_run(&bytes[i..]) {
                    0 => {
                        self.utf8_start(p, b);
                        i += 1;
                    }
                    n => {
                        p.print_chars(&self.chars);
                        i += n;
                    }
                },
            }
        }
        i
    }

    /// Decodes the complete, valid characters at the start of `bytes` into
    /// `self.chars`, stopping at controls, malformed or truncated sequences and
    /// after `CHAR_BATCH` characters. Returns the bytes consumed.
    fn decode_run(&mut self, bytes: &[u8]) -> usize {
        self.chars.clear();
        let mut i = 0;
        while let Some(&b0) = bytes.get(i) {
            let cont = |k: usize| {
                bytes
                    .get(i + k)
                    .copied()
                    .filter(|b| b & 0xc0 == 0x80)
                    .map(|b| (b & 0x3f) as u32)
            };
            let (c, n) = match b0 {
                0x20..=0x7e => (b0 as u32, 1),
                0xc2..=0xdf => match cont(1) {
                    Some(c1) => (((b0 & 0x1f) as u32) << 6 | c1, 2),
                    None => break,
                },
                0xe0..=0xef => {
                    let (lo, hi) = match b0 {
                        0xe0 => (0xa0, 0xbf),
                        0xed => (0x80, 0x9f),
                        _ => (0x80, 0xbf),
                    };
                    match (bytes.get(i + 1), cont(2)) {
                        (Some(&b1), Some(c2)) if (lo..=hi).contains(&b1) => (
                            ((b0 & 0x0f) as u32) << 12 | ((b1 & 0x3f) as u32) << 6 | c2,
                            3,
                        ),
                        _ => break,
                    }
                }
                0xf0..=0xf4 => {
                    let (lo, hi) = match b0 {
                        0xf0 => (0x90, 0xbf),
                        0xf4 => (0x80, 0x8f),
                        _ => (0x80, 0xbf),
                    };
                    match (bytes.get(i + 1), cont(2), cont(3)) {
                        (Some(&b1), Some(c2), Some(c3)) if (lo..=hi).contains(&b1) => (
                            ((b0 & 0x07) as u32) << 18 | ((b1 & 0x3f) as u32) << 12 | c2 << 6 | c3,
                            4,
                        ),
                        _ => break,
                    }
                }
                _ => break,
            };
            // The lead and range checks above only admit scalar values.
            let Some(c) = char::from_u32(c) else { break };
            self.chars.push(c);
            i += n;
            if self.chars.len() == CHAR_BATCH {
                break;
            }
        }
        i
    }

    fn utf8_start<P: Perform>(&mut self, p: &mut P, b: u8) {
        let (codepoint, needed, lower, upper) = match b {
            0xc2..=0xdf => (b & 0x1f, 1, 0x80, 0xbf),
            0xe0 => (0, 2, 0xa0, 0xbf),
            0xe1..=0xec | 0xee..=0xef => (b & 0x0f, 2, 0x80, 0xbf),
            0xed => (0x0d, 2, 0x80, 0x9f),
            0xf0 => (0, 3, 0x90, 0xbf),
            0xf1..=0xf3 => (b & 0x07, 3, 0x80, 0xbf),
            0xf4 => (4, 3, 0x80, 0x8f),
            _ => return p.print(char::REPLACEMENT_CHARACTER),
        };
        self.utf8 = Utf8 {
            codepoint: codepoint as u32,
            needed,
            lower,
            upper,
        };
    }

    /// Feeds a byte to a pending UTF-8 sequence. Returns false when the byte
    /// does not continue it: U+FFFD is printed and the byte must be reprocessed.
    fn utf8_continue<P: Perform>(&mut self, p: &mut P, b: u8) -> bool {
        let u = &mut self.utf8;
        if b < u.lower || b > u.upper {
            u.needed = 0;
            p.print(char::REPLACEMENT_CHARACTER);
            return false;
        }
        u.codepoint = (u.codepoint << 6) | (b & 0x3f) as u32;
        u.lower = 0x80;
        u.upper = 0xbf;
        u.needed -= 1;
        if u.needed == 0 {
            // The lead and range checks above only admit scalar values.
            p.print(char::from_u32(u.codepoint).unwrap_or(char::REPLACEMENT_CHARACTER));
        }
        true
    }

    /// Digits and `;` of a CSI sequence in a tight loop; anything else goes to `step`.
    fn csi_params<P: Perform>(&mut self, p: &mut P, bytes: &[u8], mut i: usize) -> usize {
        // The open parameter lives in a register here; it saturates at u16::MAX.
        let mut param = self.param as u32;
        let start = i;
        while let Some(&b) = bytes.get(i) {
            match b {
                b'0'..=b'9' => {
                    param = (param * 10 + (b - b'0') as u32).min(u16::MAX as u32);
                    self.param_open = true;
                }
                b';' => {
                    self.param = param as u16;
                    self.finish_param(false);
                    param = 0;
                }
                _ => break,
            }
            i += 1;
        }
        self.param = param as u16;
        if i > start {
            self.state = State::CsiParam;
        }
        match bytes.get(i) {
            Some(&b @ 0x40..=0x7e) => {
                self.dispatch_csi(p, b);
                i + 1
            }
            Some(&b) => {
                self.step(p, b);
                i + 1
            }
            None => i,
        }
    }

    fn osc_string<P: Perform>(&mut self, p: &mut P, bytes: &[u8], i: usize) -> usize {
        let rest = &bytes[i..];
        let n = rest.iter().position(|&b| b < 0x20).unwrap_or(rest.len());
        if self.osc.len() + n > MAX_OSC_LEN {
            self.osc_overflow = true;
        } else {
            self.osc.extend_from_slice(&rest[..n]);
        }
        if n < rest.len() {
            self.step(p, rest[n]);
            return i + n + 1;
        }
        i + n
    }

    /// One transition for every state except ground.
    fn step<P: Perform>(&mut self, p: &mut P, b: u8) {
        match b {
            0x18 | 0x1a => {
                if self.state == State::DcsPassthrough {
                    p.unhook();
                }
                p.execute(b);
                self.state = State::Ground;
                return;
            }
            0x1b => {
                match self.state {
                    State::DcsPassthrough => p.unhook(),
                    State::OscString => self.dispatch_osc(p, false),
                    _ => {}
                }
                self.enter_escape();
                return;
            }
            _ => {}
        }
        let c0 = b < 0x20;
        match self.state {
            State::Ground => unreachable!("ground is handled by Parser::ground"),
            State::Escape => match b {
                _ if c0 => p.execute(b),
                0x20..=0x2f => {
                    self.collect(b);
                    self.state = State::EscapeIntermediate;
                }
                b'P' => self.enter_params(State::DcsEntry),
                b'[' => self.enter_params(State::CsiEntry),
                b']' => {
                    self.osc.clear();
                    self.osc_overflow = false;
                    self.state = State::OscString;
                }
                b'X' | b'^' | b'_' => self.state = State::SosPmApcString,
                0x30..=0x7e => {
                    p.esc_dispatch(self.intermediates(), self.ignoring, b);
                    self.state = State::Ground;
                }
                _ => {}
            },
            State::EscapeIntermediate => match b {
                _ if c0 => p.execute(b),
                0x20..=0x2f => self.collect(b),
                0x30..=0x7e => {
                    p.esc_dispatch(self.intermediates(), self.ignoring, b);
                    self.state = State::Ground;
                }
                _ => {}
            },
            State::CsiEntry | State::CsiParam => match b {
                _ if c0 => p.execute(b),
                b'0'..=b'9' | b';' | b':' => {
                    self.param_byte(b);
                    self.state = State::CsiParam;
                }
                0x3c..=0x3f if self.state == State::CsiEntry => {
                    self.collect(b);
                    self.state = State::CsiParam;
                }
                0x3c..=0x3f => self.state = State::CsiIgnore,
                0x20..=0x2f => {
                    self.collect(b);
                    self.state = State::CsiIntermediate;
                }
                0x40..=0x7e => self.dispatch_csi(p, b),
                _ => {}
            },
            State::CsiIntermediate => match b {
                _ if c0 => p.execute(b),
                0x20..=0x2f => self.collect(b),
                0x30..=0x3f => self.state = State::CsiIgnore,
                0x40..=0x7e => self.dispatch_csi(p, b),
                _ => {}
            },
            State::CsiIgnore => match b {
                _ if c0 => p.execute(b),
                0x40..=0x7e => self.state = State::Ground,
                _ => {}
            },
            State::DcsEntry | State::DcsParam => match b {
                b'0'..=b'9' | b';' | b':' => {
                    self.param_byte(b);
                    self.state = State::DcsParam;
                }
                0x3c..=0x3f if self.state == State::DcsEntry => {
                    self.collect(b);
                    self.state = State::DcsParam;
                }
                0x3c..=0x3f => self.state = State::DcsIgnore,
                0x20..=0x2f => {
                    self.collect(b);
                    self.state = State::DcsIntermediate;
                }
                0x40..=0x7e => self.hook(p, b),
                _ => {}
            },
            State::DcsIntermediate => match b {
                0x20..=0x2f => self.collect(b),
                0x30..=0x3f => self.state = State::DcsIgnore,
                0x40..=0x7e => self.hook(p, b),
                _ => {}
            },
            State::DcsPassthrough => {
                if b != 0x7f {
                    p.put(b);
                }
            }
            // Bytes >= 0x20 never get here: `osc_string` copies them in bulk.
            State::OscString => {
                if b == 0x07 {
                    self.dispatch_osc(p, true);
                    self.state = State::Ground;
                }
            }
            State::DcsIgnore | State::SosPmApcString => {}
        }
    }

    fn enter_escape(&mut self) {
        self.state = State::Escape;
        self.intermediate_len = 0;
        self.ignoring = false;
    }

    fn enter_params(&mut self, state: State) {
        self.state = state;
        self.params.clear();
        self.param = 0;
        self.param_open = false;
        self.param_sub = false;
        self.intermediate_len = 0;
        self.ignoring = false;
    }

    fn collect(&mut self, b: u8) {
        let n = self.intermediate_len as usize;
        if n == MAX_INTERMEDIATES {
            self.ignoring = true;
        } else {
            self.intermediates[n] = b;
            self.intermediate_len += 1;
        }
    }

    fn intermediates(&self) -> &[u8] {
        &self.intermediates[..self.intermediate_len as usize]
    }

    fn param_byte(&mut self, b: u8) {
        match b {
            b';' => self.finish_param(false),
            b':' => self.finish_param(true),
            _ => {
                self.param = self
                    .param
                    .saturating_mul(10)
                    .saturating_add((b - b'0') as u16);
                self.param_open = true;
            }
        }
    }

    /// Closes the open parameter at a separator; `next_sub` when the separator was `:`.
    fn finish_param(&mut self, next_sub: bool) {
        if !self.params.push(self.param, self.param_sub) {
            self.ignoring = true;
        }
        self.param = 0;
        self.param_sub = next_sub;
        self.param_open = true;
    }

    fn close_params(&mut self) {
        if self.param_open && !self.params.push(self.param, self.param_sub) {
            self.ignoring = true;
        }
    }

    fn dispatch_csi<P: Perform>(&mut self, p: &mut P, action: u8) {
        self.close_params();
        p.csi_dispatch(&self.params, self.intermediates(), self.ignoring, action);
        self.state = State::Ground;
    }

    fn hook<P: Perform>(&mut self, p: &mut P, action: u8) {
        self.close_params();
        p.hook(&self.params, self.intermediates(), self.ignoring, action);
        self.state = State::DcsPassthrough;
    }

    fn dispatch_osc<P: Perform>(&mut self, p: &mut P, bell_terminated: bool) {
        if !self.osc_overflow {
            p.osc_dispatch(&self.osc, bell_terminated);
        }
        if self.osc.capacity() > OSC_KEEP_CAPACITY {
            self.osc = Vec::new();
        }
    }
}

impl std::fmt::Debug for Parser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Parser")
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}
