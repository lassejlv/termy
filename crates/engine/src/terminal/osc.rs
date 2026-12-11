//! Operating system commands: title, colors, working directory, hyperlinks, clipboard.

use super::cursor::PenCell;
use super::palette::{Rgb, parse_color};
use super::{Terminal, base64};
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

fn split_once(data: &[u8], sep: u8) -> (&[u8], &[u8]) {
    match data.iter().position(|&b| b == sep) {
        Some(i) => (&data[..i], &data[i + 1..]),
        None => (data, &[]),
    }
}

fn number(digits: &[u8]) -> Option<u16> {
    if digits.is_empty() || digits.len() > 4 || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(digits).ok()?.parse().ok()
}

fn percent_decode(s: &[u8]) -> Vec<u8> {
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
            0 | 2 => self.set_title(text_prefix(rest, MAX_TITLE)),
            4 => self.osc_palette(rest, st),
            7 => self.osc_cwd(rest),
            8 => self.osc_hyperlink(rest),
            9 => self.osc_notify(rest),
            10..=12 => {
                for (i, spec) in rest.split(|&b| b == b';').enumerate() {
                    if command as usize + i > 12 {
                        break;
                    }
                    self.osc_dynamic_color(command + i as u16, spec, st);
                }
            }
            52 => self.osc_clipboard(rest),
            133 => self.osc_shell_mark(rest),
            777 => self.osc_rxvt(rest),
            104 => {
                if rest.is_empty() {
                    self.palette.colors = self.default_palette.colors;
                } else {
                    for index in rest.split(|&b| b == b';').filter_map(number) {
                        if let Some(&default) = self.default_palette.colors.get(index as usize) {
                            self.palette.colors[index as usize] = default;
                        }
                    }
                }
                self.damage.mark_all();
            }
            110 => self.palette.foreground = self.default_palette.foreground,
            111 => self.palette.background = self.default_palette.background,
            112 => self.palette.cursor = self.default_palette.cursor,
            _ => {}
        }
        if matches!(command, 110..=112) {
            self.damage.mark_all();
        }
    }

    pub(super) fn set_title(&mut self, title: String) {
        if title != self.title {
            self.title = title.clone();
            self.events.push(Event::Title(title));
        }
    }

    fn color_reply(&mut self, prefix: std::fmt::Arguments<'_>, c: Rgb, st: &str) {
        let (r, g, b) = (c.r as u16 * 257, c.g as u16 * 257, c.b as u16 * 257);
        self.reply(format_args!(
            "\x1b]{prefix};rgb:{r:04x}/{g:04x}/{b:04x}{st}"
        ));
    }

    /// OSC 4 ; index ; spec [; index ; spec ...]
    fn osc_palette(&mut self, rest: &[u8], st: &str) {
        let mut parts = rest.split(|&b| b == b';');
        while let (Some(index), Some(spec)) = (parts.next(), parts.next()) {
            let Some(index) = number(index).filter(|&i| i < 256) else {
                continue;
            };
            if spec == b"?" {
                let color = self.palette.colors[index as usize];
                self.color_reply(format_args!("4;{index}"), color, st);
            } else if let Some(color) = parse_color(spec) {
                self.palette.colors[index as usize] = color;
                self.damage.mark_all();
            }
        }
    }

    /// OSC 10/11/12: default foreground, background and cursor color.
    fn osc_dynamic_color(&mut self, which: u16, spec: &[u8], st: &str) {
        if spec == b"?" {
            let color = match which {
                10 => self.palette.foreground,
                11 => self.palette.background,
                _ => self.palette.cursor.unwrap_or(self.palette.foreground),
            };
            self.color_reply(format_args!("{which}"), color, st);
        } else if let Some(color) = parse_color(spec) {
            match which {
                10 => self.palette.foreground = color,
                11 => self.palette.background = color,
                _ => self.palette.cursor = Some(color),
            }
            self.damage.mark_all();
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
        let path = percent_decode(&url[slash..]);
        self.events
            .push(Event::Cwd(String::from_utf8_lossy(&path).into_owned()));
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
            let key = Hyperlink {
                id: String::from_utf8_lossy(id).into_owned(),
                uri: String::from_utf8_lossy(uri).into_owned(),
            };
            match self.links.lookup(&key) {
                Some(link) => link,
                None => {
                    if self.links.wants_collect() {
                        self.collect_garbage();
                    }
                    self.links.insert(key).unwrap_or(0)
                }
            }
        };
        if link != self.cursor.pen.link {
            self.cursor.pen.link = link;
            self.cursor.pen.id = PenCell::NONE;
        }
    }

    /// OSC 52 ; selection ; base64 | ?
    fn osc_clipboard(&mut self, rest: &[u8]) {
        let (selection, data) = split_once(rest, b';');
        let selection = selection.first().copied().unwrap_or(b'c');
        if data == b"?" {
            self.events.push(Event::ClipboardLoad { selection });
        } else if let Some(data) = base64::decode(data) {
            self.events.push(Event::ClipboardStore { selection, data });
        }
    }
}
