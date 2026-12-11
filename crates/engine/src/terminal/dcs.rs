//! Device control strings: DECRQSS and XTGETTCAP replies, and sixel images.

use super::{CursorShape, Terminal, sgr};
use crate::parser::Params;

/// Longest DCS payload collected; longer requests are dropped.
const MAX_REQUEST: usize = 1024;

/// XTGETTCAP answers: terminfo capability, and its string value (`None`
/// for a boolean), with escapes as the bytes they stand for.
const CAPABILITIES: &[(&str, Option<&str>)] = &[
    ("TN", Some("xterm-256color")),
    ("name", Some("xterm-256color")),
    ("Co", Some("256")),
    ("colors", Some("256")),
    ("RGB", Some("8/8/8")),
    ("Tc", None),
    ("XT", None),
    ("fullkbd", None),
    ("Ms", Some("\x1b]52;%p1%s;%p2%s\x07")),
    ("Ss", Some("\x1b[%p1%d q")),
    ("Se", Some("\x1b[2 q")),
    ("Cs", Some("\x1b]12;%p1%s\x07")),
    ("Cr", Some("\x1b]112\x07")),
    ("Smulx", Some("\x1b[4:%p1%dm")),
    (
        "Setulc",
        Some("\x1b[58:2::%p1%{65536}%/%d:%p1%{256}%/%{255}%&%d:%p1%{255}%&%d%;m"),
    ),
    ("Smol", Some("\x1b[53m")),
    ("Rmol", Some("\x1b[55m")),
    ("Sync", Some("\x1b[?2026%?%p1%{1}%-%tl%eh%;")),
    ("BE", Some("\x1b[?2004h")),
    ("BD", Some("\x1b[?2004l")),
    ("PS", Some("\x1b[200~")),
    ("PE", Some("\x1b[201~")),
    ("u6", Some("\x1b[%i%d;%dR")),
    ("u7", Some("\x1b[6n")),
    ("u8", Some("\x1b[?%[;0123456789]c")),
    ("u9", Some("\x1b[c")),
    ("kbs", Some("\x7f")),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Request {
    #[default]
    None,
    /// `DCS $ q Pt ST`
    Decrqss,
    /// `DCS + q Pt ST`
    Xtgettcap,
    /// `DCS P1 ; P2 ; P3 q` sixel data `ST`
    Sixel,
    /// `DCS Pc ; Pl | key/hex ; ... ST` (DECUDK)
    Udk,
    /// `DCS Pm p` ReGIS `ST`
    Regis,
}

#[derive(Debug, Default)]
pub(super) struct Dcs {
    request: Request,
    data: Vec<u8>,
}

impl Dcs {
    pub fn hook(&mut self, _params: &Params, intermediates: &[u8], ignore: bool, action: u8) {
        self.data.clear();
        self.request = match (ignore, intermediates, action) {
            (false, [b'$'], b'q') => Request::Decrqss,
            (false, [b'+'], b'q') => Request::Xtgettcap,
            _ => Request::None,
        };
    }

    pub fn put(&mut self, byte: u8) {
        if self.request != Request::None {
            if self.data.len() < MAX_REQUEST {
                self.data.push(byte);
            } else {
                self.request = Request::None;
            }
        }
    }
}

impl Terminal {
    pub(super) fn dcs_hook(
        &mut self,
        params: &Params,
        intermediates: &[u8],
        ignore: bool,
        action: u8,
    ) {
        match (ignore, intermediates, action) {
            (false, [], b'q') => {
                self.dcs.request = Request::Sixel;
                self.sixel_start(params.get(1).unwrap_or(0));
            }
            (false, [], b'|') => {
                self.dcs.request = Request::Udk;
                self.udk_start(params);
            }
            (false, [], b'p') => {
                self.dcs.request = Request::Regis;
                self.regis_start(params);
            }
            _ => self.dcs.hook(params, intermediates, ignore, action),
        }
    }

    pub(super) fn dcs_put(&mut self, bytes: &[u8]) {
        match self.dcs.request {
            Request::Sixel => self.graphics.sixel_data(bytes),
            Request::Udk => self.udk_put(bytes),
            Request::Regis => self.regis_put(bytes),
            _ => {
                for &b in bytes {
                    self.dcs.put(b);
                }
            }
        }
    }

    pub(super) fn dcs_unhook(&mut self) {
        match std::mem::take(&mut self.dcs.request) {
            Request::Decrqss => self.decrqss(),
            Request::Xtgettcap => self.xtgettcap(),
            Request::Sixel => self.sixel_finish(),
            Request::Udk => self.udk_finish(),
            Request::Regis => self.regis_finish(),
            Request::None => {}
        }
    }

    /// One reply per requested name: `DCS 1 + r name[=value] ST` for a known
    /// capability (hex encoded), `DCS 0 + r name ST` otherwise. A name that is
    /// not hex is not echoed: its bytes would be typed into the program's
    /// input, so a file shown with `cat` could send CR, ^C or a command line.
    fn xtgettcap(&mut self) {
        let data = std::mem::take(&mut self.dcs.data);
        for hex_name in data.split(|&b| b == b';') {
            let name = hex_decode(hex_name);
            let hex_name: &[u8] = if name.is_some() { hex_name } else { b"" };
            let cap = name
                .as_deref()
                .and_then(|n| CAPABILITIES.iter().find(|(cap, _)| cap.as_bytes() == n));
            let mut reply = match cap {
                Some((_, Some(value))) => {
                    let mut out = b"\x1bP1+r".to_vec();
                    out.extend_from_slice(hex_name);
                    out.push(b'=');
                    hex_encode(value.as_bytes(), &mut out);
                    out
                }
                Some((_, None)) => [b"\x1bP1+r", hex_name].concat(),
                None => [b"\x1bP0+r", hex_name].concat(),
            };
            reply.extend_from_slice(b"\x1b\\");
            self.reply_bytes(&reply);
        }
        self.dcs.data = data;
    }

    fn decrqss(&mut self) {
        let m = self.margins;
        let value = match self.dcs.data.as_slice() {
            b"m" => Some(format!("{}m", sgr::describe(&self.cursor.pen.style))),
            b"r" => Some(format!("{};{}r", m.top + 1, m.bottom + 1)),
            b"s" => Some(format!("{};{}s", m.left + 1, m.right + 1)),
            b" q" => {
                let base = match self.cursor_shape {
                    CursorShape::Block => 1,
                    CursorShape::Underline => 3,
                    CursorShape::Bar => 5,
                };
                Some(format!("{} q", base + !self.cursor_blink as u8))
            }
            b"\"q" => Some(format!("{}\"q", self.cursor.pen.protected as u8)),
            _ => None,
        };
        match value {
            Some(v) => self.reply(format_args!("\x1bP1$r{v}\x1b\\")),
            None => self.reply(format_args!("\x1bP0$r\x1b\\")),
        }
    }
}

fn hex_decode(hex: &[u8]) -> Option<Vec<u8>> {
    let digit = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    hex.chunks(2)
        .map(|pair| Some(digit(pair[0])? << 4 | digit(pair[1])?))
        .collect()
}

fn hex_encode(bytes: &[u8], out: &mut Vec<u8>) {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    for &b in bytes {
        out.extend_from_slice(&[DIGITS[(b >> 4) as usize], DIGITS[(b & 15) as usize]]);
    }
}
