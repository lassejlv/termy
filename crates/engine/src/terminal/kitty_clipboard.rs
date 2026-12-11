//! kitty's clipboard protocol, OSC 5522 (<https://sw.kovidgoyal.net/kitty/clipboard/>):
//! reading and writing any MIME type, aliases, passwords, multiplexer ids, and paste events
//! (DEC mode 5522, <https://rockorager.dev/misc/bracketed-paste-mime/>). The engine checks and
//! assembles requests and encodes answers; the embedder talks to the system clipboard and
//! asks the user, under the same policy as OSC 52.

use std::time::{Duration, Instant};

use super::event::Event;
use super::{ClipboardRead, Terminal, base64};
use crate::input::{ClipboardLocation, encode_paste_event};

/// Most decoded bytes one write may carry; the spec asks for at least 64 MiB.
const MAX_WRITE: usize = 64 << 20;
/// Largest chunk of data per DATA packet, before encoding.
const CHUNK: usize = 4096;
const MAX_MIMES: usize = 64;
const MAX_MIME: usize = 256;
const MAX_ID: usize = 128;
const MAX_CREDENTIAL: usize = 1024;
/// How long a paste event's password stays good.
const PASTE_TOKEN_LIFETIME: Duration = Duration::from_secs(30);

/// Why a clipboard request failed, as OSC 5522 reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipboardError {
    /// `EPERM`: the user or the system refused.
    Denied,
    /// `ENOSYS`: no such clipboard here (the primary selection on macOS).
    Unavailable,
    /// `EBUSY`: try again later.
    Busy,
    /// `EIO`: the clipboard failed.
    Io,
}

impl ClipboardError {
    fn status(self) -> &'static str {
        match self {
            ClipboardError::Denied => "EPERM",
            ClipboardError::Unavailable => "ENOSYS",
            ClipboardError::Busy => "EBUSY",
            ClipboardError::Io => "EIO",
        }
    }
}

/// A password a program sent with a request, and the name it goes by. The embedder may let
/// the user allow every later request with the same password.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardCredential {
    pub password: String,
    pub name: String,
}

/// A finished OSC 5522 write ([`Terminal::take_clipboard_write`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClipboardWrite {
    pub location: ClipboardLocation,
    /// Each MIME type and its data, in the order they came.
    pub items: Vec<(String, Vec<u8>)>,
    /// MIME types that offer the same data as a written one: (written type, aliases).
    pub aliases: Vec<(String, Vec<String>)>,
    pub credential: Option<ClipboardCredential>,
}

/// An OSC 5522 read waiting for the embedder ([`Terminal::pending_clipboard_mime_read`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardMimeRead {
    pub location: ClipboardLocation,
    /// The MIME types wanted, or `None` for the list of types on the clipboard (answer with
    /// [`Terminal::answer_clipboard_types`], no permission needed).
    pub mimes: Option<Vec<String>>,
    pub credential: Option<ClipboardCredential>,
    /// Ask the user first: the policy says ask, and no paste event password vouches for the
    /// request (the embedder may still skip asking for a credential the user allowed).
    pub ask: bool,
    id: Option<String>,
}

#[derive(Debug, Default)]
pub(super) struct KittyClipboard {
    write: Option<Writing>,
    finished: Option<Box<ClipboardWrite>>,
    read: Option<ClipboardMimeRead>,
    paste_token: Option<(String, ClipboardLocation, Instant)>,
}

#[derive(Debug)]
struct Writing {
    id: Option<String>,
    write: ClipboardWrite,
    /// The base64 of each type, decoded at the end (chunks need not be whole quads).
    encoded: Vec<(String, Vec<u8>)>,
    size: usize,
}

impl Terminal {
    /// OSC 5522 ; metadata ; payload.
    pub(super) fn osc_kitty_clipboard(&mut self, rest: &[u8]) {
        let (meta, payload) = super::osc::split_once(rest, b';');
        let field = |key: &[u8]| {
            meta.split(|&b| b == b':')
                .find_map(|kv| kv.strip_prefix(key)?.strip_prefix(b"="))
        };
        let location = match field(b"loc") {
            Some(b"primary") => ClipboardLocation::Primary,
            _ => ClipboardLocation::Clipboard,
        };
        let id = field(b"id").map(sanitize_id);
        let credential = credential(field(b"pw"), field(b"name"));
        match field(b"type") {
            Some(b"write") => self.start_write(location, id, credential),
            Some(b"wdata") => self.write_data(field(b"mime"), payload),
            Some(b"walias") => self.write_alias(field(b"mime"), payload),
            Some(b"read") => self.start_read(location, id, credential, payload),
            _ => {}
        }
    }

    fn start_write(
        &mut self,
        location: ClipboardLocation,
        id: Option<String>,
        credential: Option<ClipboardCredential>,
    ) {
        self.kitty_clipboard.write = None;
        if !self.clipboard.write {
            return self.clipboard_status("write", id.as_deref(), "EPERM");
        }
        self.kitty_clipboard.write = Some(Writing {
            id,
            write: ClipboardWrite {
                location,
                credential,
                ..ClipboardWrite::default()
            },
            encoded: Vec::new(),
            size: 0,
        });
    }

    fn write_data(&mut self, mime: Option<&[u8]>, payload: &[u8]) {
        let Some(w) = self.kitty_clipboard.write.as_mut() else {
            return;
        };
        let Some(mime) = mime else {
            return if payload.is_empty() {
                self.finish_write()
            } else {
                self.abort_write("EINVAL")
            };
        };
        let Some(mime) = decode_text(mime, MAX_MIME) else {
            return self.abort_write("EINVAL");
        };
        if !payload.iter().all(|&b| is_base64(b)) {
            return self.abort_write("EINVAL");
        }
        w.size += payload.len();
        if w.size > MAX_WRITE / 3 * 4 + 4 {
            return self.abort_write("EFBIG");
        }
        if let Some((last, data)) = w.encoded.last_mut()
            && *last == mime
        {
            data.extend_from_slice(payload);
        } else if w.encoded.len() == MAX_MIMES {
            self.abort_write("EFBIG");
        } else {
            w.encoded.push((mime, payload.to_vec()));
        }
    }

    fn write_alias(&mut self, mime: Option<&[u8]>, payload: &[u8]) {
        let Some(w) = self.kitty_clipboard.write.as_mut() else {
            return;
        };
        let target = mime.and_then(|m| decode_text(m, MAX_MIME));
        let aliases = decode_text(payload, MAX_MIME * MAX_MIMES);
        let (Some(target), Some(aliases)) = (target, aliases) else {
            return self.abort_write("EINVAL");
        };
        if w.write.aliases.len() == MAX_MIMES {
            return self.abort_write("EFBIG");
        }
        let aliases = aliases
            .split_ascii_whitespace()
            .map(str::to_owned)
            .collect();
        w.write.aliases.push((target, aliases));
    }

    fn finish_write(&mut self) {
        let Some(mut w) = self.kitty_clipboard.write.take() else {
            return;
        };
        for (mime, encoded) in std::mem::take(&mut w.encoded) {
            match decode_padded(&encoded) {
                Some(data) => w.write.items.push((mime, data)),
                None => return self.clipboard_status("write", w.id.as_deref(), "EINVAL"),
            }
        }
        self.kitty_clipboard.finished = Some(Box::new(w.write));
        self.events.push(Event::ClipboardWrite);
        self.clipboard_status("write", w.id.as_deref(), "DONE");
    }

    fn abort_write(&mut self, status: &str) {
        if let Some(w) = self.kitty_clipboard.write.take() {
            self.clipboard_status("write", w.id.as_deref(), status);
        }
    }

    /// The last finished OSC 5522 write, after [`Event::ClipboardWrite`]: put its items on the
    /// clipboard (all its types, aliases included).
    pub fn take_clipboard_write(&mut self) -> Option<ClipboardWrite> {
        self.kitty_clipboard.finished.take().map(|w| *w)
    }

    fn start_read(
        &mut self,
        location: ClipboardLocation,
        id: Option<String>,
        credential: Option<ClipboardCredential>,
        payload: &[u8],
    ) {
        let Some(list) = decode_text(payload, MAX_MIME * MAX_MIMES) else {
            return;
        };
        let mimes = (list != ".").then(|| {
            let mimes = list.split_ascii_whitespace().take(MAX_MIMES);
            mimes.map(str::to_owned).collect::<Vec<_>>()
        });
        if mimes.as_ref().is_some_and(Vec::is_empty) {
            return;
        }
        let vouched = credential
            .as_ref()
            .is_some_and(|c| self.take_paste_token(c, location));
        let ask = match self.clipboard.read {
            _ if mimes.is_none() || vouched => false,
            ClipboardRead::Allow => false,
            ClipboardRead::Ask => true,
            ClipboardRead::Deny => return self.clipboard_status("read", id.as_deref(), "EPERM"),
        };
        if let Some(old) = self.kitty_clipboard.read.take() {
            self.clipboard_status("read", old.id.as_deref(), "EBUSY");
        }
        self.kitty_clipboard.read = Some(ClipboardMimeRead {
            location,
            mimes,
            credential,
            ask,
            id,
        });
        self.events.push(Event::ClipboardMimeRead);
    }

    /// The OSC 5522 read waiting for an answer, after [`Event::ClipboardMimeRead`].
    pub fn pending_clipboard_mime_read(&self) -> Option<&ClipboardMimeRead> {
        self.kitty_clipboard.read.as_ref()
    }

    /// Answers a read for the list of types (`mimes` is `None`) with the types on the
    /// clipboard. Returns whether such a read was waiting.
    pub fn answer_clipboard_types(&mut self, types: &[&str]) -> bool {
        match self.kitty_clipboard.read.take() {
            Some(read) if read.mimes.is_none() => {
                let list = types.join(" ");
                self.answer_read(read.id.as_deref(), &[(".", list.as_bytes())]);
                true
            }
            other => {
                self.kitty_clipboard.read = other;
                false
            }
        }
    }

    /// Answers a read for data with the requested types the clipboard has (missing ones are
    /// left out; none at all is an error the program sees as `ENOSYS`). The data goes out
    /// in 4096-byte chunks however large it is: it is the embedder's, not the program's.
    pub fn answer_clipboard_data(&mut self, items: &[(&str, &[u8])]) -> bool {
        match self.kitty_clipboard.read.take() {
            Some(read) if read.mimes.is_some() => {
                if items.is_empty() {
                    self.clipboard_status("read", read.id.as_deref(), "ENOSYS");
                } else {
                    self.answer_read(read.id.as_deref(), items);
                }
                true
            }
            other => {
                self.kitty_clipboard.read = other;
                false
            }
        }
    }

    /// Refuses the waiting read (the user said no, no primary selection, ...).
    pub fn refuse_clipboard_mime_read(&mut self, error: ClipboardError) -> bool {
        let Some(read) = self.kitty_clipboard.read.take() else {
            return false;
        };
        self.clipboard_status("read", read.id.as_deref(), error.status());
        true
    }

    fn answer_read(&mut self, id: Option<&str>, items: &[(&str, &[u8])]) {
        let id = id.map(|id| format!(":id={id}")).unwrap_or_default();
        let mut out = format!("\x1b]5522;type=read:status=OK{id}\x1b\\").into_bytes();
        for (mime, data) in items {
            let mut mime64 = Vec::new();
            base64::encode(mime.as_bytes(), &mut mime64);
            let chunks = data.chunks(CHUNK);
            for chunk in chunks.clone().chain(data.is_empty().then_some(&[][..])) {
                out.extend_from_slice(b"\x1b]5522;type=read:status=DATA:mime=");
                out.extend_from_slice(&mime64);
                out.extend_from_slice(id.as_bytes());
                out.push(b';');
                base64::encode(chunk, &mut out);
                out.extend_from_slice(b"\x1b\\");
            }
        }
        out.extend_from_slice(format!("\x1b]5522;type=read:status=DONE{id}\x1b\\").as_bytes());
        self.reply_host_bytes(&out);
    }

    fn clipboard_status(&mut self, kind: &str, id: Option<&str>, status: &str) {
        let id = id.map(|id| format!(":id={id}")).unwrap_or_default();
        self.reply(format_args!(
            "\x1b]5522;type={kind}:status={status}{id}\x1b\\"
        ));
    }

    /// The user pasted while the program has DEC mode 5522 on: instead of the text (never
    /// both), the program gets the list of types on `location` and a single-use password it
    /// can read them with, without a prompt, for 30 seconds. Returns false when the mode is
    /// off: paste as usual then.
    pub fn paste_event(&mut self, location: ClipboardLocation, types: &[&str]) -> bool {
        if !self.modes.paste_events {
            return false;
        }
        let token = one_time_password();
        let mut out = Vec::new();
        encode_paste_event(location, types, &token, &mut out);
        self.kitty_clipboard.paste_token = Some((token, location, Instant::now()));
        self.reply_host_bytes(&out);
        true
    }

    /// Whether `credential` is the current paste event's password for `location`; a match
    /// uses it up.
    fn take_paste_token(
        &mut self,
        credential: &ClipboardCredential,
        location: ClipboardLocation,
    ) -> bool {
        let ok = matches!(&self.kitty_clipboard.paste_token, Some((token, at, issued))
            if *token == credential.password && *at == location
                && issued.elapsed() < PASTE_TOKEN_LIFETIME);
        if ok {
            self.kitty_clipboard.paste_token = None;
        }
        ok
    }
}

/// A password and a name, both base64 UTF-8; a password without a name counts as none.
fn credential(pw: Option<&[u8]>, name: Option<&[u8]>) -> Option<ClipboardCredential> {
    Some(ClipboardCredential {
        password: decode_text(pw?, MAX_CREDENTIAL)?,
        name: decode_text(name?, MAX_CREDENTIAL)?,
    })
}

fn is_base64(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"+/=".contains(&b)
}

/// Strict base64: the standard alphabet, padded to whole quads.
fn decode_padded(encoded: &[u8]) -> Option<Vec<u8>> {
    let padding = encoded.iter().rev().take_while(|&&b| b == b'=').count();
    let body_ok = encoded[..encoded.len() - padding]
        .iter()
        .all(|&b| b != b'=');
    (encoded.len().is_multiple_of(4) && padding <= 2 && body_ok)
        .then(|| base64::decode(encoded))
        .flatten()
}

/// Strict base64 of UTF-8 text without control characters (whitespace allowed for lists).
fn decode_text(encoded: &[u8], max: usize) -> Option<String> {
    if encoded.len() > max / 3 * 4 + 4 {
        return None;
    }
    let text = String::from_utf8(decode_padded(encoded)?).ok()?;
    let ok = |c: char| !c.is_control() || c.is_ascii_whitespace();
    text.chars().all(ok).then_some(text)
}

/// An id reduced to `[a-zA-Z0-9-_+.]`, as the spec requires before sending it back.
fn sanitize_id(id: &[u8]) -> String {
    let ok = |b: &&u8| b.is_ascii_alphanumeric() || b"-_+.".contains(b);
    id.iter()
        .filter(ok)
        .take(MAX_ID)
        .map(|&b| b as char)
        .collect()
}

/// 128 random bits from the OS-seeded keys std's `RandomState` draws, as hex.
fn one_time_password() -> String {
    use std::hash::{BuildHasher, Hasher};
    let half = || {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(Instant::now().elapsed().as_nanos());
        h.finish()
    };
    format!("{:016x}{:016x}", half(), half())
}

crate::snapshot::record!(ClipboardWrite { location, items, aliases } default { credential }, |v| v.items.is_empty() && v.aliases.len() <= MAX_MIMES);
crate::snapshot::record!(
    Writing {
        id,
        write,
        encoded,
        size
    },
    |v| v.encoded.len() <= MAX_MIMES
        && v.id
            .as_ref()
            .is_none_or(|id| id.len() <= MAX_ID && sanitize_id(id.as_bytes()) == *id)
        && v.encoded
            .iter()
            .all(|(mime, data)| mime.len() <= MAX_MIME && data.iter().copied().all(is_base64))
        && v.size <= MAX_WRITE / 3 * 4 + 4
        && v.size == v.encoded.iter().map(|(_, b)| b.len()).sum::<usize>()
);
crate::snapshot::record!(KittyClipboard { write } default { finished, read, paste_token });
