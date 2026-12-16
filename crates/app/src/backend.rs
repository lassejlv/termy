//! Where the terminal's bytes come from: a shell on a pty, or a terminal fed by the app itself
//! (headless scenes, tests, and the message shown when the shell can't start).

use std::time::{Duration, Instant};

use termy_engine::{Config, Terminal};
use termy_server::RemotePane;

pub enum Backend {
    /// No terminal yet: the shell starts once the window knows its size.
    Pending(Vec<u8>),
    Remote(RemotePane),
    #[cfg(test)]
    Live(termy_engine::Session),
    Local(Box<Local>),
}

/// A terminal with no child process. What the app writes lands in `sent`; with `echo` it is
/// also shown, as a cooked-mode tty would.
pub struct Local {
    pub terminal: Terminal,
    pub sent: Vec<u8>,
    pub echo: bool,
}

impl Backend {
    pub fn projected(&self) -> bool {
        matches!(self, Self::Remote(pane) if pane.is_network())
    }

    pub fn local(config: &Config, cols: u16, rows: u16, bytes: &[u8]) -> Backend {
        let mut terminal = Terminal::new(config.terminal_options(cols, rows));
        terminal.set_font(&config.font.family, config.font.size);
        terminal.feed(bytes);
        Backend::Local(Box::new(Local {
            terminal,
            sent: Vec::new(),
            echo: false,
        }))
    }

    pub fn with_terminal<R>(&mut self, f: impl FnOnce(&mut Terminal) -> R) -> Option<R> {
        match self {
            Backend::Pending(_) => None,
            Backend::Remote(pane) => Some(pane.with_terminal(f)),
            #[cfg(test)]
            Backend::Live(session) => Some(session.with_terminal(f)),
            Backend::Local(local) => {
                let result = f(&mut local.terminal);
                if let Some(reply) = local.terminal.take_output() {
                    local.sent.extend_from_slice(&reply);
                }
                Some(result)
            }
        }
    }

    pub fn with_reply<R>(&mut self, f: impl FnOnce(&mut Terminal) -> R) -> Option<R> {
        if let Backend::Remote(pane) = self
            && !pane.is_network()
        {
            let (result, reply) = pane.with_terminal(|t| (f(t), t.take_output()));
            if let Some(reply) = reply {
                pane.write(&reply);
            }
            Some(result)
        } else {
            self.with_terminal(f)
        }
    }

    pub fn answer_clipboard(&mut self, selection: u8, data: Option<&[u8]>) {
        if let Backend::Remote(pane) = self {
            pane.answer_clipboard(selection, data);
            pane.with_terminal(|t| t.answer_clipboard_read(None));
        } else {
            self.with_terminal(|t| t.answer_clipboard_read(data));
        }
    }

    pub fn set_font(&mut self, family: &str, size: f32) {
        if let Backend::Remote(pane) = self {
            pane.font(family, size);
        }
        self.with_terminal(|t| t.set_font(family, size));
    }

    /// Shows a local terminal's held synchronized update (mode 2026) once its deadline passed,
    /// as a session's IO thread does for a live one. Returns how long until the next one is due.
    pub fn commit_due_sync(&mut self) -> Option<Duration> {
        let now = Instant::now();
        let deadline = match self {
            Backend::Local(local) => {
                local.terminal.commit_sync_if_due(now);
                local.terminal.sync_deadline()
            }
            _ => None,
        }?;
        Some(deadline.saturating_duration_since(now))
    }

    pub fn write(&mut self, bytes: &[u8]) -> bool {
        match self {
            Backend::Pending(pending) => {
                if pending.len() + bytes.len() <= 16 << 20 {
                    pending.extend(bytes);
                } else {
                    eprintln!("termy: startup input exceeds 16 MiB; input was not sent");
                    return false;
                }
            }
            Backend::Remote(pane) => return pane.write(bytes),
            #[cfg(test)]
            Backend::Live(session) => session.write(bytes),
            Backend::Local(local) => {
                local.sent.extend_from_slice(bytes);
                if local.echo {
                    echo(&mut local.terminal, bytes);
                }
            }
        }
        true
    }

    pub fn resize(&mut self, cols: u16, rows: u16, px: (u16, u16)) {
        match self {
            Backend::Pending(_) => {}
            Backend::Remote(pane) => pane.resize(cols, rows, px),
            #[cfg(test)]
            Backend::Live(session) => {
                if let Err(err) = session.resize(cols, rows, px.0, px.1) {
                    eprintln!("termy: resize: {err}");
                }
            }
            Backend::Local(local) => local.terminal.resize(cols, rows),
        }
    }

    /// The shell has exited and its last output has been read.
    pub fn exited(&self) -> bool {
        #[cfg(test)]
        if let Backend::Live(session) = self {
            return !session.is_alive();
        }
        false
    }
}

/// Shows typed bytes as a tty in cooked mode echoes them: Return starts a line, Backspace rubs
/// out a character.
fn echo(terminal: &mut Terminal, bytes: &[u8]) {
    for chunk in bytes.split_inclusive(|&b| b == b'\r' || b == 0x7f) {
        match chunk.split_last() {
            Some((b'\r', rest)) => {
                terminal.feed(rest);
                terminal.feed(b"\r\n");
            }
            Some((0x7f, rest)) => {
                terminal.feed(rest);
                terminal.feed(b"\x08\x1b[K");
            }
            _ => terminal.feed(chunk),
        }
    }
}
