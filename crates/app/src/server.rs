//! Matching the window's renderer and local selection/search state to the host's layout.

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use rune::{Tx, Waker};
use termy_server::{Client, DisplayEvent, Launch, RemotePane, View};

use crate::app::Term;
use crate::backend::Backend;
use crate::layout::PaneId;
use crate::pane::Pane;
use crate::tabs::{Confirm, Tab};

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
            Ok(client) => self.client = Some(client),
            Err(err) => self.server_error(&err.to_string()),
        }
    }

    pub fn configure_server(&self) {
        if let Some(client) = &self.client {
            client.configure(self.dark, self.color_scheme());
        }
    }

    fn server_error(&mut self, message: &str) {
        eprintln!("termy: {message}");
        let msg = format!("\x1b[31mtermy: {}\x1b[0m\r\n", message.escape_debug());
        self.show(msg.as_bytes());
    }

    pub fn poll_server(&mut self, tx: &mut Tx) -> bool {
        let Some(client) = &self.client else {
            return false;
        };
        let events: Vec<_> = client.poll().collect();
        let changed = !events.is_empty();
        for event in events {
            match event {
                DisplayEvent::Layout(view) => self.install(view, tx),
                DisplayEvent::Type(id, text) => self.extras.type_later(id, text),
                DisplayEvent::Closed => {
                    self.closed = true;
                    tx.close_window();
                }
                DisplayEvent::Disconnected(e) => {
                    if matches!(self.pane().backend, Backend::Pending(_)) {
                        self.server_error(&e);
                    } else {
                        eprintln!("termy: lost server connection: {e}");
                        self.closed = true;
                        tx.close_window();
                    }
                }
                DisplayEvent::Error(e) => {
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
        changed
    }

    fn install(&mut self, mut view: View, tx: &mut Tx) {
        let pending = match &mut self.pane_mut().backend {
            Backend::Pending(bytes) => Some(std::mem::take(bytes)),
            _ => None,
        };
        let moved = self.tab().focus != view.tabs[view.active].focus;
        if moved {
            if view.panes.contains_key(&self.tab().focus) {
                self.report_focus(false);
            }
            self.preedit = None;
            self.taken.clear();
            self.touch(tx);
        }
        if let Some(Confirm::ClipboardRead(id, _)) = self.confirm
            && !view.panes.contains_key(&id)
        {
            self.confirm = None;
        }
        let mut panes: BTreeMap<_, _> = std::mem::take(&mut self.tabs)
            .into_iter()
            .flat_map(|tab| tab.panes)
            .map(|p| (p.id, p))
            .collect();
        for tab in view.tabs {
            let mut next = Vec::new();
            for id in tab.panes() {
                let remote = view.panes.remove(&id).expect("validated server layout");
                let pane = panes.remove(&id).filter(|pane| {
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
                grown: false,
                dividers: Vec::new(),
                attention: false,
                rename: None,
            });
        }
        self.active = view.active;
        if let Some(bytes) = pending {
            self.pane_mut().backend.write(&bytes);
        }
        if moved {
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
