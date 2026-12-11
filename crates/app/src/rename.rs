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
        for tab in &mut self.tabs {
            let Some(field) = tab.rename.take() else {
                continue;
            };
            if keep {
                let name = field.text.split_whitespace().collect::<Vec<_>>().join(" ");
                tab.name = (!name.is_empty()).then(|| name.chars().take(MAX_CHARS).collect());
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
pub fn field(edit: &TextEdit, index: usize, style: TextStyle, ink: Color) -> El {
    text_input(edit, style)
        .key(FIELD)
        .label_static("Tab name")
        .single_line()
        .caret(ink, ink.alpha(0.25))
        .on_edit_opt(move |s: &mut Term| s.tabs.get_mut(index)?.rename.as_mut())
        .on_focus_lost(|s: &mut Term, tx: &mut Tx| {
            s.end_rename(true);
            s.update_title(tx);
        })
        .grow(1.0)
        .min_w(0.0)
}
