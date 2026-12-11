//! Where the terminal's bytes come from: a shell on a pty, or a terminal fed by the app itself
//! (headless scenes, tests, and the message shown when the shell can't start).

use termy_engine::{Config, Session, Terminal};

pub enum Backend {
    /// No terminal yet: the shell starts once the window knows its size.
    Pending,
    Live(Session),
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
    pub fn local(config: &Config, cols: u16, rows: u16, bytes: &[u8]) -> Backend {
        let mut terminal = Terminal::new(config.terminal_options(cols, rows));
        terminal.feed(bytes);
        Backend::Local(Box::new(Local {
            terminal,
            sent: Vec::new(),
            echo: false,
        }))
    }

    pub fn with_terminal<R>(&mut self, f: impl FnOnce(&mut Terminal) -> R) -> Option<R> {
        match self {
            Backend::Pending => None,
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

    pub fn write(&mut self, bytes: &[u8]) {
        match self {
            Backend::Pending => {}
            Backend::Live(session) => session.write(bytes),
            Backend::Local(local) => {
                local.sent.extend_from_slice(bytes);
                if local.echo {
                    echo(&mut local.terminal, bytes);
                }
            }
        }
    }

    pub fn resize(&mut self, cols: u16, rows: u16, px: (u16, u16)) {
        match self {
            Backend::Pending => {}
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
        matches!(self, Backend::Live(session) if !session.is_alive())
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
