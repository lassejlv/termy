//! VT500-series parser after Paul Williams' DEC ANSI parser
//! (<https://vt100.net/emu/dec_ansi_parser>), with UTF-8 decoding in the
//! ground state and colon sub-parameters.
//!
//! The parser is a byte-at-a-time state machine, so input split at any point
//! produces the same characters as the unsplit input. In the ground state, runs
//! of printable ASCII go to `print_ascii` and UTF-8 text to `print_utf8`,
//! which decodes and places it in one pass; only malformed or split sequences
//! go through the byte-wise UTF-8 decoder.
//!
//! Deviations from the DEC diagram, all for a UTF-8 environment:
//! - 8-bit C1 controls are not recognized unless UTF-8 is off
//!   ([`Parser::set_utf8`], as xterm). Bytes >= 0x80 are UTF-8 in the
//!   ground state, string data in OSC/DCS/SOS/PM/APC strings, and ignored
//!   inside escape and control sequence headers.
//! - `:` separates sub-parameters instead of sending the sequence to ignore.
//! - OSC strings also end at BEL, as in xterm.
//! - APC strings are dispatched (the kitty graphics protocol), not ignored;
//!   SOS and PM strings still are.

mod params;
mod scan;
#[cfg(test)]
mod tests;
mod utf8;

pub use params::{MAX_PARAMS, Params, ParamsIter};
pub use utf8::decode as decode_utf8;

/// Maximum number of intermediate bytes (including a private marker) kept per sequence.
pub const MAX_INTERMEDIATES: usize = 2;
/// Longest OSC or APC payload accepted; longer strings are dropped without dispatch.
pub const MAX_OSC_LEN: usize = 1 << 22;
/// OSC buffers above this capacity are released after dispatch.
const OSC_KEEP_CAPACITY: usize = 1 << 16;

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

    /// Text starting with a non-ASCII byte. Prints the longest prefix of complete,
    /// well-formed characters without C0 controls or DEL (see [`decode_utf8`]) and
    /// returns its length; the parser handles what follows. Returning 0 sends the
    /// first byte through the parser's own decoder.
    fn print_utf8(&mut self, bytes: &[u8]) -> usize {
        let mut i = 0;
        while let Some((c, n)) = decode_utf8(&bytes[i..]) {
            self.print(char::from_u32(c).unwrap_or(char::REPLACEMENT_CHARACTER));
            i += n;
        }
        i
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

    /// A run of device control string data (sixel images are megabytes of it).
    fn put_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.put(b);
        }
    }

    fn unhook(&mut self) {}

    /// An application program command: the raw payload between `ESC _` and `ESC \`.
    fn apc_dispatch(&mut self, _data: &[u8]) {}

    /// Asked after every escape sequence, BEL-terminated OSC and control sequence the state
    /// machine dispatches (not the plain `CSI digits final` fast path): true stops
    /// [`Parser::advance`] right there.
    fn paused(&mut self) -> bool {
        false
    }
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
    ApcString,
    SosPmString,
}

checkpoint_enum!(State { 0 => Ground, 1 => Escape, 2 => EscapeIntermediate, 3 => CsiEntry, 4 => CsiParam, 5 => CsiIntermediate, 6 => CsiIgnore, 7 => DcsEntry, 8 => DcsParam, 9 => DcsIntermediate, 10 => DcsPassthrough, 11 => DcsIgnore, 12 => OscString, 13 => ApcString, 14 => SosPmString });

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

checkpoint!(Utf8 {
    codepoint,
    needed,
    lower,
    upper
});

/// Escape sequence parser. Fixed-size parameter storage; the OSC buffer is reused across sequences.
#[derive(Default)]
pub struct Parser {
    state: State,
    params: Params,
    param: u16,
    /// A parameter is open: digits or a separator were seen since the sequence started.
    param_open: bool,
    param_digits: bool,
    /// The open parameter follows a `:`.
    param_sub: bool,
    intermediates: [u8; MAX_INTERMEDIATES],
    intermediate_len: u8,
    /// Parameters or intermediates overflowed.
    ignoring: bool,
    osc: Vec<u8>,
    osc_overflow: bool,
    utf8: Utf8,
    /// Not UTF-8: bytes 0x80-0x9f are C1 controls and 0xa0-0xff Latin-1 characters.
    eight_bit: bool,
    /// The performer asked to stop ([`Perform::paused`]).
    stop: bool,
}

checkpoint!(Parser {
    state,
    params,
    param,
    param_open,
    param_digits,
    param_sub,
    intermediates,
    intermediate_len,
    ignoring,
    osc,
    osc_overflow,
    utf8,
    eight_bit,
    stop
});

impl Parser {
    pub fn new() -> Self {
        Self::default()
    }

    /// UTF-8 input (the default), or 8-bit input as xterm without UTF-8 reads it: bytes
    /// 0x80-0x9f are C1 controls (0x9b CSI, 0x9d OSC, 0x90 DCS, 0x9c ST, 0x84 IND, ...), each
    /// acting as ESC and the byte minus 0x40, and 0xa0-0xff are Latin-1 characters.
    pub fn set_utf8(&mut self, utf8: bool) {
        self.eight_bit = !utf8;
        self.utf8 = Utf8::default();
    }

    /// Parses `bytes`, calling `performer` for every recognized action. Returns how many
    /// bytes it took: all of them, unless the performer paused it ([`Perform::paused`]).
    pub fn advance<P: Perform>(&mut self, performer: &mut P, bytes: &[u8]) -> usize {
        self.stop = false;
        if self.eight_bit {
            return self.advance_eight_bit(performer, bytes);
        }
        self.advance_utf8(performer, bytes)
    }

    #[cold]
    #[inline(never)]
    fn advance_eight_bit<P: Perform>(&mut self, p: &mut P, bytes: &[u8]) -> usize {
        let mut rest = bytes;
        while !rest.is_empty() {
            let n = rest.iter().position(|&b| b >= 0x80).unwrap_or(rest.len());
            let taken = self.advance_utf8(p, &rest[..n]);
            if self.stop {
                return bytes.len() - rest.len() + taken;
            }
            let Some(&b) = rest.get(n) else {
                return bytes.len();
            };
            match (b, self.state) {
                (0x80..=0x9f, _) => {
                    self.step(p, 0x1b);
                    self.step(p, b - 0x40);
                }
                (_, State::Ground) => p.print(b as char),
                // OSC text is Latin-1 here, kept as UTF-8.
                (_, State::OscString) => {
                    let mut utf8 = [0; 2];
                    self.advance_utf8(p, (b as char).encode_utf8(&mut utf8).as_bytes());
                }
                // String data; ignored inside sequence headers.
                _ => {
                    self.advance_utf8(p, &[b]);
                }
            }
            rest = &rest[n + 1..];
            if self.stop {
                break;
            }
        }
        bytes.len() - rest.len()
    }

    fn advance_utf8<P: Perform>(&mut self, performer: &mut P, bytes: &[u8]) -> usize {
        let mut i = 0;
        while i < bytes.len() && !self.stop {
            i = match self.state {
                State::Ground => self.ground(performer, bytes, i),
                State::CsiEntry | State::CsiParam => self.csi_params(performer, bytes, i),
                State::OscString | State::ApcString => self.osc_string(performer, bytes, i),
                State::DcsPassthrough => self.dcs_string(performer, bytes, i),
                _ => {
                    self.step(performer, bytes[i]);
                    i + 1
                }
            };
        }
        i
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
                    if let Some(end) = self.csi_complete(p, bytes, i + 2) {
                        if p.paused() {
                            self.stop = true;
                            return end;
                        }
                        i = end;
                        // Colored output: text usually follows the sequence directly.
                        if let Some(0x20..=0x7e) = bytes.get(i) {
                            let n = scan::printable_run(&bytes[i..]);
                            p.print_ascii(&bytes[i..i + n]);
                            i += n;
                        }
                        continue;
                    }
                    // Complete control sequences are handled without leaving the ground loop.
                    self.enter_params(State::CsiEntry);
                    i = self.csi_params(p, bytes, i + 2);
                    if self.state != State::Ground || self.stop {
                        return i;
                    }
                }
                0x00..=0x1f => {
                    p.execute(b);
                    i += 1;
                }
                0x7f => i += 1,
                _ => match p.print_utf8(&bytes[i..]) {
                    0 => {
                        self.utf8_start(p, b);
                        i += 1;
                    }
                    n => i += n,
                },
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

    /// Parses and dispatches a CSI sequence that is complete in `bytes` from
    /// `i` and has only digits, `;` and `:` before its final byte, without the
    /// state machine. `None` leaves the sequence to `csi_params`.
    #[inline]
    fn csi_complete<P: Perform>(&mut self, p: &mut P, bytes: &[u8], mut i: usize) -> Option<usize> {
        self.params.clear();
        let mut param = 0u32;
        let mut digits = false;
        loop {
            match *bytes.get(i)? {
                b @ b'0'..=b'9' => {
                    param = (param * 10 + (b - b'0') as u32).min(u16::MAX as u32);
                    digits = true;
                }
                b @ (b';' | b':') => {
                    if !digits {
                        self.params.omit();
                    }
                    if !self.params.push(param as u16, false) {
                        return None;
                    }
                    if b == b':' {
                        self.params.next_is_sub();
                    }
                    param = 0;
                    digits = false;
                }
                b @ 0x40..=0x7e => {
                    if digits || !self.params.is_empty() {
                        if !digits {
                            self.params.omit();
                        }
                        if !self.params.push(param as u16, false) {
                            return None;
                        }
                    }
                    p.csi_dispatch(&self.params, &[], false, b);
                    return Some(i + 1);
                }
                _ => return None,
            }
            i += 1;
        }
    }

    /// Streaming fallback for incomplete and private CSI sequences.
    fn csi_params<P: Perform>(&mut self, p: &mut P, bytes: &[u8], mut i: usize) -> usize {
        // The open parameter lives in a register here; it saturates at u16::MAX.
        let mut param = self.param as u32;
        let start = i;
        while let Some(&b) = bytes.get(i) {
            match b {
                b'0'..=b'9' => {
                    self.param_digits = true;
                    param = (param * 10 + (b - b'0') as u32).min(u16::MAX as u32)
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
            // Digits or separators were seen: a parameter is open.
            self.param_open = true;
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

    /// Device control string data up to the next byte that ends or cancels it, in one call.
    fn dcs_string<P: Perform>(&mut self, p: &mut P, bytes: &[u8], i: usize) -> usize {
        let rest = &bytes[i..];
        let n = rest
            .iter()
            .position(|&b| matches!(b, 0x18 | 0x1a | 0x1b | 0x7f))
            .unwrap_or(rest.len());
        if n > 0 {
            p.put_bytes(&rest[..n]);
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
                } else if matches!(self.state, State::OscString | State::ApcString) {
                    self.release_string();
                }
                p.execute(b);
                self.state = State::Ground;
                return;
            }
            0x1b => {
                match self.state {
                    State::DcsPassthrough => p.unhook(),
                    State::OscString => self.dispatch_osc(p, false),
                    State::ApcString => self.dispatch_apc(p),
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
                b'X' | b'^' => self.state = State::SosPmString,
                b'_' => {
                    self.osc.clear();
                    self.osc_overflow = false;
                    self.state = State::ApcString;
                }
                0x30..=0x7e => {
                    self.dispatch_esc(p, b);
                }
                _ => {}
            },
            State::EscapeIntermediate => match b {
                _ if c0 => p.execute(b),
                0x20..=0x2f => self.collect(b),
                0x30..=0x7e => {
                    self.dispatch_esc(p, b);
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
                    self.stop = p.paused();
                }
            }
            State::ApcString | State::DcsIgnore | State::SosPmString => {}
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
        self.param_digits = false;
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
        &self.intermediates[..(self.intermediate_len as usize).min(MAX_INTERMEDIATES)]
    }

    fn param_byte(&mut self, b: u8) {
        match b {
            b';' => self.finish_param(false),
            b':' => self.finish_param(true),
            _ => {
                self.param_digits = true;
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
        if !self.param_digits {
            self.params.omit();
        }
        self.param_digits = false;
        if !self.params.push(self.param, self.param_sub) {
            self.ignoring = true;
        }
        self.param = 0;
        self.param_sub = next_sub;
        self.param_open = true;
    }

    fn close_params(&mut self) {
        if self.param_open && !self.param_digits {
            self.params.omit();
        }
        if self.param_open && !self.params.push(self.param, self.param_sub) {
            self.ignoring = true;
        }
    }

    fn dispatch_csi<P: Perform>(&mut self, p: &mut P, action: u8) {
        self.close_params();
        p.csi_dispatch(&self.params, self.intermediates(), self.ignoring, action);
        self.state = State::Ground;
        self.stop = p.paused();
    }

    fn dispatch_esc<P: Perform>(&mut self, p: &mut P, byte: u8) {
        p.esc_dispatch(self.intermediates(), self.ignoring, byte);
        self.state = State::Ground;
        self.stop = p.paused();
    }

    fn hook<P: Perform>(&mut self, p: &mut P, action: u8) {
        self.close_params();
        p.hook(&self.params, self.intermediates(), self.ignoring, action);
        self.state = State::DcsPassthrough;
    }

    // A checkpoint must not retain completed or cancelled clipboard payloads.
    fn release_string(&mut self) {
        if self.osc.capacity() > OSC_KEEP_CAPACITY {
            self.osc = Vec::new();
        } else {
            self.osc.clear();
        }
    }

    fn dispatch_apc<P: Perform>(&mut self, p: &mut P) {
        if !self.osc_overflow {
            p.apc_dispatch(&self.osc);
            self.stop = p.paused();
        }
        self.release_string();
    }

    fn dispatch_osc<P: Perform>(&mut self, p: &mut P, bell_terminated: bool) {
        if !self.osc_overflow {
            p.osc_dispatch(&self.osc, bell_terminated);
            self.stop = p.paused();
        }
        self.release_string();
    }
}

impl std::fmt::Debug for Parser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Parser")
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}
