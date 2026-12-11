//! Operating system commands: dispatch, title, working directory, hyperlinks, clipboard.

use super::cursor::PenCell;
use super::{Terminal, base64};
use crate::parser::Params;
use crate::terminal::event::Event;

/// Longest window title kept, in bytes.
const MAX_TITLE: usize = 4096;
/// Longest hyperlink URI accepted, in bytes.
const MAX_URI: usize = 8192;
/// Longest hyperlink `id=` accepted, in bytes.
const MAX_LINK_ID: usize = 256;

/// An OSC 8 hyperlink.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Hyperlink {
    id: String,
    uri: String,
}

impl Hyperlink {
    pub fn uri(&self) -> &str {
        &self.uri
    }

    /// The `id=` parameter, which ties together cells of one link split by other output.
    pub fn id(&self) -> Option<&str> {
        (!self.id.is_empty()).then_some(self.id.as_str())
    }
}

/// Appends the OSC 52 answer to a clipboard read (`Event::ClipboardLoad`) to `out`.
pub fn encode_clipboard_reply(selection: u8, data: &[u8], out: &mut Vec<u8>) {
    out.extend_from_slice(b"\x1b]52;");
    out.push(selection);
    out.push(b';');
    base64::encode(data, out);
    out.extend_from_slice(b"\x1b\\");
}

/// At most `max` bytes of `bytes` as text, cut at a character boundary.
pub(super) fn text_prefix(bytes: &[u8], max: usize) -> String {
    let mut end = bytes.len().min(max);
    while end < bytes.len() && end > 0 && (bytes[end] & 0xc0) == 0x80 {
        end -= 1;
    }
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

/// `bytes` as text when it is UTF-8 without control characters and at most `max` bytes.
pub(super) fn plain_text(bytes: &[u8], max: usize) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok().filter(|t| t.len() <= max)?;
    (!text.chars().any(char::is_control)).then(|| text.to_owned())
}

pub(super) fn split_once(data: &[u8], sep: u8) -> (&[u8], &[u8]) {
    match data.iter().position(|&b| b == sep) {
        Some(i) => (&data[..i], &data[i + 1..]),
        None => (data, &[]),
    }
}

/// A decimal number of up to five digits (OSC 30101 is the longest command).
pub(super) fn number(digits: &[u8]) -> Option<u16> {
    if digits.is_empty() || digits.len() > 5 || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(digits).ok()?.parse().ok()
}

pub(super) fn percent_decode(s: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        let hex = s
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match (s[i], hex) {
            (b'%', Some(v)) => {
                out.push(v);
                i += 3;
            }
            (b, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    out
}

impl Terminal {
    pub(super) fn osc(&mut self, data: &[u8], bell_terminated: bool) {
        let (command, rest) = split_once(data, b';');
        let Some(command) = number(command) else {
            return;
        };
        let st = if bell_terminated { "\x07" } else { "\x1b\\" };
        match command {
            0..=2 => {
                let text = text_prefix(&self.title_text(rest), MAX_TITLE);
                if command != 2 {
                    self.icon = text.clone();
                }
                if command != 1 {
                    self.set_title(text);
                }
            }
            4 => self.osc_palette(rest, st),
            5 => self.osc_special_colors(rest, st),
            6 | 106 => self.osc_special_modes(command, rest),
            7 => self.osc_cwd(rest),
            8 => self.osc_hyperlink(rest),
            9 => self.osc_notify(rest),
            10..=19 => self.osc_dynamic_colors(command, rest, st),
            21 => self.osc_kitty_colors(rest, st),
            22 => self.osc_pointer_shape(rest, st),
            46 => self.osc_log_file(rest),
            60..=62 => self.report_allowed(command, rest, st),
            50 => self.osc_font(rest, st),
            52 => self.osc_clipboard(rest),
            66 => self.osc_text_size(rest),
            99 => self.osc_kitty_notification(rest, st),
            104 => self.osc_reset_palette(rest),
            105 => self.osc_reset_special(rest),
            110..=119 => self.osc_reset_dynamic(command),
            133 => self.osc_shell_mark(rest),
            176 => self.osc_app_id(rest),
            777 => self.osc_rxvt(rest),
            1337 => self.osc_iterm(rest, st),
            3008 => self.osc_context(rest),
            5522 => self.osc_kitty_clipboard(rest),
            7501 => self.osc_program_status(rest, st),
            21337 => self.osc_session_status(rest),
            30001 => self.push_colors(&Params::default()),
            30101 => self.pop_colors(&Params::default()),
            _ => {}
        }
    }

    pub(super) fn set_title(&mut self, title: String) {
        if title != self.title {
            self.title = title.clone();
            self.events.push(Event::Title(title));
        }
    }

    /// OSC 7 ; file://host/path
    fn osc_cwd(&mut self, rest: &[u8]) {
        let Some(url) = rest
            .strip_prefix(b"file://")
            .or_else(|| rest.strip_prefix(b"kitty-shell-cwd://"))
        else {
            return;
        };
        let Some(slash) = url.iter().position(|&b| b == b'/') else {
            return;
        };
        let path = String::from_utf8_lossy(&percent_decode(&url[slash..])).into_owned();
        self.cwd = Some(path.clone());
        self.events.push(Event::Cwd(path));
    }

    /// OSC 8 ; params ; uri — an empty URI ends the link.
    fn osc_hyperlink(&mut self, rest: &[u8]) {
        let (params, uri) = split_once(rest, b';');
        let id = params
            .split(|&b| b == b':')
            .find_map(|kv| kv.strip_prefix(b"id="))
            .unwrap_or_default();
        let link = if uri.is_empty() || uri.len() > MAX_URI || id.len() > MAX_LINK_ID {
            0
        } else {
            self.intern_link(Hyperlink {
                id: String::from_utf8_lossy(id).into_owned(),
                uri: String::from_utf8_lossy(uri).into_owned(),
            })
        };
        if link != self.cursor.pen.link {
            self.cursor.pen.link = link;
            self.cursor.pen.id = PenCell::NONE;
        }
    }
}

crate::snapshot::record!(Hyperlink { id, uri }, |v| v.uri.len() <= 3 * MAX_URI
    && v.id.len() <= 3 * MAX_LINK_ID
    && (!v.uri.is_empty() || v.id.is_empty()));
