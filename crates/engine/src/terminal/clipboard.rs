//! OSC 52 clipboard access, under the embedder's policy: writes allowed or dropped; reads
//! allowed (the embedder answers [`Event::ClipboardLoad`] at once), refused, or held for the
//! user to decide ([`Event::ClipboardReadRequest`], answered with
//! [`Terminal::answer_clipboard_read`]).

use super::event::Event;
use super::{Terminal, base64, osc};

/// What a program may do with the clipboard through OSC 52.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClipboardPolicy {
    pub read: ClipboardRead,
    /// Writes reach the embedder as [`Event::ClipboardStore`]; otherwise they are dropped.
    pub write: bool,
}

checkpoint!(ClipboardPolicy { read, write });

/// What happens when a program asks to read the clipboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipboardRead {
    /// [`Event::ClipboardLoad`]: the embedder answers with the clipboard.
    Allow,
    /// [`Event::ClipboardReadRequest`]: the embedder asks the user, then calls
    /// [`Terminal::answer_clipboard_read`].
    Ask,
    /// Ignored.
    Deny,
}

checkpoint_enum!(ClipboardRead { 0 => Allow, 1 => Ask, 2 => Deny });

/// Raw `Terminal`s pass reads and writes to the embedder, which decides.
impl Default for ClipboardPolicy {
    fn default() -> Self {
        ClipboardPolicy {
            read: ClipboardRead::Allow,
            write: true,
        }
    }
}

impl Terminal {
    /// OSC 52 ; selection ; base64 | ?
    pub(super) fn osc_clipboard(&mut self, rest: &[u8]) {
        let (selection, data) = osc::split_once(rest, b';');
        let selection = selection.first().copied().unwrap_or(b'c');
        if data == b"?" {
            match self.clipboard.read {
                ClipboardRead::Allow => self.events.push(Event::ClipboardLoad { selection }),
                ClipboardRead::Ask => {
                    self.clipboard_pending = Some(selection);
                    self.events.push(Event::ClipboardReadRequest { selection });
                }
                ClipboardRead::Deny => {}
            }
        } else if self.clipboard.write
            && let Some(data) = base64::decode(data)
        {
            self.events.push(Event::ClipboardStore { selection, data });
        }
    }

    pub fn clipboard_policy(&self) -> ClipboardPolicy {
        self.clipboard
    }

    /// Changes the policy (a config change). Leaving `Ask` refuses a pending read.
    pub fn set_clipboard_policy(&mut self, policy: ClipboardPolicy) {
        self.clipboard = policy;
        if policy.read != ClipboardRead::Ask {
            self.clipboard_pending = None;
        }
    }

    /// The selection (`b'c'` clipboard, `b'p'` primary, ...) of the read waiting for the
    /// user under [`ClipboardRead::Ask`]; a newer request replaces an older one.
    pub fn pending_clipboard_read(&self) -> Option<u8> {
        self.clipboard_pending
    }

    /// Answers the pending read: `Some(data)` sends the clipboard's contents to the program
    /// (through [`Terminal::take_output`]), `None` refuses. Returns whether a read was pending.
    pub fn answer_clipboard_read(&mut self, data: Option<&[u8]>) -> bool {
        let Some(selection) = self.clipboard_pending.take() else {
            return false;
        };
        if let Some(data) = data {
            let mut reply = Vec::new();
            osc::encode_clipboard_reply(selection, data, &mut reply);
            self.reply_bytes(&reply);
        }
        true
    }
}
