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
    pub keep: bool,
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
            keep: open.keep,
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

    pub fn unattended(&self, terminal: &mut Terminal) {
        terminal.drain_events().for_each(drop);
        terminal.answer_clipboard_read(None);
        terminal.resize(self.grid.0, self.grid.1);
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
    watching: bool,
    bytes: Vec<u8>,
}

impl Changes {
    const LIMIT: usize = 4 << 20;

    fn record(&mut self, update: Update<'_>) {
        if !self.watching {
            return;
        }
        match update {
            Update::Output(bytes) => {
                wire::number(&mut self.bytes, bytes.len() as u32);
                self.bytes.extend(bytes);
            }
            Update::Resize { cols, rows } => {
                wire::number(&mut self.bytes, 0);
                self.bytes.extend(cols.to_le_bytes());
                self.bytes.extend(rows.to_le_bytes());
            }
            Update::Flush => self.bytes.extend([0; 8]),
            Update::Checkpoint => self.stop(),
        }
        if self.bytes.len() > Self::LIMIT {
            self.stop();
        }
    }

    pub fn stop(&mut self) {
        *self = Self::default();
    }

    pub fn pending(&self) -> bool {
        !self.watching || !self.bytes.is_empty()
    }

    pub fn take(&mut self, t: &Terminal, out: &mut Vec<u8>) -> bool {
        if !self.watching {
            *out = t.encode_snapshot();
            self.watching = true;
            return true;
        }
        out.clear();
        if out.capacity() > Self::LIMIT {
            *out = Vec::new();
        }
        std::mem::swap(out, &mut self.bytes);
        false
    }
}
