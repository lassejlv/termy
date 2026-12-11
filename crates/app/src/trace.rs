//! Opt-in measurements of a live window, for profiling: with `TERMY_TRACE=FILE`, each window
//! counts its frames, their CPU time (from the poll that starts a frame to the end of its
//! draw) and the longest gap between frames, and times typed keys to the presented frame that
//! first shows the shell's answer. It writes a summary to FILE when the window closes. Off, it
//! costs one branch per frame.

use std::cell::RefCell;
use std::io::Write;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::LazyLock;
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
    last_drawn: Option<Instant>,
    poll_at: Option<Instant>,
    /// A typed key waiting for the shell's answer to reach the screen.
    key_at: Option<Instant>,
    /// The key whose answer the frame being drawn shows.
    echo: Option<Instant>,
    /// The drawn frame that shows it, waiting to be presented.
    presenting: Option<Instant>,
    latency: Vec<Duration>,
}

/// A trace for a new window, when `TERMY_TRACE` asks for one.
pub fn new() -> Option<Shared> {
    let path = PATH.clone()?;
    Some(Rc::new(RefCell::new(Trace {
        path,
        frames: 0,
        cpu: Vec::new(),
        longest_gap: Duration::ZERO,
        last_drawn: None,
        poll_at: None,
        key_at: None,
        echo: None,
        presenting: None,
        latency: Vec::new(),
    })))
}

/// The window hooks that feed `trace`.
pub fn hooks(app: App<Term>, trace: Option<&Shared>) -> App<Term> {
    let Some(trace) = trace else {
        return app;
    };
    let (drawn, presented) = (trace.clone(), trace.clone());
    app.on_frame_drawn(move |_| drawn.borrow_mut().drawn())
        .on_frame_presented(move |p| {
            let mut t = presented.borrow_mut();
            if let (Some(key), Some(at)) = (t.presenting.take(), p.presented_at()) {
                t.latency.push(at.saturating_duration_since(key));
            }
        })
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
        if let Some(last) = self.last_drawn.replace(now) {
            self.longest_gap = self.longest_gap.max(now - last);
        }
        if let Some(key) = self.echo.take() {
            self.presenting = Some(key);
        }
    }
}

impl Drop for Trace {
    fn drop(&mut self) {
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
            "frames {} longest_gap {:.2} ms frame_cpu {} key_to_present {}\n",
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
