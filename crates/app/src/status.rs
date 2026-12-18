//! What programs say about their work. OSC 9;4 progress draws a bar along its tab and sets the
//! window's taskbar progress (`[window] progress_indicator`); a report lapses after 15 s
//! without another, as in Ghostty. OSC 7501 program status marks the tab (blocked, error,
//! done) and counts the programs that need the person on the taskbar or Dock badge; nothing
//! shows in the window. In the background a program that newly needs the person, or failed,
//! makes the window ask for attention, at most every 10 s per pane.

use std::time::Duration;

use rune::{Taskbar, TaskbarProgress, Tx};
use termy_engine::{Progress, ProgressState, Rgb, StatusState};

use crate::app::Term;
use crate::layout::PaneId;

/// Seconds a progress report shows without another.
const PROGRESS_LAPSE: f64 = 15.0;
/// Least seconds between two background notices for one pane.
const NOTIFY_EVERY: f64 = 10.0;

/// A pane's reported work.
#[derive(Default)]
pub struct Work {
    /// OSC 9;4: the last report and when it came.
    pub progress: Option<(Progress, f64)>,
    /// OSC 7501: the most urgent state among the pane's records.
    pub status: Option<StatusState>,
    pub indicator: Option<Rgb>,
    pub title_color: Option<Rgb>,
    /// Records blocked on the person.
    pub blocked: u32,
    /// When the window last told the person about this pane.
    notified: Option<f64>,
}

/// How urgent a state is to the person: blocked first.
fn urgency(state: StatusState) -> u8 {
    match state {
        StatusState::Idle => 0,
        StatusState::Working => 1,
        StatusState::Done => 2,
        StatusState::Error => 3,
        StatusState::Blocked => 4,
    }
}

impl Term {
    /// Pane `id` reported progress at `now`.
    pub fn progress_reported(&mut self, id: PaneId, progress: Progress, now: f64) {
        if let Some(pane) = self.any_pane(id) {
            pane.work.progress = (progress.state != ProgressState::None).then_some((progress, now));
        }
        self.update_taskbar();
    }

    /// Drops progress reports older than `PROGRESS_LAPSE`, waking when the next one lapses.
    /// Returns whether any lapsed.
    pub fn progress_done(&mut self, now: f64, tx: &mut Tx) -> bool {
        let mut lapsed = false;
        let mut next = f64::INFINITY;
        for pane in self.tabs.iter_mut().flat_map(|t| &mut t.panes) {
            if let Some((_, since)) = pane.work.progress {
                let left = PROGRESS_LAPSE - (now - since);
                if left <= 0.0 {
                    pane.work.progress = None;
                    lapsed = true;
                } else {
                    next = next.min(left);
                }
            }
        }
        if next.is_finite() {
            tx.wake_after(Duration::from_secs_f64(next));
        }
        if lapsed {
            self.update_taskbar();
        }
        lapsed
    }

    /// Pane `id`'s program status changed: its tab's mark and the badge, and in the background
    /// an attention request for a program that newly needs the person or failed.
    pub fn status_changed(&mut self, id: PaneId, now: f64) {
        let focused = self.focused;
        let Some(pane) = self.any_pane(id) else {
            return;
        };
        let read = pane.backend.with_terminal(|t| {
            let records = t.program_status().records();
            let record = records.iter().max_by_key(|r| urgency(r.state()));
            let blocked = records
                .iter()
                .filter(|r| r.state() == StatusState::Blocked)
                .count();
            (
                record.map(|r| r.state()),
                blocked as u32,
                record.and_then(|r| r.indicator()),
                record.and_then(|r| r.title_color()),
            )
        });
        let Some((summary, blocked, indicator, title_color)) = read else {
            return;
        };
        let was = pane.work.status;
        pane.work.status = summary;
        pane.work.indicator = indicator;
        pane.work.title_color = title_color;
        pane.work.blocked = blocked;
        let urgent = matches!(summary, Some(StatusState::Blocked | StatusState::Error));
        let quiet = pane.work.notified.is_some_and(|at| now - at < NOTIFY_EVERY);
        let speak = !focused && urgent && was != summary && !quiet;
        if speak {
            pane.work.notified = Some(now);
            if let Some(window) = &self.window {
                window.flash(true);
            }
        }
        self.update_taskbar();
        if speak {
            self.post_status(id);
        }
    }

    /// The window's taskbar button (the Dock icon on macOS): the most pressing progress of any
    /// pane, and how many programs need the person.
    fn update_taskbar(&self) {
        let Some(window) = &self.window else {
            return;
        };
        let panes = || self.tabs.iter().flat_map(|t| &t.panes);
        let progress = if self.config.window.progress_indicator {
            panes()
                .filter_map(|p| {
                    p.work
                        .progress
                        .map(|(p, _)| taskbar_progress(p.state, p.value))
                })
                .max_by_key(|p| match p {
                    TaskbarProgress::None => (0, 0),
                    TaskbarProgress::Normal(percent) => (1, *percent),
                    TaskbarProgress::Busy => (2, 0),
                    TaskbarProgress::Paused => (3, 0),
                    TaskbarProgress::Error => (4, 0),
                })
                .unwrap_or_default()
        } else {
            TaskbarProgress::None
        };
        let blocked: u32 = panes().map(|p| p.work.blocked).sum();
        let description = match blocked {
            1 => "1 program needs you".to_owned(),
            n => format!("{n} programs need you"),
        };
        window.set_taskbar(
            Taskbar::new()
                .progress(progress)
                .badge(blocked, description),
        );
    }
}

/// What a taskbar shows for a progress state and its percent.
fn taskbar_progress(state: ProgressState, percent: u8) -> TaskbarProgress {
    match state {
        ProgressState::None => TaskbarProgress::None,
        ProgressState::Normal => TaskbarProgress::Normal(percent),
        ProgressState::Indeterminate => TaskbarProgress::Busy,
        ProgressState::Paused => TaskbarProgress::Paused,
        ProgressState::Error => TaskbarProgress::Error,
    }
}
