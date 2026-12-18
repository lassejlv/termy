//! System notifications for programs that want the person while they look elsewhere: OSC 9
//! and OSC 777 notifications, kitty's OSC 99 desktop notifications (as their occasion says,
//! with their buttons) and OSC 7501 programs that turn blocked or failed. A click brings the
//! window forward on the program's tab and pane and, for OSC 99, tells the program.
//! Notification Center on macOS (only from an app bundle), toasts on Windows, the desktop's
//! notification server on Linux; where none can post, the window's attention request is all.

use std::sync::{Mutex, Once};

use rune::{AppHandle, Tx};
use rune_notify::{Click, Notification};
use termy_engine::{DesktopNotification, Occasion, StatusState, Terminal};

use crate::app::Term;
use crate::layout::PaneId;

/// Each open window's key and a way to reach it from the click handler's thread.
static WINDOWS: Mutex<Vec<(String, AppHandle<Term>)>> = Mutex::new(Vec::new());

/// A notification to post.
#[derive(Debug, Default, PartialEq)]
pub struct Note {
    pub title: String,
    pub body: String,
    /// The OSC 99 notification's own id, for its activation report and replacement.
    pub osc99: Option<String>,
    pub buttons: Vec<String>,
    pub sound: bool,
}

impl Note {
    /// An OSC 9 or OSC 777 notification: its title, or its body alone.
    pub fn message(title: String, body: String) -> Note {
        let (title, body) = if title.is_empty() {
            (body, String::new())
        } else {
            (title, body)
        };
        Note {
            title,
            body,
            sound: true,
            ..Note::default()
        }
    }
}

/// Window `key` can be reached through `handle` when one of its notifications is clicked.
pub fn register(key: &str, handle: AppHandle<Term>) {
    static CLICKS: Once = Once::new();
    CLICKS.call_once(|| rune_notify::on_click(clicked));
    let mut windows = WINDOWS.lock().unwrap_or_else(|e| e.into_inner());
    windows.retain(|(k, _)| k != key);
    windows.push((key.to_owned(), handle));
}

/// The open windows that can be reached, by key.
pub fn windows() -> Vec<(String, AppHandle<Term>)> {
    WINDOWS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub fn unregister(key: &str) {
    WINDOWS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|(k, _)| k != key);
}

fn clicked(click: Click) {
    if click.get("update").is_some() {
        return crate::updates::clicked(&click);
    }
    let (Some(window), Some(pane)) = (click.get("window"), click.get("pane")) else {
        return;
    };
    let Ok(pane) = pane.parse::<PaneId>() else {
        return;
    };
    let osc99 = click.get("osc99").map(str::to_owned);
    let button = click.action().and_then(|a| a.parse::<u16>().ok());
    let key = window.to_owned();
    let windows = WINDOWS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, handle)) = windows.iter().find(|(k, _)| *k == key) {
        handle.update(move |s: &mut Term, tx: &mut Tx| {
            s.notification_clicked(&key, pane, osc99.as_deref(), button, tx);
        });
    }
}

/// An OSC 99 notification as posted: its title (or body alone), buttons and sound.
pub fn from_osc99(n: &DesktopNotification) -> Note {
    let (title, body) = match (n.title.is_empty(), n.body.is_empty()) {
        (true, _) => (n.body.clone(), String::new()),
        _ => (n.title.clone(), n.body.clone()),
    };
    Note {
        title,
        body,
        osc99: n.id.clone(),
        buttons: n.buttons.clone(),
        sound: n.sound.as_deref() != Some("silent"),
    }
}

/// The OSC 7501 record that needs the person, as a notification: what program, and why.
pub fn from_status(t: &Terminal) -> Option<Note> {
    let status = t.program_status();
    let record = status
        .records()
        .iter()
        .find(|r| matches!(r.state(), StatusState::Blocked | StatusState::Error))?;
    let app = status.app(record).unwrap_or("A program");
    let what = match record.state() {
        StatusState::Error => "failed",
        _ => "needs you",
    };
    let title = match record.title() {
        Some(title) => format!("{app}: {title}"),
        None => format!("{app} {what}"),
    };
    Some(Note {
        title,
        body: record.msg().unwrap_or_default().to_owned(),
        sound: true,
        ..Note::default()
    })
}

impl Term {
    /// Posts `note` from pane `pane` while the window is in the background (or, `always`,
    /// whatever its focus).
    pub fn system_notify(&mut self, pane: PaneId, note: Note, always: bool) {
        if (self.focused && !always) || rune::is_headless() {
            return;
        }
        let Some(key) = self.extras.key.clone() else {
            return;
        };
        let tag = note.osc99.clone().unwrap_or_else(|| {
            self.extras.notes += 1;
            self.extras.notes.to_string()
        });
        let mut n = Notification::new(format!("{key}/{pane}/{tag}"), note.title)
            .body(note.body)
            .info("window", key)
            .info("pane", pane.to_string())
            .sound(note.sound);
        if let Some(id) = note.osc99 {
            n = n.info("osc99", id);
        }
        for (i, label) in note.buttons.into_iter().enumerate() {
            n = n.action((i + 1).to_string(), label);
        }
        rune_notify::post(&n);
    }

    /// Kitty's OSC 99 notification, posted when its occasion allows.
    pub fn post_desktop_notification(&mut self, pane: PaneId, n: &DesktopNotification) {
        self.system_notify(pane, from_osc99(n), n.occasion == Occasion::Always);
    }

    /// Pane `pane`'s program turned blocked or failed (OSC 7501).
    pub fn post_status(&mut self, pane: PaneId) {
        let note = self
            .any_pane(pane)
            .and_then(|p| p.backend.with_terminal(|t| from_status(t)))
            .flatten();
        if let Some(note) = note {
            self.system_notify(pane, note, false);
        }
    }

    /// One of this window's notifications was clicked: the window comes forward on the pane
    /// it came from, and an OSC 99 program that asked hears of it.
    fn notification_clicked(
        &mut self,
        key: &str,
        pane: PaneId,
        osc99: Option<&str>,
        button: Option<u16>,
        tx: &mut Tx,
    ) {
        tx.instant();
        if let Some(tab) = self.tabs.iter().position(|t| t.pane(pane).is_some()) {
            self.select_tab(tab);
            self.set_focus(pane);
        }
        tx.focus_window(key);
        if let (Some(id), Some(p)) = (osc99, self.any_pane(pane)) {
            p.backend
                .with_reply(|t| t.notification_activated(id, button));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osc_99_notifications_keep_their_id_buttons_and_silence() {
        let n = DesktopNotification {
            id: Some("build".into()),
            title: String::new(),
            body: "Done".into(),
            buttons: vec!["Open".into()],
            sound: Some("silent".into()),
            ..DesktopNotification::default()
        };
        let note = from_osc99(&n);
        assert_eq!((note.title.as_str(), note.body.as_str()), ("Done", ""));
        assert_eq!(note.osc99.as_deref(), Some("build"));
        assert_eq!(note.buttons, vec!["Open".to_owned()]);
        assert!(!note.sound);
    }

    #[test]
    fn a_blocked_program_says_what_it_waits_for() {
        let mut t = Terminal::new(Default::default());
        // "Approve edit" and "main.rs" in base64.
        t.feed(b"\x1b]7501;state=blocked:app=claude:title=QXBwcm92ZSBlZGl0:msg=bWFpbi5ycw==\x07");
        let note = from_status(&t).expect("a note");
        assert_eq!(note.title, "claude: Approve edit");
        assert_eq!(note.body, "main.rs");
    }
}
