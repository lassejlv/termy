//! What programs say about their work. OSC 9;4 progress draws a bar along its tab and sets the
//! window's taskbar progress (`[window] progress_indicator`); a report lapses after 15 s
//! without another, as in Ghostty. OSC 7501 program status marks the tab (blocked, error,
//! done), counts the programs that need the person on the taskbar or Dock badge, and, while
//! the window is in the background, tells the person once per program and change, naming the
//! tab: the text is the program's, so the tab is how they know where it came from.

use std::time::Duration;

use rune::{Taskbar, TaskbarProgress, Tx};
use termy_engine::{BlockedKind, Progress, ProgressState, StatusState};

use crate::app::Term;
use crate::layout::PaneId;
use crate::reload::Notice;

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

    /// Pane `id`'s program status changed: its tab mark, the badge, and in the background a
    /// notice and attention request for a program that newly needs the person.
    pub fn status_changed(&mut self, id: PaneId, now: f64) {
        let tab = self.tabs.iter().position(|t| t.pane(id).is_some());
        let place = self.where_pane(id);
        let focused = self.focused;
        let Some(pane) = self.any_pane(id) else {
            return;
        };
        let read = pane.backend.with_terminal(|t| {
            let status = t.program_status();
            let records = status.records();
            let summary = records
                .iter()
                .map(|r| r.state())
                .max_by_key(|&s| urgency(s));
            let blocked = records
                .iter()
                .filter(|r| r.state() == StatusState::Blocked)
                .count();
            let urgent = records
                .iter()
                .filter(|r| matches!(r.state(), StatusState::Blocked | StatusState::Error))
                .max_by_key(|r| urgency(r.state()))
                .map(|r| {
                    let app = status.app(r).unwrap_or("A program");
                    let what = match (r.state(), r.kind()) {
                        (StatusState::Error, _) => "stopped with an error",
                        (_, Some(BlockedKind::Permission)) => "needs your permission",
                        (_, Some(BlockedKind::Question)) => "has a question",
                        (_, Some(BlockedKind::Auth)) => "needs you to sign in",
                        _ => "needs you",
                    };
                    let detail = r.title().or(r.msg()).unwrap_or_default();
                    (app.to_owned(), what, detail.to_owned())
                });
            (summary, blocked as u32, urgent)
        });
        let Some((summary, blocked, urgent)) = read else {
            return;
        };
        let was = pane.work.status;
        pane.work.status = summary;
        pane.work.blocked = blocked;
        let quiet = pane.work.notified.is_some_and(|at| now - at < NOTIFY_EVERY);
        let tell = !focused && was != summary && !quiet && tab.is_some();
        let notice = urgent.filter(|_| tell).map(|(app, what, detail)| {
            pane.work.notified = Some(now);
            let mut text = format!("{place}: {app} {what}");
            if !detail.is_empty() {
                text.push_str(": ");
                text.push_str(&detail);
            }
            text
        });
        if let Some(text) = notice {
            self.notice = Some(Notice {
                text: capitalize(&text),
                since: now,
                alert: true,
            });
            if let Some(window) = &self.window {
                window.flash(true);
            }
        }
        self.update_taskbar();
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
                .filter_map(|p| p.work.progress.map(|(p, _)| taskbar_progress(p.state)))
                .max_by_key(|p| match p {
                    TaskbarProgress::None => 0,
                    TaskbarProgress::Busy => 1,
                    TaskbarProgress::Paused => 2,
                    TaskbarProgress::Error => 3,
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

/// What a taskbar shows for a progress state: it has no percentages.
fn taskbar_progress(state: ProgressState) -> TaskbarProgress {
    match state {
        ProgressState::None => TaskbarProgress::None,
        ProgressState::Normal | ProgressState::Indeterminate => TaskbarProgress::Busy,
        ProgressState::Paused => TaskbarProgress::Paused,
        ProgressState::Error => TaskbarProgress::Error,
    }
}

/// `text` with its first letter upper case.
fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}
