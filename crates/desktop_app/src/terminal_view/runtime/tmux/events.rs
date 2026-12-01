use super::*;
use crate::terminal_ui::TmuxNotification;
use crate::terminal_view::runtime::TMUX_MOUSE_MODE_SUBSCRIPTION_NAME;
use std::collections::{BTreeMap, HashSet};
use std::time::{Duration, Instant};
use termy_core::tmux_control_core::{control::ControlCommandResult, types::TmuxControlError};

#[derive(Clone, Copy, PartialEq, Eq)]
enum PaneRecoveryState {
    Queued,
    Waiting,
    Failed,
}

struct PaneRecoveryRequest {
    pane_id: String,
    response: Option<flume::Receiver<Result<ControlCommandResult, TmuxControlError>>>,
}

#[derive(Default)]
pub(in crate::terminal_view::runtime) struct TmuxOutputRecovery {
    panes: BTreeMap<String, PaneRecoveryState>,
    request: Option<PaneRecoveryRequest>,
}

impl TmuxOutputRecovery {
    pub(super) fn is_dirty(&self, pane_id: &str) -> bool {
        self.panes.contains_key(pane_id)
    }

    fn mark_lost(&mut self, pane_id: String) {
        let state = self
            .panes
            .entry(pane_id)
            .or_insert(PaneRecoveryState::Queued);
        if *state == PaneRecoveryState::Failed {
            *state = PaneRecoveryState::Queued;
        }
    }

    fn finish(&mut self, pane_id: &str, result: anyhow::Result<()>) {
        if self
            .request
            .as_ref()
            .is_some_and(|request| request.pane_id == pane_id)
        {
            self.request = None;
        }
        if let Err(error) = result {
            self.panes
                .insert(pane_id.to_owned(), PaneRecoveryState::Failed);
            crate::ui::toast::warning(format!(
                "tmux pane {pane_id} could not be restored: {error}"
            ));
        } else {
            self.panes.remove(pane_id);
        }
    }
}

fn parse_tmux_mouse_mode_subscription(value: &str) -> Option<TmuxPaneMouseMode> {
    let [standard, button, any, sgr, utf8] = value.as_bytes() else {
        return None;
    };
    let flag = |value| match value {
        b'0' => Some(false),
        b'1' => Some(true),
        _ => None,
    };

    Some(TmuxPaneMouseMode {
        standard: flag(*standard)?,
        button: flag(*button)?,
        any: flag(*any)?,
        sgr: flag(*sgr)?,
        utf8: flag(*utf8)?,
    })
}

impl TerminalView {
    fn mark_tmux_output_loss(&mut self, mut affected: impl FnMut(&str) -> bool) -> bool {
        let Some(runtime) = self.runtime.as_tmux_mut() else {
            return false;
        };
        let mut redraw = false;
        for (index, tab) in self.session.tabs.iter_mut().enumerate() {
            for pane in &mut tab.panes {
                if affected(&pane.id) {
                    redraw |= !pane.degraded && index == self.session.active_tab;
                    pane.degraded = true;
                    runtime.output_recovery.mark_lost(pane.id.clone());
                }
            }
        }
        redraw
    }

    fn drive_tmux_output_recovery(&mut self) {
        if self.tmux_runtime().output_recovery.panes.is_empty()
            && self.tmux_runtime().output_recovery.request.is_none()
        {
            return;
        }
        let runtime = self.tmux_runtime_mut();
        let recovery = &mut runtime.output_recovery;
        if let Some(request) = recovery.request.as_mut() {
            let Some(response) = request.response.as_ref() else {
                return;
            };
            let failure = match response.try_recv() {
                Ok(Ok(_)) => {
                    request.response = None;
                    return;
                }
                Ok(Err(error)) => anyhow::Error::new(error),
                Err(flume::TryRecvError::Disconnected) => {
                    anyhow::anyhow!("control worker disconnected")
                }
                Err(flume::TryRecvError::Empty) => return,
            };
            let pane_id = request.pane_id.clone();
            let _ = runtime.client.resume_pane_output(&pane_id);
            recovery.finish(&pane_id, Err(failure));
        }

        let history = self
            .terminal_runtime
            .scrollback_history
            .max(self.inactive_tab_scrollback.unwrap_or_default());
        let current_panes = self
            .session
            .tabs
            .iter()
            .flat_map(|tab| &tab.panes)
            .map(|pane| pane.id.as_str())
            .collect::<HashSet<_>>();
        let Some(runtime) = self.runtime.as_tmux_mut() else {
            return;
        };
        let recovery = &mut runtime.output_recovery;
        recovery
            .panes
            .retain(|pane_id, _| current_panes.contains(pane_id.as_str()));
        if let Some((pane_id, state)) = recovery
            .panes
            .iter_mut()
            .find(|(_, state)| **state == PaneRecoveryState::Queued)
        {
            let pane_id = pane_id.clone();
            match runtime.client.request_pane_recovery(&pane_id, history) {
                Ok(response) => {
                    *state = PaneRecoveryState::Waiting;
                    recovery.request = Some(PaneRecoveryRequest {
                        pane_id,
                        response: Some(response),
                    });
                }
                Err(error) => {
                    recovery.finish(&pane_id, Err(error));
                    let _ = self.event_wakeup_tx.try_send(());
                }
            }
        }
    }

    pub(in crate::terminal_view) fn request_tmux_resize_convergence(
        &mut self,
        cols: u16,
        rows: u16,
    ) {
        self.tmux_runtime_mut()
            .resize_scheduler
            .request_resize(cols, rows);
        let _ = self.event_wakeup_tx.try_send(());
    }

    pub(in crate::terminal_view) fn clear_tmux_resize_convergence(&mut self) {
        let runtime = self.tmux_runtime_mut();
        runtime.resize_scheduler.clear();
        runtime.resize_wakeup_scheduled = false;
    }

    fn ensure_tmux_resize_convergence_wakeup(&mut self, cx: &mut Context<Self>) {
        if !self.runtime_uses_tmux() || !self.tmux_runtime().resize_scheduler.has_work() {
            return;
        }

        match self
            .tmux_runtime()
            .resize_scheduler
            .next_wakeup(Instant::now())
        {
            TmuxResizeWakeup::None => {}
            TmuxResizeWakeup::Immediate => {
                let _ = self.event_wakeup_tx.try_send(());
            }
            TmuxResizeWakeup::Delayed(delay) => {
                if self.tmux_runtime().resize_wakeup_scheduled {
                    return;
                }

                self.tmux_runtime_mut().resize_wakeup_scheduled = true;
                let wakeup_tx = self.event_wakeup_tx.clone();
                cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                    cx.background_executor().timer(delay).await;
                    let _ = cx.update(|cx| {
                        this.update(cx, |view, _cx| {
                            // The delayed callback can outlive tmux runtime; guard before any
                            // tmux_runtime_mut() access to avoid panicking after detach/exit.
                            if !view.runtime_uses_tmux() {
                                return;
                            }
                            let has_work = {
                                let runtime = view.tmux_runtime_mut();
                                runtime.resize_wakeup_scheduled = false;
                                runtime.resize_scheduler.has_work()
                            };
                            if has_work {
                                let _ = wakeup_tx.try_send(());
                            };
                        })
                    });
                })
                .detach();
            }
        }
    }

    pub(in crate::terminal_view) fn drive_tmux_resize_convergence(
        &mut self,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut should_redraw = false;
        if let Some(attempt) = self
            .tmux_runtime_mut()
            .resize_scheduler
            .claim_attempt(Instant::now())
        {
            match self.tmux_runtime().client.refresh_snapshot() {
                Ok(snapshot) => {
                    let converged =
                        Self::snapshot_matches_client_size(&snapshot, attempt.cols, attempt.rows);
                    self.apply_tmux_snapshot(snapshot);
                    should_redraw = true;
                    self.tmux_runtime_mut()
                        .resize_scheduler
                        .complete_attempt(Instant::now(), converged);
                }
                Err(error) => {
                    crate::ui::toast::error(format!("tmux sync failed: {error}"));
                    self.clear_tmux_resize_convergence();
                }
            }
        }

        self.ensure_tmux_resize_convergence_wakeup(cx);
        should_redraw
    }

    pub(in crate::terminal_view) fn schedule_tmux_title_refresh(&mut self) {
        self.tmux_runtime_mut().title_refresh_deadline =
            Some(Instant::now() + Duration::from_millis(TMUX_TITLE_REFRESH_DEBOUNCE_MS));
        let _ = self.event_wakeup_tx.try_send(());
    }

    fn ensure_tmux_title_refresh_wakeup(&mut self, cx: &mut Context<Self>) {
        if !self.runtime_uses_tmux()
            || self.tmux_runtime().title_refresh_deadline.is_none()
            || self.tmux_runtime().title_refresh_wakeup_scheduled
        {
            return;
        }

        self.tmux_runtime_mut().title_refresh_wakeup_scheduled = true;
        let wakeup_tx = self.event_wakeup_tx.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor()
                .timer(Duration::from_millis(TMUX_TITLE_REFRESH_DEBOUNCE_MS))
                .await;
            let _ = cx.update(|cx| {
                this.update(cx, |view, _cx| {
                    // Same safety rule as resize wakeups: this task can fire after runtime
                    // transitions back to native mode.
                    if !view.runtime_uses_tmux() {
                        return;
                    }
                    let has_deadline = {
                        let runtime = view.tmux_runtime_mut();
                        runtime.title_refresh_wakeup_scheduled = false;
                        runtime.title_refresh_deadline.is_some()
                    };
                    if has_deadline {
                        let _ = wakeup_tx.try_send(());
                    };
                })
            });
        })
        .detach();
    }

    fn tmux_snapshot_refresh_mode(
        needs_refresh: bool,
        title_refresh_deadline: Option<Instant>,
        now: Instant,
    ) -> TmuxSnapshotRefreshMode {
        if needs_refresh {
            return TmuxSnapshotRefreshMode::Immediate;
        }

        if title_refresh_deadline.is_some_and(|deadline| now >= deadline) {
            return TmuxSnapshotRefreshMode::Debounced;
        }

        TmuxSnapshotRefreshMode::None
    }

    pub(in crate::terminal_view) fn process_tmux_terminal_events(
        &mut self,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut should_redraw = false;
        let mut needs_refresh = false;
        let mut recover_new_panes = false;

        for notification in self.tmux_runtime().client.poll_notifications() {
            match notification {
                TmuxNotification::Output { pane_id, bytes } => {
                    if self.tmux_runtime().output_recovery.is_dirty(&pane_id) {
                        continue;
                    }
                    if let Some(terminal) = self.pane_terminal_by_id(&pane_id) {
                        terminal.feed_output(&bytes);
                        let replies = {
                            let mut clipboard_text = ClipboardTextCache::default();
                            let mut reply_host =
                                GpuiClipboardReplyHost::new(cx, &mut clipboard_text);
                            terminal.drain_kitty_clipboard_events(&mut reply_host)
                        };
                        for reply in replies {
                            let _ = self.tmux_send_input_to_pane(&pane_id, &reply);
                        }
                        should_redraw |= self
                            .active_tab_ref()
                            .is_some_and(|tab| tab.panes.iter().any(|pane| pane.id == pane_id));
                        if self.is_active_pane_id(&pane_id) {
                            self.schedule_tmux_title_refresh();
                        }
                    }
                }
                TmuxNotification::OutputLost {
                    pane_id: Some(pane_id),
                } => {
                    should_redraw |= self.mark_tmux_output_loss(|id| id == pane_id);
                    if !self.tmux_runtime().output_recovery.is_dirty(&pane_id) {
                        needs_refresh = true;
                        self.tmux_runtime_mut().output_recovery.mark_lost(pane_id);
                    }
                }
                TmuxNotification::OutputLost { pane_id: None } => {
                    needs_refresh = true;
                    recover_new_panes = true;
                    should_redraw |= self.mark_tmux_output_loss(|_| true);
                }
                TmuxNotification::PaneRecovered { pane_id, capture } => {
                    let result = self.replace_recovered_tmux_terminal(&pane_id, &capture);
                    should_redraw |= !matches!(result, Ok(false));
                    if matches!(result, Ok(true)) && self.is_active_pane_id(&pane_id) {
                        self.schedule_tmux_title_refresh();
                    }
                    self.tmux_runtime_mut()
                        .output_recovery
                        .finish(&pane_id, result.map(|_| ()));
                }
                TmuxNotification::NeedsRefresh => {
                    needs_refresh = true;
                }
                TmuxNotification::Warning(message) => {
                    crate::ui::toast::warning(message);
                    should_redraw = true;
                }
                TmuxNotification::SubscriptionChanged {
                    name, pane, value, ..
                } if name == TMUX_MOUSE_MODE_SUBSCRIPTION_NAME => {
                    if let Some(mode) = parse_tmux_mouse_mode_subscription(&value)
                        && let Some(pane) = self
                            .session
                            .tabs
                            .iter_mut()
                            .flat_map(|tab| tab.panes.iter_mut())
                            .find(|candidate| candidate.id == pane)
                    {
                        pane.tmux_mouse_mode = Some(mode);
                    }
                }
                TmuxNotification::SubscriptionChanged { .. } => {}
                TmuxNotification::Exit(reason) => {
                    let reason =
                        Some(reason.unwrap_or_else(|| "tmux control mode exited".to_string()));
                    return self.recover_from_tmux_runtime_exit(reason, cx);
                }
            }
        }

        self.ensure_tmux_title_refresh_wakeup(cx);
        let now = Instant::now();
        match Self::tmux_snapshot_refresh_mode(
            needs_refresh,
            self.tmux_runtime().title_refresh_deadline,
            now,
        ) {
            TmuxSnapshotRefreshMode::Immediate | TmuxSnapshotRefreshMode::Debounced => {
                {
                    let runtime = self.tmux_runtime_mut();
                    runtime.title_refresh_deadline = None;
                    runtime.title_refresh_wakeup_scheduled = false;
                }
                let old_panes = recover_new_panes.then(|| {
                    self.session
                        .tabs
                        .iter()
                        .flat_map(|tab| &tab.panes)
                        .map(|pane| pane.id.clone())
                        .collect::<HashSet<_>>()
                });
                if self.refresh_tmux_snapshot_if_changed() {
                    should_redraw = true;
                    if let Some(old_panes) = old_panes {
                        self.mark_tmux_output_loss(|id| !old_panes.contains(id));
                    }
                }
            }
            TmuxSnapshotRefreshMode::None => {}
        }

        if self.drive_tmux_resize_convergence(cx) {
            should_redraw = true;
        }

        self.drive_tmux_output_recovery();
        should_redraw
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tmux_mouse_mode_subscription_flags() {
        assert_eq!(
            parse_tmux_mouse_mode_subscription("00110"),
            Some(TmuxPaneMouseMode {
                standard: false,
                button: false,
                any: true,
                sgr: true,
                utf8: false,
            })
        );
        assert_eq!(
            parse_tmux_mouse_mode_subscription("00000"),
            Some(Default::default())
        );
        assert_eq!(parse_tmux_mouse_mode_subscription("0011"), None);
        assert_eq!(parse_tmux_mouse_mode_subscription("00x10"), None);
    }

    #[test]
    fn tmux_snapshot_refresh_mode_is_debounced_when_deadline_has_elapsed() {
        let now = Instant::now();
        let mode = TerminalView::tmux_snapshot_refresh_mode(
            false,
            Some(now - Duration::from_millis(1)),
            now,
        );
        assert_eq!(mode, TmuxSnapshotRefreshMode::Debounced);
    }

    #[test]
    fn tmux_snapshot_refresh_mode_is_none_when_deadline_has_not_elapsed() {
        let now = Instant::now();
        let mode = TerminalView::tmux_snapshot_refresh_mode(
            false,
            Some(now + Duration::from_millis(5)),
            now,
        );
        assert_eq!(mode, TmuxSnapshotRefreshMode::None);
    }

    #[test]
    fn tmux_snapshot_refresh_mode_prioritizes_immediate_refresh_over_debounce() {
        let now = Instant::now();
        let mode = TerminalView::tmux_snapshot_refresh_mode(
            true,
            Some(now - Duration::from_millis(1)),
            now,
        );
        assert_eq!(mode, TmuxSnapshotRefreshMode::Immediate);
    }
}
