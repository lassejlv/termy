//! OSC 52 reads (`[clipboard] read`): a program asking for the clipboard's contents gets them
//! at once under `"allow"`, and under `"ask"` (the default) only after the user allows it in a
//! prompt that names the tab it came from. The primary selection answers `p`; every other
//! selection reads the clipboard.

use rune::Tx;
use termy_engine::encode_clipboard_reply;

use crate::app::Term;
use crate::layout::PaneId;
use crate::pane::Pane;
use crate::tabs::Confirm;

impl Term {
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

    /// Pane `id` in whichever tab holds it.
    fn any_pane(&mut self, id: PaneId) -> Option<&mut Pane> {
        self.tabs.iter_mut().find_map(|t| t.pane_mut(id))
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
