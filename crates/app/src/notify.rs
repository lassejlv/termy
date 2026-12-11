//! Programs asking for the person's attention: OSC 9 and OSC 777 notifications, kitty's OSC 99
//! desktop notifications and the bell. Nothing shows in the window for them: the tab they came
//! from is marked until it is viewed (never the tab being looked at in a focused window), and a
//! window in the background asks the system for attention. [`Term::program_notified`] is where
//! system notifications for a background window plug in.

use termy_engine::{DesktopNotification, Occasion};

use crate::app::Term;
use crate::layout::PaneId;

impl Term {
    /// A program in pane `pane` wants the person: marks its tab unless it is the tab being
    /// viewed in a focused window, and asks for attention while the window is in the background.
    pub fn program_notified(&mut self, pane: PaneId) {
        let focused = self.focused;
        let active = self.active;
        let Some(tab) = self.tabs.iter().position(|t| t.pane(pane).is_some()) else {
            return;
        };
        if tab != active || !focused {
            self.tabs[tab].attention = true;
        }
        if !focused && let Some(window) = &self.window {
            window.flash(true);
        }
    }

    /// Pane `pane` asked for OSC 99 notification `n`: shown (by its tab) when its occasion
    /// allows, always or only while the window is in the background.
    pub fn desktop_notification(&mut self, pane: PaneId, n: DesktopNotification) {
        if n.occasion != Occasion::Always && self.focused {
            return;
        }
        self.post_desktop_notification(pane, &n);
        self.program_notified(pane);
    }

    /// Pane `pane`'s program closes its notification: its tab's mark goes.
    pub fn close_notification(&mut self, pane: PaneId) {
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.pane(pane).is_some()) {
            tab.attention = false;
        }
    }

    /// Pane `pane`'s program asks which of its notifications still show: none shows in the
    /// window.
    pub fn notifications_alive(&mut self, pane: PaneId, query: &str) {
        if let Some(p) = self.any_pane(pane) {
            p.backend
                .with_terminal(|t| t.answer_notifications_alive(query, &[]));
        }
    }
}
