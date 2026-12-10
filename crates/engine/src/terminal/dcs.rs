//! Device control strings: DECRQSS and XTGETTCAP replies.

use super::{CursorShape, Terminal, sgr};
use crate::parser::Params;

/// Longest DCS payload collected; longer requests are dropped.
const MAX_REQUEST: usize = 64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Request {
    #[default]
    None,
    /// `DCS $ q Pt ST`
    Decrqss,
    /// `DCS + q Pt ST`
    Xtgettcap,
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
    pub(super) fn dcs_unhook(&mut self) {
        match std::mem::take(&mut self.dcs.request) {
            Request::Decrqss => self.decrqss(),
            Request::Xtgettcap => self.reply(format_args!("\x1bP0+r\x1b\\")),
            Request::None => {}
        }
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
