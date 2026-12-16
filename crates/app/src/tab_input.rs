use std::collections::VecDeque;
use std::rc::Rc;
use std::time::Duration;

use rune::{Key, KeyEvent, Tx};
use termy_engine::KeyAction;
use termy_engine::config::Action;
use termy_server::{Launch, TabAction};

use crate::app::{self, Term};
use crate::keys;
use crate::layout::PaneId;
use crate::tabs::{Closing, Confirm};

#[derive(Default)]
pub struct TabInput {
    pub waiting: bool,
    queue: VecDeque<Input>,
    bytes: usize,
    paste: Option<(Rc<()>, f64)>,
}

pub enum Input {
    Open(Launch),
    Tab(TabAction),
    Action(Action),
    Key(KeyEvent, keys::Input, KeyAction),
    Paste(String),
    Commit(String),
}

impl Term {
    pub fn request_tab(&mut self, action: TabAction) -> bool {
        let Some(client) = &self.client else {
            return false;
        };
        if client.legacy()
            && let TabAction::Close(id) | TabAction::CloseSingle(id) = action
        {
            self.confirm = Some(Confirm::Close(Closing::Tab(id), None));
            return true;
        }
        self.tab_input(Input::Tab(action));
        true
    }

    pub fn waiting_for_tab(&self) -> bool {
        self.tab_input.waiting
    }

    pub fn remote_paste(&mut self, primary: Option<PaneId>, tx: &mut Tx) {
        if self.input_paused() || self.waiting_for_tab() {
            return;
        }
        let focus = self.tab().focus;
        let target = primary.unwrap_or(focus);
        let ticket = Rc::new(());
        self.tab_input.waiting = true;
        self.tab_input.paste = Some((Rc::clone(&ticket), tx.clock() + 2.0));
        tx.wake_after(Duration::from_secs(2));
        let deliver = move |s: &mut Term, text: &str, tx: &mut Tx| {
            if !s
                .tab_input
                .paste
                .as_ref()
                .is_some_and(|(current, _)| Rc::ptr_eq(current, &ticket))
            {
                return;
            }
            if s.input_paused()
                || !s.focused
                || s.tab().focus != focus
                || !s.tab().visible().any(|p| p.id == target)
            {
                s.cancel_remote_paste();
                return;
            }
            s.tab_input.paste = None;
            s.tab_input.waiting = false;
            if !text.is_empty() {
                s.on_pane(target, |s| app::on_paste(s, text, tx));
            }
            s.resume_tab(focus, tx);
        };
        if primary.is_some() {
            tx.read_primary_selection(move |s, text, tx| {
                deliver(s, text.as_deref().unwrap_or_default(), tx)
            });
        } else {
            tx.read_clipboard(move |s, content, tx| deliver(s, content.text(), tx));
        }
    }

    pub fn cancel_remote_paste(&mut self) {
        if self.tab_input.paste.is_some() {
            self.tab_input = TabInput::default();
        }
    }

    pub fn expire_remote_paste(&mut self, now: f64) {
        if self
            .tab_input
            .paste
            .as_ref()
            .is_some_and(|(_, deadline)| now >= *deadline)
        {
            self.cancel_remote_paste();
        }
    }

    pub fn tab_input(&mut self, input: Input) {
        if self.input_paused() {
            return;
        }
        if !self.tab_input.waiting {
            let Some(client) = &self.client else { return };
            self.tab_input.waiting = match input {
                Input::Open(launch) => client.open_tab(launch),
                Input::Tab(action) => client.tab(action),
                _ => unreachable!("only a tab request can start a queue"),
            };
            return;
        }
        let bytes = match &input {
            Input::Key(
                KeyEvent {
                    key: Key::Text(text),
                    ..
                },
                ..,
            )
            | Input::Paste(text)
            | Input::Commit(text) => text.len(),
            Input::Open(launch) => {
                launch.command.iter().map(String::len).sum::<usize>()
                    + launch.input.as_ref().map_or(0, String::len)
            }
            Input::Tab(TabAction::Rename(_, name)) => name.len(),
            _ => 0,
        };
        if self.tab_input.bytes + bytes > 16 << 20 || self.tab_input.queue.len() >= 4096 {
            eprintln!("termy: tab input queue is full; input was not sent");
            return;
        }
        self.tab_input.bytes += bytes;
        self.tab_input.queue.push_back(input);
    }

    pub fn resume_tab(&mut self, target: u32, tx: &mut Tx) {
        if self.tab_input.paste.is_some() {
            return;
        }
        if target != self.tab().focus {
            if !self.tab_input.queue.is_empty() && self.confirm.is_none() && self.notice.is_none() {
                self.notice = Some(crate::reload::Notice {
                    text: "Tab change not confirmed. Input was not sent.".into(),
                    since: tx.clock(),
                    alert: true,
                });
            }
            self.tab_input = TabInput::default();
            return;
        }
        self.tab_input.waiting = false;
        while !self.tab_input.waiting {
            if self.confirm.is_some() {
                self.tab_input = TabInput::default();
                break;
            }
            let Some(input) = self.tab_input.queue.pop_front() else {
                self.tab_input.bytes = 0;
                break;
            };
            match input {
                Input::Tab(_) | Input::Open(_) => self.tab_input(input),
                Input::Action(action) => self.run(action, tx),
                Input::Paste(text) | Input::Commit(text) if self.tab().rename.is_some() => {
                    if let Some(field) = &mut self.tab_mut().rename {
                        field.paste(&text.replace(['\r', '\n'], " "));
                    }
                }
                Input::Paste(text) => app::on_paste(self, &text, tx),
                Input::Commit(text) if self.pane().search.is_some() => self.search_type(&text),
                Input::Commit(text) => {
                    self.type_with(|_, out| out.extend_from_slice(text.as_bytes()))
                }
                Input::Key(event, input, action) => {
                    if self.tab().rename.is_some() {
                        if action != KeyAction::Release
                            && !self.rename_key(&event, tx)
                            && let Some(field) = &mut self.tab_mut().rename
                        {
                            field.key(&event, None);
                        }
                    } else if self.pane().search.is_some() {
                        if action != KeyAction::Release {
                            self.search_key(&event, tx);
                        }
                    } else if let Some(key) = keys::engine_key(&event, &input, action) {
                        self.type_key(&key);
                    }
                }
            }
        }
    }
}
