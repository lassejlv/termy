//! `[general] show_debug_overlay`: frames a second, frame time, CPU and memory in the window's
//! top right corner, sampled once a second. Off, nothing is measured: the frame hook returns
//! at its first check and no timer runs.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rune::{El, FrameEncoded, FrameOutcome, TextStyle, col, text};

use crate::app::Term;
use crate::colors::{color, mix};
use crate::platform::stats;

/// Some window shows the overlay, so frames are counted.
static ON: AtomicBool = AtomicBool::new(false);

/// Frames drawn since the last sample: how many, and the time from the start of each to its
/// encoding.
#[derive(Clone, Copy, Default)]
struct Frames {
    count: u32,
    busy: Duration,
    worst: Duration,
}

thread_local! {
    /// Per window key: windows share the UI thread.
    static FRAMES: RefCell<Vec<(String, Frames)>> = const { RefCell::new(Vec::new()) };
}

/// The window's frame hook (`App::on_frame_encoded`): counts drawn frames while some window
/// shows the overlay.
pub fn frame(f: &FrameEncoded) {
    if !ON.load(Ordering::Relaxed) || f.outcome() != FrameOutcome::Drawn {
        return;
    }
    let key = f.window().unwrap_or("main");
    let took = f
        .started()
        .map_or(Duration::ZERO, |s| f.at().saturating_duration_since(s));
    FRAMES.with_borrow_mut(|all| {
        let at = match all.iter().position(|(k, _)| k == key) {
            Some(at) => at,
            None => {
                all.push((key.to_owned(), Frames::default()));
                all.len() - 1
            }
        };
        let frames = &mut all[at].1;
        frames.count += 1;
        frames.busy += took;
        frames.worst = frames.worst.max(took);
    });
}

fn take(key: &str) -> Frames {
    FRAMES.with_borrow_mut(|all| {
        all.iter_mut()
            .find(|(k, _)| k == key)
            .map_or_else(Frames::default, |(_, f)| std::mem::take(f))
    })
}

/// The last second's figures.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sample {
    pub fps: f64,
    /// Mean and longest frame time, in milliseconds.
    pub frame_ms: f64,
    pub worst_ms: f64,
    /// Percent of one core.
    pub cpu: f64,
    pub memory: Option<u64>,
}

impl Sample {
    pub fn lines(&self) -> [String; 4] {
        let memory = self.memory.map_or_else(
            || "–".into(),
            |b| format!("{:.0} MB", b as f64 / 1_048_576.0),
        );
        [
            format!("{:.0} fps", self.fps),
            format!("Frame {:.1} ms, max {:.1}", self.frame_ms, self.worst_ms),
            format!("CPU {:.1}%", self.cpu),
            format!("Memory {memory}"),
        ]
    }
}

/// Samples taken once a second while the overlay shows.
#[derive(Default)]
pub struct Meter {
    /// When the current second began, and the process's CPU time then.
    since: Option<(f64, Option<Duration>)>,
    pub sample: Sample,
}

impl Meter {
    /// Takes a sample once a second has passed; returns whether it did, and when the next is
    /// due.
    fn tick(&mut self, key: &str, now: f64) -> (bool, f64) {
        let cpu = stats::cpu_time();
        let Some((start, cpu_then)) = self.since else {
            take(key);
            self.since = Some((now, cpu));
            return (false, 1.0);
        };
        let span = now - start;
        if span < 1.0 {
            return (false, 1.0 - span);
        }
        let frames = take(key);
        let n = f64::from(frames.count.max(1));
        let used = match (cpu, cpu_then) {
            (Some(now), Some(then)) => now.saturating_sub(then).as_secs_f64(),
            _ => 0.0,
        };
        self.sample = Sample {
            fps: f64::from(frames.count) / span,
            frame_ms: frames.busy.as_secs_f64() * 1000.0 / n,
            worst_ms: frames.worst.as_secs_f64() * 1000.0,
            cpu: used / span * 100.0,
            memory: stats::memory(),
        };
        self.since = Some((now, cpu));
        (true, 1.0)
    }
}

impl Term {
    /// Starts, steps or stops the overlay as the config says. Returns whether it changed.
    pub fn debug_overlay(&mut self, now: f64, tx: &mut rune::Tx) -> bool {
        if !self.config.general.show_debug_overlay {
            return self.extras.meter.take().is_some();
        }
        ON.store(true, Ordering::Relaxed);
        let key = self.extras.key.clone().unwrap_or_else(|| "main".into());
        let fresh = self.extras.meter.is_none();
        let meter = self.extras.meter.get_or_insert_with(Meter::default);
        let (sampled, next) = meter.tick(&key, now);
        tx.wake_after(Duration::from_secs_f64(next.max(0.05)));
        fresh || sampled
    }
}

/// The overlay: four quiet lines on a small raised panel in the top right of the panes.
pub fn view(s: &Term, meter: &Meter, top: f32) -> El {
    let theme = s.theme();
    let fg = color(theme.foreground);
    let style = TextStyle {
        size: 11.0,
        line_height: 15.0,
        ..s.metrics.style
    };
    let mut panel = col()
        .key("debug-overlay")
        .padding(8.0)
        .radius(8.0)
        .fill(color(mix(theme.background, theme.foreground, 0.06)).alpha(0.92))
        .shadow(4.0, 14.0, rune::Color::BLACK.alpha(0.22))
        .label("Debug overlay");
    for line in meter.sample.lines() {
        panel = panel.child(text(line).font(style).color(fg.alpha(0.82)));
    }
    rune::row()
        .key("debug-layer")
        .absolute(0.0, top + 8.0)
        .w_full()
        .px(8.0)
        .child(rune::spacer())
        .child(panel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sample_reads_as_four_lines() {
        let s = Sample {
            fps: 59.6,
            frame_ms: 1.234,
            worst_ms: 4.0,
            cpu: 3.25,
            memory: Some(212 * 1_048_576),
        };
        assert_eq!(
            s.lines(),
            [
                "60 fps".to_owned(),
                "Frame 1.2 ms, max 4.0".to_owned(),
                "CPU 3.2%".to_owned(),
                "Memory 212 MB".to_owned()
            ]
        );
        assert_eq!(Sample::default().lines()[3], "Memory –");
    }

    #[test]
    fn the_meter_samples_once_a_second() {
        let mut m = Meter::default();
        assert_eq!(m.tick("w", 10.0), (false, 1.0), "the first second starts");
        assert!(!m.tick("w", 10.4).0);
        let (sampled, next) = m.tick("w", 11.0);
        assert!(sampled && next == 1.0);
        assert!(m.sample.memory.is_some());
    }
}
