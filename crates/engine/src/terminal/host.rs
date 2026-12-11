//! Requests a program makes of the application around the terminal: OSC 50 font changes and
//! queries, OSC 46 and DEC mode 46 output logging, and foot's OSC 176 application id. The
//! engine reports them as events; the security policy decides which are allowed.

use super::Terminal;
use super::event::Event;
use super::osc::plain_text;

const MAX_FAMILY: usize = 256;
const MAX_PATH: usize = 4096;
const MAX_APP_ID: usize = 256;

/// What OSC 50 asks of the font.
#[derive(Clone, Debug, PartialEq)]
pub enum FontRequest {
    /// Use `family`, at `size` points when given (`Family:size=12`, `xft:Family-12`).
    Set { family: String, size: Option<f32> },
    /// xterm's `#+n` / `#-n`: `n` sizes larger or smaller (`#+` alone is one).
    Step(i32),
    /// xterm's `#0`: back to the configured font.
    Reset,
}

impl Terminal {
    /// OSC 50 ; spec | ? — a change needs `SecurityPolicy::allow_font_change`; a query is
    /// answered with the font the embedder set ([`Terminal::set_font`]).
    pub(super) fn osc_font(&mut self, rest: &[u8], st: &str) {
        if rest.first() == Some(&b'?') {
            if let Some((family, size)) = &self.font {
                let family: String = family.chars().filter(|c| !c.is_control()).collect();
                let size = *size;
                self.reply(format_args!("\x1b]50;{family}:size={size}{st}"));
            }
            return;
        }
        if !self.security.allow_font_change {
            return;
        }
        if let Some(request) = font_request(rest) {
            self.events.push(Event::FontChange(request));
        }
    }

    /// The font the window uses, for OSC 50 queries.
    pub fn set_font(&mut self, family: &str, size: f32) {
        self.font = Some((family.to_owned(), size));
    }

    /// OSC 46 ; path — where DEC mode 46 logs output; empty for the default.
    pub(super) fn osc_log_file(&mut self, rest: &[u8]) {
        if !self.security.allow_log_file {
            return;
        }
        if let Some(path) = plain_text(rest, MAX_PATH) {
            let path = (!path.is_empty()).then_some(path);
            self.events.push(Event::LogFile(path));
        }
    }

    /// DEC mode 46: start or stop logging the program's output.
    pub(super) fn set_logging(&mut self, on: bool) {
        if self.security.allow_log_file && self.modes.logging != on {
            self.modes.logging = on;
            self.events.push(Event::Logging(on));
        }
    }

    /// OSC 176 ; app-id (foot): the Wayland app_id / X11 class to use; empty for the default.
    pub(super) fn osc_app_id(&mut self, rest: &[u8]) {
        if let Some(id) = plain_text(rest, MAX_APP_ID) {
            self.events.push(Event::AppId(id));
        }
    }
}

/// `[xft:]family[:size=N]`, `family-N`, `#[+|-][n] [spec]`. X11 core font names (XLFD,
/// starting with `-` or `*`) can't be used and are ignored.
fn font_request(spec: &[u8]) -> Option<FontRequest> {
    let spec = std::str::from_utf8(spec).ok()?;
    if let Some(index) = spec.strip_prefix('#') {
        let (index, font) = index.split_once(' ').unwrap_or((index, ""));
        if !font.is_empty() {
            return font_request(font.as_bytes());
        }
        let steps = |n: &str, sign: i32| match n {
            "" => Some(sign),
            n => n
                .parse::<i32>()
                .ok()
                .filter(|n| (0..=100).contains(n))
                .map(|n| sign * n),
        };
        return match index.as_bytes().first() {
            Some(b'+') => steps(&index[1..], 1).map(FontRequest::Step),
            Some(b'-') => steps(&index[1..], -1).map(FontRequest::Step),
            _ if index.is_empty() || index == "0" => Some(FontRequest::Reset),
            _ => None,
        };
    }
    let spec = spec.strip_prefix("xft:").unwrap_or(spec);
    if spec.starts_with(['-', '*']) || spec.chars().any(char::is_control) {
        return None;
    }
    let (family, size) = match spec.split_once(":size=") {
        Some((family, size)) => (family, Some(size.split(':').next()?.parse::<f32>().ok()?)),
        None => match spec.rsplit_once('-') {
            Some((family, size)) if size.parse::<f32>().is_ok() => (family, size.parse().ok()),
            _ => (spec.split(':').next()?, None),
        },
    };
    let size = size.filter(|s| (1.0..=200.0).contains(s));
    let family = family.trim();
    if family.is_empty() || family.len() > MAX_FAMILY {
        return None;
    }
    Some(FontRequest::Set {
        family: family.to_owned(),
        size,
    })
}
