//! macOS native tabs: each tab is a window of its own in an AppKit tab group, showing one host
//! tab (`termy_server::Pin`). AppKit draws the tab bar and the Window menu's tab items; the
//! window opens new tabs as windows, steps through the group and closes its tab when closed.

use rune::{Tx, WindowHandle};
use termy_server::{Launch, Pin};

use crate::app::Term;

/// Whether windows ask the host for native tabs: on macOS.
pub const NATIVE: bool = cfg!(target_os = "macos");

impl Term {
    /// Opens a native tab for `launch` after this window's, in its group. Gives `launch` back
    /// when the window shows the host's tabs itself (elsewhere, or a host from before native
    /// tabs).
    pub fn open_native_tab(&mut self, mut launch: Launch) -> Result<(), Launch> {
        if !self.native {
            return Err(launch);
        }
        launch.pin = Some(Pin::After(self.tab().id));
        let join = self.window.clone();
        crate::platform::launch::open_tab_window(self.config.clone(), launch, join, true);
        Ok(())
    }

    /// Puts the group's tab bar in this window's titlebar row, its selected tab tinted like the
    /// tab bar Termy draws elsewhere, and keeps `native_bar` saying whether it shows.
    pub fn native_titlebar(&self) {
        let (Some(window), Some(handle)) =
            (self.window.as_ref().filter(|_| NATIVE), self.handle.clone())
        else {
            return;
        };
        let contrast = if self.config.window.chrome_contrast {
            1.6
        } else {
            1.0
        };
        let tint = crate::colors::color(self.theme().foreground).alpha(0.10 * contrast);
        window.tabs_in_titlebar(Some(tint), move |shown| {
            handle.update(move |s: &mut Term, _| s.native_bar = shown);
        });
    }

    /// Opens the windows the host asks for, one per tab, leaving the keyboard where it is: this
    /// session's tabs join this window's group, another session's tabs (a session switch) a new
    /// group of their own.
    pub fn open_windows(&self, session: u32, windows: Vec<(u32, u32)>) {
        let mut group: Option<WindowHandle> = None;
        for (owner, tab) in windows {
            let launch = Launch {
                pin: Some(Pin::Tab(tab)),
                ..Default::default()
            };
            let join = if owner == session {
                self.window.clone()
            } else {
                group.clone()
            };
            let opened =
                crate::platform::launch::open_tab_window(self.config.clone(), launch, join, false);
            if owner != session && group.is_none() {
                group = Some(opened);
            }
        }
    }

    /// Brings the window forward when the host selected its tab: as the group's selected tab,
    /// leaving the keyboard with the app the person is using, unless `focus` (a forwarded
    /// launch) asks for it; otherwise as the focused window.
    pub fn raise(&self, focus: bool, tx: &mut Tx) {
        match &self.window {
            Some(window) if self.native && !focus => {
                window.select_tab();
            }
            _ => {
                if let Some(key) = tx.window_key() {
                    tx.focus_window(key.to_owned());
                }
            }
        }
    }

    /// Shows the tab `by` places on in the window's group, wrapping around. False when the
    /// window shows the host's tabs itself.
    pub fn step_native_tab(&self, by: isize) -> bool {
        let Some(window) = self.window.as_ref().filter(|_| self.native) else {
            return false;
        };
        if by < 0 {
            window.select_previous_tab();
        } else {
            window.select_next_tab();
        }
        true
    }

    /// Shows the group's tab at `index` as its bar orders them, the last one for `None` (Cmd+1–9).
    /// False when the window shows the host's tabs itself or has no group.
    pub fn select_native_tab(&self, index: Option<usize>) -> bool {
        self.window
            .as_ref()
            .filter(|_| self.native)
            .is_some_and(|w| w.select_tab_at(index))
    }

    /// Moves the window's tab `by` places along the group's bar. False when the window shows the
    /// host's tabs itself or the tab is already at that end.
    pub fn move_native_tab(&self, by: isize) -> bool {
        self.window
            .as_ref()
            .filter(|_| self.native)
            .is_some_and(|w| w.move_tab(by))
    }

    /// Shows or hides the group's tab bar (Window → Show Tab Bar). False when the window shows
    /// the host's tabs itself.
    pub fn toggle_native_tab_bar(&self) -> bool {
        let Some(window) = self.window.as_ref().filter(|_| self.native) else {
            return false;
        };
        window.toggle_tab_bar();
        true
    }

    /// The window's close button or the tab's: closes its tab, asking first while a program
    /// other than the shell runs in it. False when closing the window only detaches.
    pub fn close_native_tab(&mut self, tx: &mut Tx) -> bool {
        if !self.native || rune::quitting() {
            return false;
        }
        self.close_tab(self.active, tx);
        true
    }
}
