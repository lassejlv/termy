//! Questions and alerts as the platform's own dialogs, never drawn in the window: an `NSAlert`
//! sheet on the window on macOS (Rune's `MessageDialog::show_sheet`), a GTK message dialog on
//! Linux (GTK 3 loaded at run time on a thread of its own, else zenity or kdialog), a task
//! dialog on Windows; the last two on a thread so the window keeps drawing. The answer comes
//! back to the window's state through its `AppHandle`. Headless (scenes, tests) the question
//! waits in `Extras::asking` for [`Term::answer_asked`].

#[cfg(all(unix, not(target_os = "macos")))]
mod gtk;

use rune::{MessageButton, MessageDialog, MessageKind, Tx};

use crate::app::Term;
use crate::tabs::{Closing, Confirm};

/// What runs with the answer: the clicked button's index, `None` when dismissed.
pub type Then = fn(&mut Term, Option<usize>, &mut Tx);

/// A question waiting for its answer (headless: tests answer it).
#[cfg_attr(not(test), allow(dead_code))]
pub struct Asked {
    pub message: String,
    pub detail: String,
    pub buttons: Vec<String>,
    then: Then,
}

impl Term {
    /// Asks `dialog`; `then` gets the answer. `unsupported` is the answer where no native
    /// dialog can show (no window system, no GTK, zenity or kdialog).
    pub fn ask(&mut self, dialog: MessageDialog, unsupported: Option<usize>, then: Then) {
        let (window, handle) = match (&self.window, &self.handle) {
            (Some(w), Some(h)) if !rune::is_headless() => (w.clone(), h.clone()),
            _ => {
                self.extras.asking = Some(Asked {
                    message: dialog.message_text().to_owned(),
                    detail: dialog.detail_text().unwrap_or_default().to_owned(),
                    buttons: dialog
                        .effective_buttons()
                        .iter()
                        .map(|b| b.label().to_owned())
                        .collect(),
                    then,
                });
                return;
            }
        };
        let reply = handle.clone();
        let sheet = dialog.show_sheet(&window, move |result| {
            reply.update(move |s: &mut Term, tx: &mut Tx| then(s, result.clicked(), tx));
        });
        if sheet {
            return;
        }
        let spawned = std::thread::Builder::new()
            .name("termy-dialog".into())
            .spawn(move || {
                let answer = show(&dialog, unsupported);
                handle.update(move |s: &mut Term, tx: &mut Tx| then(s, answer, tx));
            });
        if let Err(err) = spawned {
            eprintln!("termy: no dialog: {err}");
        }
    }

    /// Answers the question waiting headless, as a click on button `choice` would.
    #[cfg(test)]
    pub fn answer_asked(&mut self, choice: Option<usize>, tx: &mut Tx) {
        if let Some(asked) = self.extras.asking.take() {
            (asked.then)(self, choice, tx);
        }
    }

    /// A close or clipboard read to confirm (`Term::confirm`) gets its dialog once.
    pub fn present_confirm(&mut self) {
        let Some(confirm) = &self.confirm else {
            return;
        };
        if self.extras.confirm_shown.is_some() {
            return;
        }
        self.extras.confirm_shown = Some(confirm.clone());
        let (dialog, unsupported) = match confirm {
            Confirm::Close(closing, program) => {
                let what = match closing {
                    Closing::Pane(_) => "Close this pane?",
                    Closing::Tab(_) => "Close this tab?",
                    Closing::Window => "Close this window?",
                };
                let why = match program {
                    Some(program) => format!("{program} is still running. Closing ends it."),
                    None if self.client.is_some() && matches!(closing, Closing::Window) => {
                        "The session will keep running.".to_owned()
                    }
                    None if self.client.is_some() => {
                        "Closing ends this tab's shell and any running programs.".to_owned()
                    }
                    None if self.tabs.len() > 1 && matches!(closing, Closing::Window) => {
                        format!("Its {} tabs close with it.", self.tabs.len())
                    }
                    None => "Its shell closes with it.".to_owned(),
                };
                let dialog = MessageDialog::warning(what)
                    .detail(why)
                    .button(MessageButton::cancel("Cancel"))
                    .button(MessageButton::destructive("Close"));
                (dialog, Some(0))
            }
            Confirm::ClipboardRead(id, _) => {
                let dialog = MessageDialog::new("Allow reading the clipboard?")
                    .kind(MessageKind::Warning)
                    .detail(format!(
                        "A program in {} wants to read what you copied.",
                        self.where_pane(*id)
                    ))
                    .button(MessageButton::cancel("Deny"))
                    .button(MessageButton::default_action("Allow"));
                (dialog, Some(0))
            }
        };
        self.ask(dialog, unsupported, |s, choice, tx| {
            if s.extras.confirm_shown.take() == s.confirm {
                s.answer(choice == Some(1), tx);
            }
        });
    }
}

impl Term {
    /// The config file changed and no longer parses: an alert that says where, with a button
    /// that opens the file. The window keeps the settings it had.
    pub fn config_unreadable(&mut self, problem: String) {
        let dialog = MessageDialog::error("The config file has an error")
            .detail(format!(
                "{problem}\n\nTermy keeps using the settings it had."
            ))
            .button(MessageButton::new("Open config"))
            .button(MessageButton::default_action("OK"));
        self.ask(dialog, None, |s, choice, tx| {
            if choice == Some(0) {
                s.open_config(tx);
            }
        });
    }
}

/// Shows `dialog` and waits for the answer: GTK, else Rune's dialog (NSAlert, zenity,
/// kdialog, a task dialog), else `unsupported`. Blocks: off the UI thread once windows are up.
pub fn show(dialog: &MessageDialog, unsupported: Option<usize>) -> Option<usize> {
    #[cfg(all(unix, not(target_os = "macos")))]
    if let Some(answer) = gtk::show(dialog) {
        return answer;
    }
    match dialog.try_show() {
        rune::MessageResult::Clicked(i) => Some(i),
        rune::MessageResult::Dismissed => None,
        rune::MessageResult::Unsupported => unsupported,
    }
}
