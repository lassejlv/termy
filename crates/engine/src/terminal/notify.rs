//! kitty's desktop notification protocol, OSC 99
//! (<https://sw.kovidgoyal.net/kitty/desktop-notifications/>): chunked title and body,
//! identifiers, urgency, occasions, actions, buttons, icons by name, sounds, expiry, close
//! requests and queries. Showing them is the embedder's; it answers activations, closes and
//! `alive` queries through the `Terminal` methods here.

use std::collections::VecDeque;

use super::Terminal;
use super::base64;
use super::event::Event;

/// Most notifications assembled from chunks at once; the oldest is dropped past it.
const MAX_PENDING: usize = 8;
/// Longest title or body kept, in bytes.
const MAX_TEXT: usize = 8192;
/// Most notification types, icon names or buttons kept.
const MAX_LIST: usize = 16;
/// Longest identifier, app name, type, icon name, sound or button, in bytes.
const MAX_WORD: usize = 256;

/// How urgent a notification is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Urgency {
    Low,
    #[default]
    Normal,
    Critical,
}

/// When a notification should be shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Occasion {
    #[default]
    Always,
    /// Only while the window doesn't have keyboard focus.
    Unfocused,
    /// Only while the window is not visible to the user.
    Invisible,
}

/// A notification a program asked for with OSC 99. All text is plain text from the
/// program: show it as such, and say which terminal it came from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DesktopNotification {
    /// The program's identifier (`[A-Za-z0-9_+.-]`): a later notification with the same id
    /// replaces this one. `None` for an unidentified notification.
    pub id: Option<String>,
    pub title: String,
    pub body: String,
    /// The application name, for filtering and finding an icon.
    pub app_name: Option<String>,
    /// Notification types (freedesktop categories), for filtering.
    pub types: Vec<String>,
    /// Icon names to try in order (application ids or symbols like `error`, `info`).
    pub icon_names: Vec<String>,
    /// An icon data cache key (`g`); termy does not receive icon data itself.
    pub icon_id: Option<String>,
    /// Button labels; a click on button `n` (1-based) is reported if `report` is set.
    pub buttons: Vec<String>,
    pub urgency: Urgency,
    pub occasion: Occasion,
    /// Milliseconds until it closes itself: `None` the system's policy, `Some(0)` never.
    pub expires_ms: Option<u32>,
    /// Sound name: `system`, `silent`, `error`, `warn`, `info`, `question`, or another
    /// platform name; `None` is `system`.
    pub sound: Option<String>,
    /// Focus the terminal when the notification is activated (on unless `a=-focus`).
    pub focus: bool,
    /// Report activation with [`Terminal::notification_activated`].
    pub report: bool,
    /// Report closing with [`Terminal::notification_closed`].
    pub report_close: bool,
}

/// Notifications being assembled, by id (`""` for unidentified ones).
#[derive(Clone, Debug, Default)]
pub(super) struct Pending(VecDeque<(String, DesktopNotification)>);

impl crate::snapshot::Wire for Pending {
    fn encode(&self, w: &mut crate::snapshot::Writer) {
        w.put(&self.0.len());
        for entry in &self.0 {
            w.put(entry);
        }
    }
    fn decode(r: &mut crate::snapshot::Reader<'_>) -> crate::snapshot::Result<Self> {
        let n = r.count(MAX_PENDING)?;
        Ok(Self(
            (0..n)
                .map(|_| r.get())
                .collect::<crate::snapshot::Result<_>>()?,
        ))
    }
}

/// The metadata of one OSC 99 chunk.
struct Meta<'a> {
    pairs: Vec<(u8, &'a [u8])>,
}

impl Meta<'_> {
    fn get(&self, key: u8) -> Option<&[u8]> {
        self.pairs
            .iter()
            .rev()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| *v)
    }

    fn all(&self, key: u8) -> impl Iterator<Item = &[u8]> {
        self.pairs
            .iter()
            .filter(move |(k, _)| *k == key)
            .map(|(_, v)| *v)
    }
}

fn parse_meta(metadata: &[u8]) -> Meta<'_> {
    let pairs = metadata
        .split(|&b| b == b':')
        .filter_map(|pair| match pair {
            [key @ (b'a'..=b'z' | b'A'..=b'Z'), b'=', value @ ..] => Some((*key, value)),
            _ => None,
        })
        .collect();
    Meta { pairs }
}

/// An identifier with only the characters the protocol allows (anything else is removed, so
/// nothing else reaches a reply).
fn identifier(raw: &[u8]) -> String {
    raw.iter()
        .filter(|&&b| b.is_ascii_alphanumeric() || b"_-+.".contains(&b))
        .take(MAX_WORD)
        .map(|&b| b as char)
        .collect()
}

/// Escape-code-safe text: base64 decoded when `encoded`; `None` if it isn't UTF-8 or holds a
/// control character.
fn safe_text(raw: &[u8], encoded: bool) -> Option<String> {
    let bytes = if encoded {
        base64::decode(raw)?
    } else {
        raw.to_vec()
    };
    let text = String::from_utf8(bytes).ok()?;
    (!text.chars().any(char::is_control)).then_some(text)
}

fn word(raw: &[u8]) -> Option<String> {
    safe_text(raw, true).filter(|w| !w.is_empty() && w.len() <= MAX_WORD)
}

fn push_capped(text: &mut String, more: &str) {
    let room = MAX_TEXT.saturating_sub(text.len());
    let mut end = more.len().min(room);
    while !more.is_char_boundary(end) {
        end -= 1;
    }
    text.push_str(&more[..end]);
}

impl Terminal {
    /// OSC 99 ; metadata ; payload
    pub(super) fn osc_kitty_notification(&mut self, rest: &[u8], st: &str) {
        let Some(semi) = rest.iter().position(|&b| b == b';') else {
            return;
        };
        let (meta, payload) = (parse_meta(&rest[..semi]), &rest[semi + 1..]);
        let raw_id = meta.get(b'i');
        let id = raw_id.map(identifier).unwrap_or_default();
        let kind = meta.get(b'p').unwrap_or(b"title");
        match kind {
            b"?" => {
                self.reply(format_args!(
                    "\x1b]99;i={id}:p=?;a=focus,report:o=always,unfocused,invisible:p=title,body,close,?,alive,buttons:u=0,1,2:c=1:w=1:s=system,silent{st}"
                ));
                return;
            }
            b"alive" => {
                self.events.push(Event::NotificationsAliveQuery { id });
                return;
            }
            b"close" => {
                if raw_id.is_some() {
                    self.events.push(Event::CloseNotification { id });
                }
                return;
            }
            b"title" | b"body" | b"buttons" | b"icon" => {}
            _ => return,
        }
        let encoded = meta.get(b'e') == Some(b"1");
        let mut n = self.notifications.take(&id);
        n.id = raw_id.map(|_| id.clone());
        apply_meta(&mut n, &meta);
        match kind {
            b"title" | b"body" => {
                let Some(text) = safe_text(payload, encoded) else {
                    return;
                };
                let field = if kind == b"title" {
                    &mut n.title
                } else {
                    &mut n.body
                };
                push_capped(field, &text);
            }
            b"buttons" => {
                if let Some(text) = safe_text(payload, encoded) {
                    for label in text.split('\u{2028}').filter(|l| !l.is_empty()) {
                        if n.buttons.len() < MAX_LIST {
                            n.buttons.push(label.chars().take(MAX_WORD).collect());
                        }
                    }
                }
            }
            // Icon data is not kept: icons come by name (`n`) or cache key (`g`).
            _ => {}
        }
        if meta.get(b'd') == Some(b"0") {
            self.notifications.put(id, n);
            return;
        }
        if n.title.is_empty() {
            n.title = std::mem::take(&mut n.body);
        }
        if !n.title.is_empty() {
            self.events.push(Event::DesktopNotification(Box::new(n)));
        }
    }

    /// The user activated notification `id` (a click, or `button` 1-based): if it asked to
    /// be told (`report`), tells the program.
    pub fn notification_activated(&mut self, id: &str, button: Option<u16>) {
        let id = identifier(id.as_bytes());
        let id = if id.is_empty() { "0".into() } else { id };
        match button {
            Some(b) => self.reply(format_args!("\x1b]99;i={id};{b}\x1b\\")),
            None => self.reply(format_args!("\x1b]99;i={id};\x1b\\")),
        }
    }

    /// Notification `id` was closed: if it asked (`report_close`), tells the program.
    /// `untracked` says the platform can't tell when notifications close (macOS).
    pub fn notification_closed(&mut self, id: &str, untracked: bool) {
        let id = identifier(id.as_bytes());
        let id = if id.is_empty() { "0".into() } else { id };
        let tail = if untracked { "untracked" } else { "" };
        self.reply(format_args!("\x1b]99;i={id}:p=close;{tail}\x1b\\"));
    }

    /// Answers [`Event::NotificationsAliveQuery`] with the ids of the program's notifications
    /// still showing.
    pub fn answer_notifications_alive(&mut self, query_id: &str, alive: &[&str]) {
        let query_id = identifier(query_id.as_bytes());
        let ids: Vec<String> = alive.iter().map(|id| identifier(id.as_bytes())).collect();
        self.reply(format_args!(
            "\x1b]99;i={query_id}:p=alive;{}\x1b\\",
            ids.join(",")
        ));
    }
}

fn apply_meta(n: &mut DesktopNotification, meta: &Meta<'_>) {
    n.focus = true;
    if let Some(actions) = meta.get(b'a') {
        for action in actions.split(|&b| b == b',') {
            match action {
                b"focus" => n.focus = true,
                b"-focus" => n.focus = false,
                b"report" => n.report = true,
                b"-report" => n.report = false,
                _ => {}
            }
        }
    }
    if let Some(c) = meta.get(b'c') {
        n.report_close = c == b"1";
    }
    if let Some(u) = meta.get(b'u') {
        n.urgency = match u {
            b"0" => Urgency::Low,
            b"2" => Urgency::Critical,
            _ => Urgency::Normal,
        };
    }
    if let Some(o) = meta.get(b'o') {
        n.occasion = match o {
            b"unfocused" => Occasion::Unfocused,
            b"invisible" => Occasion::Invisible,
            _ => Occasion::Always,
        };
    }
    if let Some(w) = meta.get(b'w') {
        let ms = std::str::from_utf8(w)
            .ok()
            .and_then(|w| w.parse::<i64>().ok());
        n.expires_ms = match ms {
            Some(ms) if ms >= 0 => Some(ms.min(u32::MAX as i64) as u32),
            _ => None,
        };
    }
    if let Some(app) = meta.get(b'f').and_then(word) {
        n.app_name = Some(app);
    }
    if let Some(sound) = meta.get(b's').and_then(word) {
        n.sound = Some(sound);
    }
    if let Some(g) = meta.get(b'g') {
        n.icon_id = Some(identifier(g)).filter(|g| !g.is_empty());
    }
    for (key, list) in [(b't', &mut n.types), (b'n', &mut n.icon_names)] {
        for value in meta.all(key).filter_map(word) {
            if list.len() < MAX_LIST && !list.contains(&value) {
                list.push(value);
            }
        }
    }
}

impl Pending {
    /// The notification being assembled under `id`, or a new one.
    fn take(&mut self, id: &str) -> DesktopNotification {
        match self.0.iter().position(|(k, _)| k == id) {
            Some(i) => self.0.remove(i).map(|(_, n)| n).unwrap_or_default(),
            None => DesktopNotification::default(),
        }
    }

    fn put(&mut self, id: String, n: DesktopNotification) {
        if self.0.len() == MAX_PENDING {
            self.0.pop_front();
        }
        self.0.push_back((id, n));
    }
}
