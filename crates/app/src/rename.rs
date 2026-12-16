//! Naming a tab in its place in the tab row (`rename_tab`, or a double click on the tab): its
//! title turns into a field holding the title, all selected. Enter, or the field losing the
//! keyboard, keeps the name; Escape drops the edit. An empty name gives the tab back its
//! automatic title.

use rune::{Color, El, Key, KeyEvent, TextEdit, TextStyle, Tx, text_input};

use crate::app::Term;

/// The field's key, for `Tx::focused`.
pub const FIELD: &str = "tab-name";

/// Most characters a name keeps.
const MAX_CHARS: usize = 96;

impl Term {
    /// Starts naming tab `index`, showing it.
    pub fn begin_rename(&mut self, index: usize) {
        if self.input_paused() {
            return;
        }
        self.end_rename(true);
        self.select_tab(index);
        let tab = &mut self.tabs[index];
        let mut field = TextEdit::new(crate::title::tab(tab, &self.config.tabs));
        field.anchor = 0;
        field.focus = field.text.len();
        field.focused = true;
        tab.rename = Some(field);
    }

    /// Ends the naming under way, keeping the name typed when `keep`.
    pub fn end_rename(&mut self, keep: bool) {
        if self.remote.is_some() && self.tabs.iter().any(|tab| tab.rename.is_some()) {
            self.cancel_remote_paste();
        }
        if let Some((tab, field)) = self
            .tabs
            .iter_mut()
            .find_map(|t| t.rename.take().map(|field| (t, field)))
            && keep
        {
            let name = field.text.split_whitespace().collect::<Vec<_>>().join(" ");
            let mut name: String = name.chars().take(MAX_CHARS).collect();
            if self.client.is_some() {
                while name.len() > 256 {
                    name.pop();
                }
                let id = tab.id;
                self.request_tab(termy_server::TabAction::Rename(id, name));
            } else {
                tab.name = (!name.is_empty()).then_some(name);
            }
        }
    }

    /// A key the field didn't take while it has the keyboard: Enter keeps the name, Escape
    /// drops it. Returns whether it was one of them.
    pub fn rename_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        match ev.key {
            Key::Enter => self.end_rename(true),
            Key::Escape => self.end_rename(false),
            _ => return false,
        }
        self.update_title(tx);
        true
    }
}

/// The field in place of tab `index`'s title.
pub fn field(edit: &TextEdit, id: u32, style: TextStyle, ink: Color) -> El {
    text_input(edit, style)
        .key(FIELD)
        .single_line()
        .caret(ink, ink.alpha(0.25))
        .on_edit_opt(move |s: &mut Term| s.tabs.iter_mut().find(|t| t.id == id)?.rename.as_mut())
        .on_focus_lost(|s: &mut Term, tx: &mut Tx| {
            s.end_rename(true);
            s.update_title(tx);
        })
        .grow(1.0)
        .min_w(0.0)
}
