//! iTerm2's OSC 1337 commands, except inline images (`File=`, in graphics.rs): marks,
//! scrollback clearing, the directory and host, user variables, cell size reports, cursor
//! shape, attention requests, badges, clipboard copies, rich notifications and colors.
//! Commands that move or raise the window become [`Event::WindowOp`]; those that would let a
//! program reach files, the network or iTerm2's own UI are not supported (docs/PROTOCOLS.md).

use super::event::Event;
use super::osc::{number, plain_text, split_once};
use super::{CursorShape, Rgb, Terminal, WindowOp, base64};
use crate::grid::ShellMarks;

/// Most user variables kept; setting another drops the oldest.
const MAX_USER_VARS: usize = 64;
const MAX_VAR_NAME: usize = 128;
const MAX_VAR_VALUE: usize = 4096;
const MAX_BADGE: usize = 1024;
const MAX_HOST: usize = 512;
const MAX_PATH: usize = 4096;
const MAX_NOTIFICATION: usize = 4096;

/// What OSC 1337 RequestAttention asks for: on macOS, bouncing the Dock icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attention {
    /// `once` (and `fireworks`): one bounce, an informational request.
    Once,
    /// `yes`: until the user comes back, a critical request.
    Continuous,
    /// `no`: cancel an earlier request.
    Stop,
}

/// User variables (`SetUserVar`), oldest first.
#[derive(Clone, Debug, Default)]
pub(super) struct UserVars(Vec<(String, String)>);

impl crate::snapshot::Wire for UserVars {
    fn encode(&self, w: &mut crate::snapshot::Writer) {
        w.put(&self.0);
    }
    fn decode(r: &mut crate::snapshot::Reader<'_>) -> crate::snapshot::Result<Self> {
        let vars = Self(r.get()?);
        crate::snapshot::check(vars.0.len() <= MAX_USER_VARS)?;
        Ok(vars)
    }
}

impl Terminal {
    /// OSC 1337 ; command [= value]. `st` terminates replies.
    pub(super) fn osc_iterm(&mut self, rest: &[u8], st: &str) {
        let (command, value) = split_once(rest, b'=');
        match command {
            b"SetMark" => {
                let y = self.cursor.y;
                self.grid.row_mut(y).add_marks(ShellMarks::BOOKMARK, None);
                self.mark_row(y);
            }
            b"ClearScrollback" => self.erase_display(3, false),
            b"CurrentDir" => {
                if let Some(dir) = plain_text(value, MAX_PATH).filter(|d| !d.is_empty()) {
                    self.events.push(Event::Cwd(dir));
                }
            }
            b"RemoteHost" => {
                if let Some(host) = plain_text(value, MAX_HOST) {
                    self.events.push(Event::RemoteHost(host));
                }
            }
            b"SetUserVar" => self.set_user_var(value),
            b"ReportVariable" => self.report_variable(value, st),
            b"ReportCellSize" => {
                let (w, h) = self.cell_pixels;
                if w > 0 && h > 0 {
                    self.reply(format_args!("\x1b]1337;ReportCellSize={h}.0;{w}.0;1.0{st}"));
                }
            }
            b"CursorShape" => {
                self.cursor_shape = match value {
                    b"0" => CursorShape::Block,
                    b"1" => CursorShape::Bar,
                    b"2" => CursorShape::Underline,
                    _ => return,
                };
            }
            b"RequestAttention" => {
                let attention = match value {
                    b"yes" => Attention::Continuous,
                    b"once" | b"fireworks" => Attention::Once,
                    b"no" => Attention::Stop,
                    _ => return,
                };
                self.events.push(Event::Attention(attention));
            }
            b"StealFocus" => self.events.push(Event::WindowOp(WindowOp::Raise)),
            b"SetBadgeFormat" => {
                let badge = base64::decode(value)
                    .and_then(|b| String::from_utf8(b).ok())
                    .filter(|b| b.len() <= MAX_BADGE)
                    .filter(|b| !b.chars().any(|c| c.is_control() && c != '\n'));
                if let Some(badge) = badge
                    && badge != self.badge
                {
                    self.badge = badge.clone();
                    self.events.push(Event::Badge(badge));
                }
            }
            b"Copy" => {
                let data = split_once(value, b':').1;
                if self.clipboard_policy().write
                    && let Some(data) = base64::decode(data)
                {
                    self.events.push(Event::ClipboardStore {
                        selection: b'c',
                        data,
                    });
                }
            }
            b"Notification" => self.iterm_notification(value),
            b"SetColors" => self.iterm_set_colors(value),
            b"File" | b"MultipartFile" | b"FilePart" | b"FileEnd" => {
                self.iterm_file(command, value)
            }
            _ => {}
        }
    }

    /// iTerm2's tab color, one channel at a time: `OSC 6 ; 1 ; bg ; red|green|blue ;
    /// brightness ; N ST` (0-255, the others from the current color or black), and
    /// `OSC 6 ; 1 ; bg ; * ; default ST` for none.
    pub(super) fn osc_tab_color(&mut self, rest: &[u8]) {
        let mut parts = rest.split(|&b| b == b';');
        let (channel, what, value) = (parts.next(), parts.next(), parts.next());
        let color = match (channel, what, value.and_then(number)) {
            (Some(b"*"), Some(b"default"), _) => None,
            (Some(channel), Some(b"brightness"), Some(v)) => {
                let (mut c, v) = (self.tab_color.unwrap_or_default(), v.min(255) as u8);
                match channel {
                    b"red" => c.r = v,
                    b"green" => c.g = v,
                    b"blue" => c.b = v,
                    _ => return,
                }
                Some(c)
            }
            _ => return,
        };
        if color != self.tab_color {
            self.tab_color = color;
            self.events.push(Event::TabColor(color));
        }
    }

    /// The tab color the program set (iTerm2's OSC 6), for the tab or the title bar.
    pub fn tab_color(&self) -> Option<Rgb> {
        self.tab_color
    }

    /// The badge OSC 1337 SetBadgeFormat set: text to draw large and faint over the terminal
    /// (iTerm2 expands `\(user.name)` references to user variables in it; the embedder may).
    pub fn badge(&self) -> &str {
        &self.badge
    }

    /// The value of user variable `name` (OSC 1337 SetUserVar; without the `user.` prefix).
    pub fn user_var(&self, name: &str) -> Option<&str> {
        let vars = &self.user_vars.0;
        vars.iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    /// Every user variable, oldest first.
    pub fn user_vars(&self) -> impl Iterator<Item = (&str, &str)> {
        self.user_vars
            .0
            .iter()
            .map(|(n, v)| (n.as_str(), v.as_str()))
    }

    /// `SetUserVar=name=base64`.
    fn set_user_var(&mut self, value: &[u8]) {
        let (name, encoded) = split_once(value, b'=');
        let name_ok = |b: &u8| b.is_ascii_alphanumeric() || b"_.-".contains(b);
        if name.is_empty() || name.len() > MAX_VAR_NAME || !name.iter().all(name_ok) {
            return;
        }
        let Some(value) = base64::decode(encoded)
            .and_then(|v| String::from_utf8(v).ok())
            .filter(|v| v.len() <= MAX_VAR_VALUE && !v.chars().any(char::is_control))
        else {
            return;
        };
        let name = String::from_utf8_lossy(name).into_owned();
        let vars = &mut self.user_vars.0;
        vars.retain(|(n, _)| *n != name);
        if vars.len() == MAX_USER_VARS {
            vars.remove(0);
        }
        vars.push((name.clone(), value));
        self.events.push(Event::UserVar { name });
    }

    /// `ReportVariable=base64 name`: answers `user.*` variables (the program's own), base64
    /// encoded; anything else, iTerm2's session variables included, gets an empty answer.
    fn report_variable(&mut self, value: &[u8], st: &str) {
        let name = base64::decode(value).and_then(|n| String::from_utf8(n).ok());
        let found = name
            .as_deref()
            .and_then(|n| n.strip_prefix("user."))
            .and_then(|n| self.user_var(n))
            .unwrap_or_default();
        let mut reply = b"\x1b]1337;ReportVariable=".to_vec();
        base64::encode(found.as_bytes(), &mut reply);
        reply.extend_from_slice(st.as_bytes());
        self.reply_bytes(&reply);
    }

    /// `Notification=title=b64;subtitle=b64;message=b64` (all optional). The subtitle leads
    /// the body; `image`, a path on the host, is not used.
    fn iterm_notification(&mut self, value: &[u8]) {
        let (mut title, mut subtitle, mut message) = (String::new(), String::new(), String::new());
        for pair in value.split(|&b| b == b';') {
            let (key, encoded) = split_once(pair, b'=');
            let target = match key {
                b"title" => &mut title,
                b"subtitle" => &mut subtitle,
                b"message" => &mut message,
                _ => continue,
            };
            let Some(text) = base64::decode(encoded).and_then(|t| plain_text(&t, MAX_NOTIFICATION))
            else {
                return;
            };
            *target = text;
        }
        let body = match (subtitle.is_empty(), message.is_empty()) {
            (true, _) => message,
            (false, true) => subtitle,
            (false, false) => format!("{subtitle}\n{message}"),
        };
        if !title.is_empty() || !body.is_empty() {
            self.events.push(Event::Notification { title, body });
        }
    }
}
