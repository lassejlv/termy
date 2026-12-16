//! One server-owned engine session. A slow or absent display cannot stall its PTY.

use std::io;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use termy_engine::session::Update;
use termy_engine::{ColorScheme, Config, Session, SessionOptions, Terminal};

use crate::command::Open;
use crate::host::Signal;
use crate::layout::PaneId;
use crate::output::{Failure, Result};
use crate::wire;

pub struct Pane {
    pub session: u32,
    pub tab: u32,
    pub process: Session,
    pub grid: (u16, u16),
    history: usize,
    pub keep: bool,
    explicit_command: bool,
    pub return_to: Option<PaneId>,
    pub readers: usize,
    pub cwd: Option<PathBuf>,
    pub changes: Arc<Mutex<Changes>>,
}

impl Pane {
    pub fn spawn(
        (session, tab, id): (u32, u32, PaneId),
        open: &Open,
        size: (u16, u16),
        config: &Config,
        scheme: Option<ColorScheme>,
        wake: Sender<Signal>,
    ) -> Result<Self> {
        let mut options = SessionOptions::from_config(config, size.0, size.1);
        if let Some(path) = &open.cwd {
            if !path.is_absolute() || !path.is_dir() {
                return Err(Failure::invalid(format!(
                    "not a directory: {}",
                    path.display()
                )));
            }
            options.pty.cwd = Some(path.to_owned());
        }
        let cwd = options.pty.cwd.clone().or_else(|| {
            std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
        });
        options.pty.env.extend([
            ("TERMY_SESSION".into(), format!("s{session}")),
            ("TERMY_TAB".into(), format!("t{tab}")),
            ("TERMY_PANE".into(), format!("p{id}")),
        ]);
        let changes = Arc::new(Mutex::new(Changes::default()));
        let buffer = Arc::clone(&changes);
        let process = Session::spawn_observed(
            options,
            move || {
                let _ = wake.send(Signal::Output(id));
            },
            move |change| buffer.lock().expect("change buffer").record(change),
        )
        .map_err(|e| Failure::new("spawn_failed", format!("could not start terminal: {e}")))?;
        process.with_terminal(|t| {
            if let Some(scheme) = scheme {
                t.set_color_scheme(scheme);
            }
            t.set_font(&config.font.family, config.font.size);
        });
        let grid = Terminal::bounded_size(size.0, size.1);
        Ok(Self {
            session,
            tab,
            process,
            grid,
            history: config.scrollback.lines,
            keep: open.keep,
            explicit_command: !open.command.is_empty(),
            return_to: None,
            readers: 0,
            cwd,
            changes,
        })
    }

    pub fn directory(&self) -> Option<PathBuf> {
        self.process
            .with_terminal(|t| t.cwd().map(PathBuf::from))
            .or_else(|| self.cwd.clone())
    }

    pub fn running(&self) -> Option<String> {
        if self.process.exit_status().is_some()
            || self
                .process
                .with_terminal(|t| t.at_prompt() && t.last_command().is_some())
        {
            return None;
        }
        let foreground = self.process.foreground_pid().unwrap_or(self.process.pid());
        (self.explicit_command || foreground != self.process.pid()).then(|| {
            termy_engine::process_name(foreground).unwrap_or_else(|| "A program".to_owned())
        })
    }

    pub fn unattended(&self, terminal: &mut Terminal) {
        terminal.drain_events().for_each(drop);
        terminal.answer_clipboard_read(None);
        terminal.resize(self.grid.0, self.grid.1);
    }

    pub fn history_limit(&mut self, lines: usize) {
        if self.history == lines {
            return;
        }
        self.history = lines;
        self.process.with_terminal(|t| {
            t.set_scrollback_lines(lines);
            let mut changes = self.changes.lock().expect("change buffer");
            if changes.room(8) {
                wire::number(&mut changes.bytes, wire::HISTORY);
                wire::number(&mut changes.bytes, lines as u32);
            }
        });
    }

    pub fn write(&self, data: &[u8]) -> Result<()> {
        self.process.try_write(data).map_err(|e| match e.kind() {
            io::ErrorKind::BrokenPipe => Failure::new("exited", "pane's program has exited"),
            _ => Failure::new("input_full", "pane's input queue is full"),
        })
    }

    pub fn resize(&mut self, cols: u16, rows: u16, width: u16, height: u16) -> io::Result<()> {
        let (cols, rows) = Terminal::bounded_size(cols, rows);
        self.grid = (cols, rows);
        if width > 0 && height > 0 {
            self.process.with_terminal(|t| {
                t.set_cell_pixel_size(width / cols, height / rows);
            });
        }
        self.process.resize(cols, rows, width, height)
    }
}

/// Only changed bytes travel after a checkpoint. If a client falls behind, replace the
/// backlog with another checkpoint instead of keeping an unbounded log or losing bytes.
#[derive(Default)]
pub struct Changes {
    watch: Watch,
    burst: bool,
    bytes: Vec<u8>,
}

#[derive(Default, PartialEq, Eq)]
enum Watch {
    #[default]
    Refresh,
    Record,
    Projected,
}

impl Changes {
    fn room(&mut self, bytes: usize) -> bool {
        if self.watch == Watch::Projected {
            self.watch = Watch::Refresh;
        } else if self.watch == Watch::Record && self.bytes.len() + bytes > self.bytes.capacity() {
            self.watch = Watch::Refresh;
            self.burst = true;
        }
        self.watch == Watch::Record
    }

    fn record(&mut self, update: Update<'_>) {
        if self.watch != Watch::Record {
            if !matches!(update, Update::Compact) {
                self.watch = Watch::Refresh;
            }
            return;
        }
        match update {
            Update::Output(bytes) if self.room(4 + bytes.len()) => {
                wire::number(&mut self.bytes, bytes.len() as u32);
                self.bytes.extend_from_slice(bytes);
            }
            Update::Resize { cols, rows } if self.room(8) => {
                wire::number(&mut self.bytes, 0);
                self.bytes.extend(cols.to_le_bytes());
                self.bytes.extend(rows.to_le_bytes());
            }
            Update::Flush if self.room(8) => self.bytes.extend([0; 8]),
            Update::Compact if self.room(4) => wire::number(&mut self.bytes, wire::COMPACT),
            _ => self.watch = Watch::Refresh,
        }
    }

    #[cfg(target_os = "linux")]
    pub fn projected(&mut self) {
        self.watch = Watch::Projected;
    }

    pub fn stop(&mut self) {
        *self = Self::default();
    }

    pub fn pending(&self) -> bool {
        self.watch == Watch::Refresh || !self.bytes.is_empty()
    }

    pub fn take(&mut self, t: &Terminal, out: &mut Vec<u8>) -> bool {
        let capacity = if self.burst {
            wire::DELTA_LIMIT
        } else {
            128 * 1024 + 16
        };
        if self.watch != Watch::Record {
            self.bytes.clear();
            self.bytes.reserve_exact(capacity);
            *out = t.encode_snapshot();
            self.watch = Watch::Record;
            return true;
        }
        out.clear();
        if out.capacity() > wire::DELTA_LIMIT {
            *out = Vec::new();
        }
        out.reserve_exact(capacity);
        std::mem::swap(out, &mut self.bytes);
        false
    }
}
