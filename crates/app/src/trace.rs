//! Opt-in measurements of a live window, for profiling: with `TERMY_TRACE=FILE`, each window
//! counts its frames, their CPU time (from the poll that starts a frame to the end of its
//! draw) and the longest wait between frames that showed new output while it streamed (gaps
//! over a second are idle time, not waiting), and times typed keys to the end of the draw of
//! the first frame that shows the shell's answer. It appends a summary to FILE when the shell
//! exits. Off, it costs one branch per frame.

use std::cell::RefCell;
use std::io::Write;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{LazyLock, OnceLock};
use std::time::{Duration, Instant};

use rune::App;

use crate::app::Term;

static PATH: LazyLock<Option<PathBuf>> =
    LazyLock::new(|| std::env::var_os("TERMY_TRACE").map(PathBuf::from));

pub type Shared = Rc<RefCell<Trace>>;

pub struct Trace {
    path: PathBuf,
    frames: u64,
    cpu: Vec<Duration>,
    longest_gap: Duration,
    /// When the last frame that showed new output was drawn.
    last_update: Option<Instant>,
    /// This frame's poll changed the screen.
    updated: bool,
    poll_at: Option<Instant>,
    /// A typed key waiting for the shell's answer to reach the screen.
    key_at: Option<Instant>,
    /// The key whose answer the frame being drawn shows.
    echo: Option<Instant>,
    latency: Vec<Duration>,
}

/// When `main` began, for `TERMY_STARTUP`.
static START: OnceLock<Instant> = OnceLock::new();

/// Marks the start of `main`.
pub fn started() {
    START.get_or_init(Instant::now);
}

/// With `TERMY_STARTUP` set, reports the first frame on stderr: how long after `main` began it
/// was presented. Startup benchmarks (`scripts/startup-bench.sh`) wait for this line.
pub fn first_frame() {
    if std::env::var_os("TERMY_STARTUP").is_some()
        && let Some(start) = START.get()
    {
        let ms = start.elapsed().as_secs_f64() * 1e3;
        eprintln!("termy: first frame {ms:.1} ms after main");
    }
}

/// A trace for a new window, when `TERMY_TRACE` asks for one.
pub fn new() -> Option<Shared> {
    let path = PATH.clone()?;
    Some(Rc::new(RefCell::new(Trace {
        path,
        frames: 0,
        cpu: Vec::new(),
        longest_gap: Duration::ZERO,
        last_update: None,
        updated: false,
        poll_at: None,
        key_at: None,
        echo: None,
        latency: Vec::new(),
    })))
}

/// The window hooks that feed `trace`.
pub fn hooks(app: App<Term>, trace: Option<&Shared>) -> App<Term> {
    let Some(trace) = trace else {
        return app;
    };
    let trace = trace.clone();
    app.on_frame_drawn(move |_| trace.borrow_mut().drawn())
}

impl Trace {
    pub fn poll(&mut self) {
        self.poll_at = Some(Instant::now());
    }

    pub fn key(&mut self) {
        self.key_at.get_or_insert_with(Instant::now);
    }

    /// The screen changed in this frame's poll.
    pub fn changed(&mut self) {
        self.updated = true;
        if let Some(key) = self.key_at.take() {
            self.echo = Some(key);
        }
    }

    fn drawn(&mut self) {
        let now = Instant::now();
        self.frames += 1;
        if let Some(start) = self.poll_at.take() {
            self.cpu.push(now - start);
        }
        if std::mem::take(&mut self.updated)
            && let Some(gap) = self.last_update.replace(now).map(|last| now - last)
            && gap < Duration::from_secs(1)
        {
            self.longest_gap = self.longest_gap.max(gap);
        }
        if let Some(key) = self.echo.take() {
            self.latency.push(now - key);
        }
    }
}

impl Trace {
    /// Appends the summary to the trace file.
    pub fn write(&mut self) {
        let ms = |d: Duration| d.as_secs_f64() * 1e3;
        let stats = |v: &mut Vec<Duration>| {
            v.sort_unstable();
            match (v.first(), v.last()) {
                (Some(_), Some(&max)) => format!(
                    "n {} p50 {:.2} ms p95 {:.2} ms max {:.2} ms",
                    v.len(),
                    ms(v[v.len() / 2]),
                    ms(v[v.len() * 95 / 100]),
                    ms(max)
                ),
                _ => "n 0".to_owned(),
            }
        };
        let line = format!(
            "frames {} longest_update_gap {:.2} ms frame_cpu {} key_to_frame {}\n",
            self.frames,
            ms(self.longest_gap),
            stats(&mut self.cpu),
            stats(&mut self.latency)
        );
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path);
        if let Ok(mut file) = file {
            let _ = file.write_all(line.as_bytes());
        }
    }
}
