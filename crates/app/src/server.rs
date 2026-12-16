//! Matching the window's renderer and local selection/search state to the host's layout.

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use rune::{Tx, Waker};
use termy_server::{Client, DisplayEvent, Launch, RemotePane, View};

use crate::app::Term;
use crate::backend::Backend;
use crate::layout::PaneId;
use crate::pane::Pane;
use crate::tabs::{Closing, Confirm, Tab};

pub fn instance_id() -> String {
    let id = crate::platform::APP_ID;
    let Some(runtime) = std::env::var_os("TERMY_RUNTIME_DIR") else {
        return id.to_owned();
    };
    let mut hash = DefaultHasher::new();
    runtime.hash(&mut hash);
    format!("{id}.runtime{:x}", hash.finish())
}

impl Term {
    pub fn connect(&mut self, mut launch: Launch, waker: Waker) {
        let window = &self.config.window;
        launch.grid = Some(if self.area[2] > 0. && self.area[3] > 0. {
            self.pane().size
        } else {
            self.metrics.grid_size(window.width, window.height)
        });
        launch.appearance = Some((self.dark, self.color_scheme()));
        match Client::attach(launch, move || waker()) {
            Ok(client) => {
                self.client = Some(client);
                self.tab_input.waiting = self.remote.is_none();
            }
            Err(err) => self.server_error(&err.to_string()),
        }
    }

    pub fn configure_server(&self) {
        if let Some(client) = &self.client {
            client.configure(self.dark, self.color_scheme());
        }
    }

    fn server_error(&mut self, message: &str) {
        self.tab_input = Default::default();
        eprintln!("termy: {message}");
        if self.remote.is_some() {
            self.pause_remote(message.into());
            return;
        }
        let msg = format!("\x1b[31mtermy: {}\x1b[0m\r\n", message.escape_debug());
        self.show(msg.as_bytes());
    }

    pub fn poll_server(&mut self, tx: &mut Tx) -> bool {
        let Some(client) = &self.client else {
            return false;
        };
        let events: Vec<_> = client.poll().collect();
        let changed = !events.is_empty();
        let mut target = None;
        for event in events {
            match event {
                DisplayEvent::Layout(view) => {
                    if let Some(remote) = &mut self.remote {
                        remote.session = Some(view.session);
                        if remote.paused.take().is_some() {
                            self.tab_input = Default::default();
                            self.client
                                .as_ref()
                                .expect("connected")
                                .set_focused(self.focused);
                        }
                    } else if matches!(self.pane().backend, Backend::Pending(_)) {
                        target = Some(view.tabs[view.active].focus);
                    }
                    target = view.tab_target.or(target);
                    self.install(view, tx);
                }
                DisplayEvent::Type(id, text) => {
                    if self.remote.is_none() {
                        self.extras.type_later(id, text);
                    }
                }
                DisplayEvent::Closed => {
                    self.closed = true;
                    tx.close_window();
                }
                DisplayEvent::Disconnected(e) => {
                    if self.remote.is_some() {
                        target = None;
                        self.server_error(&e);
                        self.update_title(tx);
                    } else if matches!(self.pane().backend, Backend::Pending(_)) {
                        self.server_error(&e);
                    } else {
                        eprintln!("termy: lost server connection: {e}");
                        self.closed = true;
                        tx.close_window();
                    }
                }
                DisplayEvent::Error(e) => {
                    if self.client.as_ref().is_some_and(|c| c.legacy()) {
                        self.tab_input = Default::default();
                    }
                    if matches!(self.pane().backend, Backend::Pending(_)) {
                        self.server_error(&e);
                    } else {
                        self.notice = Some(crate::reload::Notice {
                            text: e,
                            since: tx.clock(),
                            alert: true,
                        });
                    }
                }
            }
        }
        if let Some(target) = target
            && !self.closed
        {
            self.resume_tab(target, tx);
        }
        changed
    }

    fn install(&mut self, mut view: View, tx: &mut Tx) {
        if view.raise
            && let Some(key) = tx.window_key()
        {
            tx.focus_window(key.to_owned());
        }
        let pending = match &mut self.pane_mut().backend {
            Backend::Pending(bytes) => Some(std::mem::take(bytes)),
            _ => None,
        };
        let active = &view.tabs[view.active];
        let moved = self.tab().focus != active.focus;
        let replacement = !moved
            && self.remote.is_some()
            && matches!(
                &self.pane().backend,
                Backend::Remote(old) if !old.same_terminal(&view.panes[&active.focus])
            );
        if moved {
            if !self.tab_input.waiting {
                self.cancel_remote_paste();
            }
            if view.panes.contains_key(&self.tab().focus) {
                self.report_focus(false);
            }
            self.preedit = None;
            self.touch(tx);
        }
        let present = |id| view.tabs.iter().any(|t| t.id == id);
        if self.tab().id != active.id && self.tab().rename.is_some() {
            self.end_rename(present(self.tab().id));
        }
        if let Some(Confirm::ClipboardRead(id, _)) = self.confirm
            && !view.panes.contains_key(&id)
        {
            self.confirm = None;
        }
        if let Some(Confirm::Close(Closing::Tab(id), _)) = self.confirm {
            let before = self.tabs.iter().find(|t| t.id == id);
            let after = view.tabs.iter().find(|t| t.id == id);
            if after.is_none()
                || !view.tab_controls && before.map(|t| &t.root) != after.map(|t| &t.root)
            {
                self.confirm = None;
            }
        }
        if let Some((id, program)) = view.confirm_close
            && self.confirm.is_none()
            && present(id)
        {
            self.confirm = Some(Confirm::Close(Closing::Tab(id), Some(program)));
        }
        if self.tab_drag.as_ref().is_some_and(|d| !present(d.id)) {
            self.tab_drag = None;
            self.tab_offset.set([0.0, 0.0]);
        }
        self.tab_hover = self.tab_hover.filter(|&id| present(id));
        let mut previous: BTreeMap<_, _> = std::mem::take(&mut self.tabs)
            .into_iter()
            .map(|tab| (tab.id, tab))
            .collect();
        for (index, tab) in view.tabs.into_iter().enumerate() {
            let mut old = previous.remove(&tab.id);
            let mut next = Vec::new();
            for id in tab.panes() {
                let remote = view.panes.remove(&id).expect("validated server layout");
                let pane = old.as_mut().and_then(|t| {
                    let i = t.panes.iter().position(|p| p.id == id)?;
                    Some(t.panes.swap_remove(i))
                }).filter(|pane| {
                    matches!(&pane.backend, Backend::Remote(old) if old.same_terminal(&remote))
                }).unwrap_or_else(|| self.remote_pane(id, remote));
                next.push(pane);
            }
            self.tabs.push(Tab {
                id: tab.id,
                panes: next,
                root: tab.root,
                focus: tab.focus,
                name: tab.name,
                zoomed: false,
                grown: index == view.active || old.as_ref().is_some_and(|t| t.grown),
                dividers: Vec::new(),
                attention: !(index == view.active && self.focused)
                    && old.as_ref().is_some_and(|t| t.attention),
                rename: old.and_then(|t| t.rename),
            });
        }
        self.active = view.active;
        if let Some(bytes) = pending
            && self.remote.is_none()
        {
            self.pane_mut().backend.write(&bytes);
        }
        if moved || replacement {
            self.report_focus(true);
        }
        self.lay_out();
        self.refresh_visible(true);
        self.update_title(tx);
    }

    fn remote_pane(&self, id: PaneId, remote: RemotePane) -> Pane {
        let mut pane = Pane::new(id, remote.cwd(), &self.metrics);
        remote.with_terminal(|t| {
            pane.size = (t.cols(), t.rows());
            if self.remote.is_some() {
                pane.title = t.title().to_owned();
                t.set_word_separators(&self.config.selection.word_separators);
                return;
            }
            pane.badge = t.badge().to_owned();
            pane.pointer_shape = t.pointer_shape();
            pane.tab_color = t.tab_color();
            if let Some(cwd) = t.cwd() {
                pane.cwd = Some(cwd.into());
            }
            crate::title::set(&mut pane, t.title().to_owned(), &self.config.tabs);
            t.set_clipboard_policy(self.config.clipboard);
            t.set_security_policy(self.config.security);
            t.set_color_scheme(self.color_scheme());
        });
        pane.backend = Backend::Remote(remote);
        pane
    }
}
