//! A running terminal: a [`Pty`] child, the [`Terminal`] it draws into, and one IO thread
//! that moves bytes between them.
//!
//! IO never polls on a timer, so an idle session costs no CPU. The IO thread sleeps with a
//! timeout only for a held synchronized update (mode 2026), at most a second after the
//! program began it, and while old scrollback waits to be packed ([`Terminal::compact`],
//! once output goes quiet). On Unix one IO thread sleeps in `poll` on the pty master, a wake-up socket and the child-exit fd (pidfd / kqueue). On
//! Windows a reader thread blocks in `ReadFile` on the console output, and a control thread
//! waits on an input event and the process handle. Output is fed to the terminal in chunks of
//! up to 64 KiB per lock. The `wake` callback fires once when new output lands and is re-armed
//! when the consumer next calls [`Session::with_terminal`], so a renderer gets at most one
//! pending wake however fast the child writes. Input is written without blocking the caller:
//! what the pty does not take immediately is queued and flushed by the IO thread.

#[cfg(unix)]
mod io_unix;
#[cfg(windows)]
mod io_windows;

use std::io;
use std::process::ExitStatus;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

#[cfg(unix)]
use io_unix::Io;
#[cfg(windows)]
use io_windows::Io;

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
        let shell = &config.shell;
        let mut env = vec![
            ("TERM".to_owned(), shell.term.clone()),
            (
                "COLORTERM".to_owned(),
                shell.colorterm.clone().unwrap_or_default(),
            ),
            (
                "TERM_PROGRAM".to_owned(),
                shell.term_program.name().to_owned(),
            ),
        ];
        env.extend(shell.env.iter().cloned());
        let windows_shell = cfg!(windows)
            .then(|| shell.windows_shell.program())
            .flatten();
        let cwd = match &shell.working_dir {
            Some(dir) => Some(expand_home(dir)),
            None => match shell.working_dir_fallback {
                crate::config::WorkingDirFallback::Home => None,
                crate::config::WorkingDirFallback::Process => std::env::current_dir().ok(),
            },
        };
        let mut pty = PtyOptions {
            program: shell.program.clone().or(windows_shell.map(str::to_owned)),
            args: shell.args.clone(),
            env,
            cwd,
            cols,
            rows,
        };
        if config.shell.integration {
            crate::shell_integration::apply(&mut pty, config.shell.integration_features);
        }
        SessionOptions {
            pty,
            terminal: config.terminal_options(cols, rows),
        }
    }
}

/// `~` or `~/...` under `$HOME` (`%USERPROFILE%` on Windows).
fn expand_home(dir: &str) -> std::path::PathBuf {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    match (dir.strip_prefix('~'), home) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            std::path::PathBuf::from(home).join(rest.trim_start_matches(['/', '\\']))
        }
        _ => dir.into(),
    }
}

pub struct Session {
    resize_lock: Mutex<()>,
    shared: Arc<Shared>,
    pty: Arc<Pty>,
    io: Io,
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
    pending: Mutex<std::collections::VecDeque<u8>>,
    /// A wake was delivered and the consumer has not looked at the terminal since.
    woken: AtomicBool,
    exit: OnceLock<ExitStatus>,
    shutdown: AtomicBool,
    compaction: Compaction,
    /// [`Session::set_output_tap`]; `tapped` says whether one is set without locking it.
    tap: Mutex<Option<OutputTap>>,
    tapped: AtomicBool,
    observer: Option<Observer>,
}

/// Sees the program's raw output, see [`Session::set_output_tap`].
pub type OutputTap = Box<dyn FnMut(&[u8]) + Send>;

/// A change ordered with respect to [`Session::with_terminal`] checkpoints.
#[derive(Clone, Copy, Debug)]
pub enum Update<'a> {
    Output(&'a [u8]),
    Resize {
        cols: u16,
        rows: u16,
    },
    /// A held update timed out without further PTY bytes.
    Flush,
    /// The output burst ended and the owning terminal finished packing its history.
    Compact,
    /// A decoded or file-backed image, or the final program state. Resynchronize
    /// from a checkpoint rather than repeating external IO on a display.
    Checkpoint,
}

type Observer = Box<dyn Fn(Update<'_>) + Send + Sync>;

/// Replies to the child's queries are dropped while this much input is already queued
/// for it, so a program that floods queries without reading its input cannot grow the
/// queue without bound.
const MAX_PENDING_REPLIES: usize = 16 << 20;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Session {
    /// Starts the child and the IO thread. `wake` runs on the IO thread whenever the terminal
    /// changed and the previous wake has been consumed, and once more when the child exits.
    /// The pty gets the terminal's size, clamped to `Terminal::MAX_SIZE`; `opts.pty.cols` and
    /// `rows` are overridden so the two always agree.
    pub fn spawn(opts: SessionOptions, wake: impl Fn() + Send + 'static) -> io::Result<Session> {
        Self::start(opts, wake, None)
    }

    /// Starts a session with an ordered feed for a second view of its terminal. Unlike
    /// [`Self::set_output_tap`], `observe` runs under the terminal lock, after each change.
    /// Only append to a buffer here; never block on IO or call back into the session.
    pub fn spawn_observed(
        opts: SessionOptions,
        wake: impl Fn() + Send + 'static,
        observe: impl Fn(Update<'_>) + Send + Sync + 'static,
    ) -> io::Result<Session> {
        Self::start(opts, wake, Some(Box::new(observe)))
    }

    fn start(
        mut opts: SessionOptions,
        wake: impl Fn() + Send + 'static,
        observer: Option<Observer>,
    ) -> io::Result<Session> {
        let terminal = Terminal::new(opts.terminal);
        (opts.pty.cols, opts.pty.rows) = (terminal.cols(), terminal.rows());
        let pty = Arc::new(Pty::spawn(&opts.pty)?);
        let shared = Arc::new(Shared {
            terminal: Mutex::new(terminal),
            pending: Mutex::default(),
            woken: AtomicBool::new(false),
            exit: OnceLock::new(),
            shutdown: AtomicBool::new(false),
            compaction: Compaction::default(),
            tap: Mutex::new(None),
            tapped: AtomicBool::new(false),
            observer,
        });
        let io = Io::start(&shared, &pty, Box::new(wake))?;
        Ok(Session {
            shared,
            pty,
            io,
            resize_lock: Mutex::new(()),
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

    /// Receives raw PTY output in read order before parsing, including control sequences.
    /// The callback runs on the IO thread without the terminal lock. Keep it short and
    /// don't change the tap or drop the session from it. Chunks need not align with events.
    ///
    /// Replacing or removing (`None`) the tap waits for any running callback. Call this
    /// outside [`Self::with_terminal`]. Without a tap the IO thread only tests a flag.
    pub fn set_output_tap(&self, tap: Option<OutputTap>) {
        let mut slot = lock(&self.shared.tap);
        self.shared.tapped.store(tap.is_some(), Ordering::Release);
        let old = std::mem::replace(&mut *slot, tap);
        drop(slot);
        drop(old);
    }

    /// Runs `f` with the terminal locked and re-arms the wake callback. Replies `f` caused
    /// (such as [`Terminal::answer_clipboard_read`]) are sent to the child afterwards.
    pub fn with_terminal<R>(&self, f: impl FnOnce(&mut Terminal) -> R) -> R {
        self.shared.woken.store(false, Ordering::Release);
        let (result, reply, poke) = {
            let mut terminal = lock(&self.shared.terminal);
            let result = f(&mut terminal);
            (
                result,
                terminal.take_output(),
                self.compaction_due(&mut terminal),
            )
        };
        if poke {
            self.io.poke();
        }
        if let Some(reply) = reply {
            let _ = self.try_write(&reply);
        }
        result
    }

    /// Sends `bytes` to the child. Never blocks on the pty: whatever it does not accept now is
    /// queued and written by the IO thread as the child reads.
    pub fn write(&self, bytes: &[u8]) {
        let _ = self.enqueue(bytes, usize::MAX);
    }

    /// Like [`Self::write`], rejecting all bytes if the child has exited or accepting them
    /// could take the input backlog past 16 MiB.
    pub fn try_write(&self, bytes: &[u8]) -> io::Result<()> {
        self.enqueue(bytes, MAX_PENDING_REPLIES)
    }

    fn enqueue(&self, bytes: &[u8], limit: usize) -> io::Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        let mut pending = lock(&self.shared.pending);
        if self.shared.exit.get().is_some() {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        if bytes.len() > limit.saturating_sub(pending.len()) {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let written = if pending.is_empty() {
            self.io.write_now(&self.pty, bytes)
        } else {
            0
        };
        if written < bytes.len() {
            pending.extend(&bytes[written..]);
            drop(pending);
            self.io.poke();
        }
        Ok(())
    }

    /// Resizes the terminal grid, then the pty (`SIGWINCH` on Unix) to the grid's size,
    /// which is clamped to `Terminal::MAX_SIZE`.
    pub fn resize(&self, cols: u16, rows: u16, px_w: u16, px_h: u16) -> io::Result<()> {
        let _transaction = lock(&self.resize_lock);
        let (cols, rows, reply, poke) = {
            let mut terminal = lock(&self.shared.terminal);
            terminal.resize(cols, rows);
            if let Some(observe) = &self.shared.observer {
                observe(Update::Resize {
                    cols: terminal.cols(),
                    rows: terminal.rows(),
                });
            }
            let poke = self.compaction_due(&mut terminal);
            (
                terminal.cols(),
                terminal.rows(),
                terminal.take_output(),
                poke,
            )
        };
        if poke {
            self.io.poke();
        }
        self.pty.resize(cols, rows, px_w, px_h)?;
        // An in-band size report (mode 2048) follows the resize the pty now has.
        if let Some(reply) = reply {
            let _ = self.try_write(&reply);
        }
        Ok(())
    }

    /// After the caller read or resized the terminal, which may leave unpacked lines to pack:
    /// whether the IO thread must wake up to pack them. Once it has stopped (the child
    /// exited, its scrollback already packed), they are packed here.
    fn compaction_due(&self, terminal: &mut Terminal) -> bool {
        if self.shared.exit.get().is_some() {
            terminal.compact(usize::MAX);
            return false;
        }
        self.shared.compaction.arm(terminal)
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

    /// The process group in the foreground of the terminal: `pid()` while the shell waits at
    /// a prompt, another while a program it started runs. None where the platform can't say.
    pub fn foreground_pid(&self) -> Option<u32> {
        self.pty.foreground_pid()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.shared.shutdown.store(true, Ordering::Release);
        self.io.stop(&self.pty);
    }
}

/// Feeds child output to the terminal and fires the wake if it is armed. Returns whether the
/// IO side has new work: a reply the terminal queued in `pending`, or packing to wait for.
fn feed(shared: &Shared, bytes: &[u8], wake: &dyn Fn()) -> bool {
    if shared.tapped.load(Ordering::Acquire)
        && let Some(tap) = lock(&shared.tap).as_mut()
    {
        tap(bytes);
    }
    let (reply, pack) = {
        let mut terminal = lock(&shared.terminal);
        let mut rest = bytes;
        while !rest.is_empty() {
            let (taken, upload) = terminal.feed_part(rest, true);
            let chunk = &rest[..taken];
            rest = &rest[taken..];
            if let Some(upload) = upload {
                drop(terminal);
                let decoded = upload.prepare();
                terminal = lock(&shared.terminal);
                terminal.commit_upload(decoded);
                if let Some(observe) = &shared.observer {
                    terminal.took_image_file();
                    observe(Update::Checkpoint);
                }
            } else if let Some(observe) = &shared.observer {
                if terminal.took_image_file() {
                    observe(Update::Checkpoint);
                } else if !chunk.is_empty() {
                    observe(Update::Output(chunk));
                }
            }
        }
        (terminal.take_output(), shared.compaction.fed(&terminal))
    };
    if let Some(reply) = &reply {
        let mut pending = lock(&shared.pending);
        if reply.len() <= MAX_PENDING_REPLIES.saturating_sub(pending.len()) {
            pending.extend(reply);
        }
    }
    if !shared.woken.swap(true, Ordering::AcqRel) {
        wake();
    }
    reply.is_some() || pack
}

/// Shows a held synchronized update (mode 2026) whose deadline passed, queues the replies it
/// caused and wakes. Returns whether there are replies to send.
fn commit_sync(shared: &Shared, wake: &dyn Fn()) -> bool {
    let reply = {
        let mut terminal = lock(&shared.terminal);
        if !terminal.commit_sync_if_due(std::time::Instant::now()) {
            return false;
        }
        if let Some(observe) = &shared.observer {
            observe(if terminal.took_image_file() {
                Update::Checkpoint
            } else {
                Update::Flush
            });
        }
        terminal.take_output()
    };
    if let Some(reply) = &reply {
        let mut pending = lock(&shared.pending);
        if reply.len() <= MAX_PENDING_REPLIES.saturating_sub(pending.len()) {
            pending.extend(reply);
        }
    }
    if !shared.woken.swap(true, Ordering::AcqRel) {
        wake();
    }
    reply.is_some()
}

/// How long until a held synchronized update must be shown; `None` while none is held.
fn sync_timeout(shared: &Shared) -> Option<std::time::Duration> {
    let deadline = lock(&shared.terminal).sync_deadline()?;
    Some(deadline.saturating_duration_since(std::time::Instant::now()))
}

/// How long the IO thread may sleep without output: until a held update's deadline, or one
/// quiet wait while scrollback waits to be packed; without a timeout otherwise.
fn io_timeout(shared: &Shared) -> Option<std::time::Duration> {
    match (sync_timeout(shared), shared.compaction.timeout()) {
        (Some(sync), Some(quiet)) => Some(sync.min(quiet)),
        (sync, quiet) => sync.or(quiet),
    }
}

/// Packs what is left of the scrollback, publishes the exit (after all output has been fed)
/// and wakes one last time.
fn finish(shared: &Shared, status: ExitStatus, wake: &dyn Fn()) {
    while lock(&shared.terminal).compact(Compaction::BATCH) {}
    {
        let mut terminal = lock(&shared.terminal);
        terminal.program_exited();
        if let Some(observe) = &shared.observer {
            observe(Update::Checkpoint);
        }
    }
    let _ = shared.exit.set(status);
    lock(&shared.pending).clear();
    shared.woken.store(true, Ordering::Release);
    wake();
}

type Wake = Box<dyn Fn() + Send>;

/// When old scrollback is packed: on the IO thread, once two [`Compaction::QUIET`] waits in a
/// row passed without output, [`Compaction::BATCH`] lines per terminal lock. Changed only
/// under the terminal lock.
#[derive(Default)]
struct Compaction(AtomicU8);

impl Compaction {
    const QUIET: Duration = Duration::from_millis(1);
    const BATCH: usize = 1024;
    /// No work (the default).
    const NONE: u8 = 0;
    /// Work waits; output (or the caller) touched the terminal since the last quiet wait.
    const BUSY: u8 = 1;
    /// Work waits; the last wait passed without output.
    const STILL: u8 = 2;

    /// Notes output fed to `terminal`; true when no work waited before, so an IO thread
    /// sleeping without a timeout must wake up to start waiting for quiet.
    fn fed(&self, terminal: &Terminal) -> bool {
        terminal.needs_compaction() && self.0.swap(Self::BUSY, Ordering::Relaxed) == Self::NONE
    }

    /// Notes work the caller left in `terminal`; true when the IO thread must wake up to
    /// start waiting for quiet.
    fn arm(&self, terminal: &Terminal) -> bool {
        terminal.needs_compaction()
            && self
                .0
                .compare_exchange(Self::NONE, Self::BUSY, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
    }

    /// How long the IO thread may sleep without output: forever unless work waits.
    fn timeout(&self) -> Option<Duration> {
        (self.0.load(Ordering::Relaxed) != Self::NONE).then_some(Self::QUIET)
    }
}

/// A [`Compaction::QUIET`] wait passed without output: packs a batch if the one before did too.
fn quiet(shared: &Shared, wake: &dyn Fn()) {
    let mut terminal = lock(&shared.terminal);
    let state = &shared.compaction.0;
    match state.load(Ordering::Relaxed) {
        Compaction::BUSY => state.store(Compaction::STILL, Ordering::Relaxed),
        Compaction::STILL if !terminal.compact(Compaction::BATCH) => {
            state.store(Compaction::NONE, Ordering::Relaxed);
            if let Some(observe) = &shared.observer {
                observe(Update::Compact);
                drop(terminal);
                if !shared.woken.swap(true, Ordering::AcqRel) {
                    wake();
                }
            }
        }
        _ => {}
    }
}

#[cfg(all(test, unix))]
mod tests;
#[cfg(all(test, windows))]
mod windows_tests;
