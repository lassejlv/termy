//! iTerm2's session status, OSC 21337: a dot color, a status line and its color, and a
//! detail line. It is kept as the root OSC 7501 record (idle, with the colors) so the
//! embedder reads one model; once a program sends OSC 7501, 21337 is ignored: 7501 wins.

use super::Terminal;
use super::event::Event;
use super::palette::{Rgb, parse_color};
use super::status::{MAX_MSG, MAX_TITLE, StatusRecord};

/// Longest OSC 21337 payload taken.
const MAX_REPORT: usize = 8192;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Fields {
    indicator: Option<Rgb>,
    status: Option<String>,
    status_color: Option<Rgb>,
    detail: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct SessionStatus {
    fields: Fields,
    /// `expires-on=progress-end`: the fields once the OSC 9;4 progress bar stops.
    then: Option<Fields>,
}

impl Terminal {
    /// OSC 21337 ; key=value ; ... — omitted fields stay, empty ones clear, unknown keys are
    /// ignored; a bad color or text drops the whole report.
    pub(super) fn osc_session_status(&mut self, rest: &[u8]) {
        if self.status.is_native() || rest.len() > MAX_REPORT {
            return;
        }
        let mut fields = self.session_status.fields.clone();
        let (mut then, mut expires) = (Fields::default(), false);
        for pair in pairs(rest) {
            let (key, value) = match pair.iter().position(|&b| b == b'=') {
                Some(i) => (&pair[..i], &pair[i + 1..]),
                None => continue,
            };
            let ok = match key {
                b"indicator" => color(value).map(|c| fields.indicator = c),
                b"status" => text(value, MAX_TITLE).map(|t| fields.status = t),
                b"status-color" => color(value).map(|c| fields.status_color = c),
                b"detail" => text(value, MAX_MSG).map(|t| fields.detail = t),
                b"expires-on" => {
                    expires = value == b"progress-end";
                    Some(())
                }
                b"then-indicator" => color(value).map(|c| then.indicator = c),
                b"then-status" => text(value, MAX_TITLE).map(|t| then.status = t),
                b"then-status-color" => color(value).map(|c| then.status_color = c),
                b"then-detail" => text(value, MAX_MSG).map(|t| then.detail = t),
                _ => Some(()),
            };
            if ok.is_none() {
                return;
            }
        }
        self.session_status = SessionStatus {
            fields,
            then: expires.then_some(then),
        };
        self.publish_session_status();
    }

    /// The OSC 9;4 progress bar stopped: an `expires-on=progress-end` status gives way to its
    /// `then-` fields (none: it is cleared). iTerm2 waits about three seconds first; that
    /// delay is the embedder's to add.
    pub(super) fn session_status_progress_ended(&mut self) {
        if let Some(then) = self.session_status.then.take()
            && !self.status.is_native()
        {
            self.session_status.fields = then;
            self.publish_session_status();
        }
    }

    fn publish_session_status(&mut self) {
        let f = self.session_status.fields.clone();
        let record = (f != Fields::default())
            .then(|| StatusRecord::session(f.status, f.detail, f.indicator, f.status_color));
        self.status.set_session(record);
        self.events.push(Event::ProgramStatus);
    }
}

/// The `;`-separated pairs, with `\;` and `\\` unescaped.
fn pairs(rest: &[u8]) -> Vec<Vec<u8>> {
    let mut out = vec![Vec::new()];
    let mut bytes = rest.iter();
    while let Some(&b) = bytes.next() {
        match b {
            b'\\' => {
                if let Some(&next) = bytes.next() {
                    out.last_mut().expect("never empty").push(next);
                }
            }
            b';' => out.push(Vec::new()),
            _ => out.last_mut().expect("never empty").push(b),
        }
    }
    out
}

/// `#rrggbb` or `rgb:rr/gg/bb`; empty clears (`Some(None)`); `None` is invalid.
fn color(value: &[u8]) -> Option<Option<Rgb>> {
    if value.is_empty() {
        return Some(None);
    }
    parse_color(value).map(Some)
}

/// UTF-8 without control characters, at most `max` bytes; empty clears.
fn text(value: &[u8], max: usize) -> Option<Option<String>> {
    if value.is_empty() {
        return Some(None);
    }
    let text = std::str::from_utf8(value).ok()?;
    (text.len() <= max && !text.chars().any(char::is_control)).then(|| Some(text.to_owned()))
}

crate::snapshot::record!(Fields {
    indicator,
    status,
    status_color,
    detail
});
crate::snapshot::record!(SessionStatus { fields, then });
