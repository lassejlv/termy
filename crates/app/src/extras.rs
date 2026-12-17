//! What a window keeps for the platform features around the terminal, and the part of each
//! poll that runs them: the window's key (reaching it from other threads), input waiting for a
//! shell to start, the remembered placement's write, the debug overlay, the update check and
//! notice, the theme picker and the scrollbars' showing.

use rune::Tx;
use termy_engine::Direction;

use crate::app::Term;
use crate::layout::PaneId;

/// How long queued input waits for a shell that marks no prompt, in seconds.
const PROMPT_WAIT: f64 = 2.0;

#[derive(Default)]
pub struct Extras {
    /// The window's key (`main` for the first), known from its first poll.
    pub key: Option<String>,
    /// Reachable for clicked notifications.
    registered: bool,
    /// System notifications posted so far, numbering the next.
    pub notes: u64,
    /// Text to type into a pane's shell once it shows its prompt (a link's command, a script
    /// to run), and since when it waits.
    typing: Vec<(PaneId, String, Option<f64>)>,
    /// The debug overlay's figures, while it shows.
    pub meter: Option<crate::debug::Meter>,
    /// The automatic update check ran (or wasn't due) this launch.
    update_started: bool,
    pub update: Option<crate::updates::Notice>,
    pub picker: Option<crate::themes::Picker>,
    /// A pop-up menu drawn in the window, where the platform has no native ones.
    pub menu: Option<crate::menus::Fallback>,
    pub scrollbars: crate::scrollbar::Showing,
    /// A question waiting headless for its answer.
    pub asking: Option<crate::dialog::Asked>,
    /// The request the native dialog is answering, even if its pane has since exited.
    pub confirm_shown: Option<crate::tabs::Confirm>,
    /// A `termy://` link's tab or window, waiting for the person to agree to its command.
    pub link: Option<crate::platform::launch::Pending>,
}

impl Extras {
    /// Types `text` and Enter into pane `pane`'s shell once it has started.
    pub fn type_later(&mut self, pane: PaneId, text: String) {
        self.typing.push((pane, text, None));
    }

    /// The window closed: nothing reaches it any more.
    pub fn closed(&mut self) {
        if let Some(key) = &self.key {
            crate::platform::system_notify::unregister(key);
        }
    }
}

impl Term {
    /// The platform features' share of a poll. Returns whether anything drawn changed. In a
    /// poll that changed nothing else (`quiet`), a scrollbar showing or going fades.
    pub fn poll_extras(&mut self, now: f64, quiet: bool, tx: &mut Tx) -> bool {
        if self.extras.key.is_none() {
            self.extras.key = tx.window_key().map(str::to_owned);
        }
        if !self.extras.registered
            && let (Some(key), Some(handle)) = (&self.extras.key, &self.handle)
        {
            crate::platform::system_notify::register(key, handle.clone());
            self.extras.registered = true;
        }
        if !self.extras.typing.is_empty() {
            self.type_waiting(now, tx);
        }
        self.present_confirm();
        crate::platform::placement::flush_settled();
        if !self.extras.update_started && self.handle.is_some() {
            self.extras.update_started = true;
            if self.config.general.auto_update && self.extras.key.as_deref() == Some("main") {
                self.check_for_updates(false, tx);
            }
        }
        let scrolled = self.track_scrollbars(now, tx);
        let other = self.debug_overlay(now, tx) | self.update_lapsed(now);
        if scrolled && quiet && !other {
            tx.animated();
        }
        scrolled || other
    }

    /// Types what waits for panes whose shell shows its prompt (OSC 133), or has run for
    /// `PROMPT_WAIT` without marking one.
    fn type_waiting(&mut self, now: f64, tx: &mut Tx) {
        let typing = std::mem::take(&mut self.extras.typing);
        for (pane, text, since) in typing {
            let since = since.unwrap_or(now);
            let Some(p) = self.any_pane(pane) else {
                continue;
            };
            let prompt = p
                .backend
                .with_terminal(|t| t.prompt_line(None, Direction::Backward).is_some())
                .unwrap_or(false);
            if prompt || now - since >= PROMPT_WAIT {
                let mut bytes = text.into_bytes();
                bytes.push(b'\r');
                p.backend.write(&bytes);
            } else {
                tx.wake_after(std::time::Duration::from_secs_f64(
                    PROMPT_WAIT - (now - since),
                ));
                self.extras.typing.push((pane, text, Some(since)));
            }
        }
    }
}
