//! Desktop notifications programs ask for with kitty's OSC 99, shown as the window's notice
//! when their occasion allows (`Always`, or only while the window is in the background),
//! named after the tab they came from since their text is the program's. A click on the notice
//! activates it, bringing its tab forward unless it asked not to; the program hears of the
//! click and of the close when it asked to. A later one replaces it, and a program can close
//! it or ask whether it still shows.

use rune::Tx;
use termy_engine::{DesktopNotification, Occasion, Urgency};

use crate::app::Term;
use crate::layout::PaneId;
use crate::reload::Notice;

/// The OSC 99 notification the window's notice shows.
pub struct Shown {
    pane: PaneId,
    id: String,
    focus: bool,
    report: bool,
    report_close: bool,
    /// When its notice went up: a notice with another time has replaced it.
    since: f64,
}

impl Term {
    /// Pane `pane` asked for notification `n` at `now`.
    pub fn desktop_notification(&mut self, pane: PaneId, n: DesktopNotification, now: f64) {
        if n.occasion != Occasion::Always && self.focused {
            return;
        }
        let place = self.where_pane(pane);
        let mut text = capitalize(&place);
        for part in [n.title.trim(), n.body.trim()] {
            if !part.is_empty() {
                text.push_str(": ");
                text.push_str(part);
            }
        }
        if let Some(old) = self.shown.take() {
            self.report_closed(old);
        }
        self.notice = Some(Notice {
            text,
            since: now,
            alert: n.urgency == Urgency::Critical,
        });
        self.shown = Some(Shown {
            pane,
            id: n.id.unwrap_or_default(),
            focus: n.focus,
            report: n.report,
            report_close: n.report_close,
            since: now,
        });
        if !self.focused
            && let Some(window) = &self.window
        {
            window.flash(true);
        }
    }

    /// Pane `pane`'s program closes its notification `id`.
    pub fn close_notification(&mut self, pane: PaneId, id: &str) {
        if self.showing().is_some_and(|s| s.pane == pane && s.id == id) {
            self.notice = None;
            self.notice_closed();
        }
    }

    /// Pane `pane`'s program asks which of its notifications still show.
    pub fn notifications_alive(&mut self, pane: PaneId, query: &str) {
        let alive: Vec<String> = self
            .showing()
            .filter(|s| s.pane == pane)
            .map(|s| s.id.clone())
            .into_iter()
            .collect();
        let alive: Vec<&str> = alive.iter().map(String::as_str).collect();
        if let Some(p) = self.any_pane(pane) {
            p.backend
                .with_terminal(|t| t.answer_notifications_alive(query, &alive));
        }
    }

    /// The notice was clicked: activates the notification it shows.
    pub fn activate_notice(&mut self, tx: &mut Tx) {
        let Some(shown) = self.showing() else {
            return;
        };
        let (pane, id, focus, report) = (shown.pane, shown.id.clone(), shown.focus, shown.report);
        if focus && let Some(tab) = self.tabs.iter().position(|t| t.pane(pane).is_some()) {
            self.select_tab(tab);
            self.set_focus(pane);
            self.update_title(tx);
        }
        if report && let Some(p) = self.any_pane(pane) {
            p.backend
                .with_terminal(|t| t.notification_activated(&id, None));
        }
        self.notice = None;
        self.notice_closed();
    }

    /// Tells the program its notification closed once the notice no longer shows it (expired,
    /// replaced or activated).
    pub fn notice_closed(&mut self) {
        if self.showing().is_some() {
            return;
        }
        if let Some(shown) = self.shown.take() {
            self.report_closed(shown);
        }
    }

    fn report_closed(&mut self, shown: Shown) {
        if shown.report_close
            && let Some(p) = self.any_pane(shown.pane)
        {
            p.backend
                .with_terminal(|t| t.notification_closed(&shown.id, false));
        }
    }

    /// The notification the notice shows now, if it shows one.
    pub fn showing(&self) -> Option<&Shown> {
        let since = self.notice.as_ref()?.since;
        self.shown.as_ref().filter(|s| s.since == since)
    }
}

/// `text` with its first letter upper case.
pub fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}
