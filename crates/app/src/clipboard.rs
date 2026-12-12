//! OSC 52 reads (`[clipboard] read`): a program asking for the clipboard's contents gets them
//! at once under `"allow"`, and under `"ask"` (the default) only after the user allows it in a
//! prompt that names the tab it came from. The primary selection answers `p`; every other
//! selection reads the clipboard.

use rune::{ClipboardOffer, Tx};
use termy_engine::{
    ClipboardError, ClipboardLocation, ClipboardMimeRead, ClipboardWrite, encode_clipboard_reply,
};

use crate::app::Term;
use crate::layout::PaneId;
use crate::tabs::Confirm;

const TEXT: &str = "text/plain";
const LIMIT: usize = 64 << 20;

fn advertised_types(formats: &[String]) -> Vec<&str> {
    let mut types = Vec::with_capacity(formats.len());
    for format in formats {
        let mime = if rune::clipboard::is_plain_text_mime(format) {
            TEXT
        } else {
            format.as_str()
        };
        if !types.contains(&mime) {
            types.push(mime);
        }
    }
    types
}

pub fn write_mime(write: ClipboardWrite, tx: &mut Tx) {
    let mut offer = ClipboardOffer::new();
    let mut budget = LIMIT;
    for (mime, bytes) in write.items {
        for (_, aliases) in write.aliases.iter().filter(|(name, _)| name == &mime) {
            for alias in aliases {
                if bytes.len() <= budget {
                    budget -= bytes.len();
                    offer = offer.mime(alias, bytes.clone());
                }
            }
        }
        if mime == TEXT
            && let Ok(text) = std::str::from_utf8(&bytes)
        {
            offer = offer.text(text);
        } else {
            offer = offer.mime(mime, bytes);
        }
    }
    match write.location {
        ClipboardLocation::Primary => {
            if let Some(text) = offer.resolve_text() {
                tx.offer_primary_selection(move |_: &Term| text.clone());
            }
        }
        ClipboardLocation::Clipboard if !offer.is_empty() => tx.copy_formats(offer),
        _ => {}
    }
}

struct Read {
    pane: PaneId,
    request: ClipboardMimeRead,
    at: usize,
    budget: usize,
    items: Vec<(String, Vec<u8>)>,
}

impl Read {
    fn next(mut self, s: &mut Term, tx: &mut Tx) {
        let Some(pane) = s.any_pane(self.pane) else {
            return;
        };
        let next = self
            .request
            .mimes
            .as_ref()
            .and_then(|names| names.get(self.at))
            .cloned();
        let current = pane.backend.with_terminal(|t| {
            if t.pending_clipboard_mime_read() != Some(&self.request) {
                return false;
            }
            if next.is_none() {
                let data: Vec<_> = self
                    .items
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.as_slice()))
                    .collect();
                t.answer_clipboard_data(&data);
            }
            true
        });
        let Some(mime) = next.filter(|_| current == Some(true)) else {
            return;
        };
        let primary = self.request.location == ClipboardLocation::Primary;
        let name = mime.clone();
        let receive = move |s: &mut Term, bytes: Option<Vec<u8>>, tx: &mut Tx| {
            if let Some(bytes) = bytes.filter(|v| v.len() <= self.budget) {
                self.budget -= bytes.len();
                self.items.push((name, bytes));
            }
            self.at += 1;
            self.next(s, tx);
        };
        if primary {
            tx.read_primary_selection_format(mime, receive);
        } else {
            tx.read_clipboard_format(mime, receive);
        }
    }
}

impl Term {
    pub fn read_mime(&mut self, id: PaneId, request: ClipboardMimeRead, tx: &mut Tx) {
        if request.mimes.is_none() {
            let primary = request.location == ClipboardLocation::Primary;
            let answer = move |s: &mut Term, formats: Vec<String>, _: &mut Tx| {
                let types = advertised_types(&formats);
                if let Some(pane) = s.any_pane(id) {
                    pane.backend.with_terminal(|t| {
                        if t.pending_clipboard_mime_read() == Some(&request) {
                            t.answer_clipboard_types(&types);
                        }
                    });
                }
            };
            if primary {
                answer(self, vec![TEXT.into()], tx);
            } else {
                tx.clipboard_formats(answer);
            }
        } else if request.ask && self.confirm.is_none() {
            self.confirm = Some(Confirm::MimeRead(id, Box::new(request)));
        } else {
            let allowed = !request.ask;
            self.answer_mime(id, request, allowed, tx);
        }
    }

    pub fn answer_mime(&mut self, id: PaneId, request: ClipboardMimeRead, yes: bool, tx: &mut Tx) {
        if yes {
            Read {
                pane: id,
                request,
                at: 0,
                budget: LIMIT,
                items: Vec::new(),
            }
            .next(self, tx);
        } else if let Some(pane) = self.any_pane(id) {
            pane.backend.with_terminal(|t| {
                if t.pending_clipboard_mime_read() == Some(&request) {
                    t.refuse_clipboard_mime_read(ClipboardError::Denied);
                }
            });
        }
    }

    pub fn paste_event(&mut self, location: ClipboardLocation, tx: &mut Tx) -> bool {
        let pane = self.pane();
        if !pane.modes.paste_events || pane.search.is_some() || self.tab().rename.is_some() {
            return false;
        }
        let id = pane.id;
        let send = move |s: &mut Term, formats: Vec<String>, _: &mut Tx| {
            let types = advertised_types(&formats);
            if let Some(pane) = s.any_pane(id) {
                pane.backend.with_terminal(|t| {
                    t.paste_event(location, &types);
                });
            }
        };
        match location {
            ClipboardLocation::Clipboard => tx.clipboard_formats(send),
            ClipboardLocation::Primary => send(self, vec![TEXT.into()], tx),
        }
        true
    }

    /// Pane `id` asked to read clipboard `selection`: answered now, or once the user says (`ask`).
    /// A request while another question is on screen is refused.
    pub fn clipboard_read(&mut self, id: PaneId, selection: u8, ask: bool, tx: &mut Tx) {
        if !ask {
            return read(selection, tx, move |s, data| {
                if let Some(pane) = s.any_pane(id) {
                    let mut reply = Vec::new();
                    encode_clipboard_reply(selection, data.as_bytes(), &mut reply);
                    pane.backend.write(&reply);
                }
            });
        }
        if self.confirm.is_none() {
            self.confirm = Some(Confirm::ClipboardRead(id, selection));
        } else if let Some(pane) = self.any_pane(id) {
            pane.backend
                .with_terminal(|t| t.answer_clipboard_read(None));
        }
    }

    /// The user's answer to pane `id`'s read: the clipboard's contents, or a refusal.
    pub fn answer_clipboard_read(&mut self, id: PaneId, selection: u8, yes: bool, tx: &mut Tx) {
        if !yes {
            if let Some(pane) = self.any_pane(id) {
                pane.backend
                    .with_terminal(|t| t.answer_clipboard_read(None));
            }
            return;
        }
        read(selection, tx, move |s, data| {
            if let Some(pane) = s.any_pane(id) {
                pane.backend
                    .with_terminal(|t| t.answer_clipboard_read(Some(data.as_bytes())));
            }
        });
    }

    /// Where pane `id` is, for a prompt: its tab by number. A program sets tab titles, so a
    /// prompt never trusts them.
    pub fn where_pane(&self, id: PaneId) -> String {
        match self.tabs.iter().position(|t| t.pane(id).is_some()) {
            _ if self.tabs.len() == 1 => "this window".to_owned(),
            Some(index) => format!("tab {}", index + 1),
            None => "a closed tab".to_owned(),
        }
    }
}

/// Reads clipboard `selection` (`p`: the primary selection) and hands its text to `then`.
fn read(selection: u8, tx: &mut Tx, then: impl FnOnce(&mut Term, String) + 'static) {
    if selection == b'p' {
        tx.read_primary_selection(move |s: &mut Term, text, _| then(s, text.unwrap_or_default()));
    } else {
        tx.read_clipboard(move |s: &mut Term, content, _| then(s, content.text().to_owned()));
    }
}

#[cfg(test)]
mod tests {
    use super::advertised_types;

    #[test]
    fn x11_text_targets_share_one_mime_type_without_losing_other_formats() {
        let formats = [
            "image/png",
            "UTF8_STRING",
            "TEXT",
            "STRING",
            "text/plain;charset=utf-8",
            "text/plain",
            "application/x-termy",
            "image/png",
            "text/plain;charset=utf-16",
        ]
        .map(str::to_owned);
        assert_eq!(
            advertised_types(&formats),
            [
                "image/png",
                "text/plain",
                "application/x-termy",
                "text/plain;charset=utf-16",
            ]
        );
    }
}
