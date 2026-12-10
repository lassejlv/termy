//! A running terminal: a [`Pty`] child, the [`Terminal`] it draws into, and one IO thread
//! that moves bytes between them.
//!
//! The IO thread sleeps in `poll` on the pty master, a wake-up socket and (on Linux) the
//! child's pidfd, so an idle session costs no CPU. Output is fed to the terminal in chunks of
//! up to 64 KiB per lock. The `wake` callback fires once when new output lands and is re-armed
//! when the consumer next calls [`Session::with_terminal`], so a renderer gets at most one
//! pending wake however fast the child writes. Input is written without blocking the caller:
//! what the pty does not take immediately is queued and flushed by the IO thread.

mod io_thread;

use std::io::{self, Write};
use std::os::unix::net::UnixStream;
use std::process::ExitStatus;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::{self, JoinHandle};

use crate::config::Config;
use crate::pty::{Pty, PtyOptions};
use crate::{Terminal, TerminalOptions};

#[derive(Clone, Debug)]
pub struct SessionOptions {
    pub pty: PtyOptions,
    pub terminal: TerminalOptions,
}

impl SessionOptions {
    /// Shell, scrollback, cursor and colors from `config`, at `cols` x `rows` cells.
    pub fn from_config(config: &Config, cols: u16, rows: u16) -> SessionOptions {
        SessionOptions {
            pty: PtyOptions {
                program: config.shell.program.clone(),
                args: config.shell.args.clone(),
                env: config.shell.env.clone(),
                cwd: None,
                cols,
                rows,
            },
            terminal: config.terminal_options(cols, rows),
        }
    }
}

pub struct Session {
    shared: Arc<Shared>,
    pty: Arc<Pty>,
    waker: UnixStream,
    io: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("pid", &self.pty.pid())
            .field("alive", &self.is_alive())
            .finish()
    }
}

/// State shared between the session handle and its IO thread.
struct Shared {
    terminal: Mutex<Terminal>,
    /// Bytes for the pty that it has not accepted yet.
    pending: Mutex<Vec<u8>>,
    /// A wake was delivered and the consumer has not looked at the terminal since.
    woken: AtomicBool,
    exit: OnceLock<ExitStatus>,
    shutdown: AtomicBool,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Session {
    /// Starts the child and the IO thread. `wake` runs on the IO thread whenever the terminal
    /// changed and the previous wake has been consumed, and once more when the child exits.
    pub fn spawn(opts: SessionOptions, wake: impl Fn() + Send + 'static) -> io::Result<Session> {
        let pty = Arc::new(Pty::spawn(&opts.pty)?);
        pty.set_nonblocking(true)?;
        let (waker, wakee) = UnixStream::pair()?;
        waker.set_nonblocking(true)?;
        wakee.set_nonblocking(true)?;
        let shared = Arc::new(Shared {
            terminal: Mutex::new(Terminal::new(opts.terminal)),
            pending: Mutex::new(Vec::new()),
            woken: AtomicBool::new(false),
            exit: OnceLock::new(),
            shutdown: AtomicBool::new(false),
        });
        let io = {
            let (shared, pty) = (Arc::clone(&shared), Arc::clone(&pty));
            thread::Builder::new()
                .name("termy-io".into())
                .spawn(move || io_thread::run(&shared, &pty, &wakee, &wake))?
        };
        Ok(Session {
            shared,
            pty,
            waker,
            io: Some(io),
        })
    }

    /// Spawns the configured shell at `cols` x `rows`.
    pub fn from_config(
        config: &Config,
        cols: u16,
        rows: u16,
        wake: impl Fn() + Send + 'static,
    ) -> io::Result<Session> {
        Session::spawn(SessionOptions::from_config(config, cols, rows), wake)
    }

    /// Runs `f` with the terminal locked and re-arms the wake callback.
    pub fn with_terminal<R>(&self, f: impl FnOnce(&mut Terminal) -> R) -> R {
        self.shared.woken.store(false, Ordering::Release);
        f(&mut lock(&self.shared.terminal))
    }

    /// Sends `bytes` to the child. Never blocks on the pty: whatever it does not accept now is
    /// queued and written by the IO thread as the child reads.
    pub fn write(&self, bytes: &[u8]) {
        if bytes.is_empty() || self.shared.exit.get().is_some() {
            return;
        }
        let mut pending = lock(&self.shared.pending);
        let written = if pending.is_empty() {
            write_some(&self.pty, bytes)
        } else {
            0
        };
        if written < bytes.len() {
            pending.extend_from_slice(&bytes[written..]);
            drop(pending);
            self.poke();
        }
    }

    /// Resizes the terminal grid, then tells the child (`SIGWINCH`).
    pub fn resize(&self, cols: u16, rows: u16, px_w: u16, px_h: u16) -> io::Result<()> {
        lock(&self.shared.terminal).resize(cols, rows);
        self.pty.resize(cols, rows, px_w, px_h)
    }

    /// `false` once the child has exited and its output has been fed to the terminal.
    pub fn is_alive(&self) -> bool {
        self.shared.exit.get().is_none()
    }

    pub fn exit_status(&self) -> Option<ExitStatus> {
        self.shared.exit.get().copied()
    }

    pub fn pid(&self) -> u32 {
        self.pty.pid()
    }

    fn poke(&self) {
        // A full socket already holds an unconsumed poke, so errors are harmless.
        let _ = (&self.waker).write(&[0]);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.shared.shutdown.store(true, Ordering::Release);
        self.poke();
        if let Some(io) = self.io.take() {
            let _ = io.join();
        }
    }
}

/// Writes as much of `bytes` as the non-blocking master takes right now.
fn write_some(pty: &Pty, mut bytes: &[u8]) -> usize {
    let total = bytes.len();
    while !bytes.is_empty() {
        match pty.write(bytes) {
            Ok(0) | Err(_) => break,
            Ok(n) => bytes = &bytes[n..],
        }
    }
    total - bytes.len()
}

#[cfg(test)]
mod tests;
