#![cfg_attr(not(unix), allow(dead_code))]

use super::super::types::{TmuxControlError, TmuxNotification};
use flume::{Sender, TrySendError};
use std::collections::VecDeque;

pub const NOTIFICATION_COALESCER_OUTPUT_BYTES_BOUND: usize = 512 * 1024;

#[derive(Debug)]
pub struct NotificationCoalescer {
    queued: VecDeque<TmuxNotification>,
    has_refresh_queued: bool,
    has_warning_queued: bool,
    queued_output_bytes: usize,
    max_output_bytes: usize,
}

impl Default for NotificationCoalescer {
    fn default() -> Self {
        Self::with_output_byte_limit(NOTIFICATION_COALESCER_OUTPUT_BYTES_BOUND)
    }
}

impl NotificationCoalescer {
    pub fn with_output_byte_limit(max_output_bytes: usize) -> Self {
        Self {
            queued: VecDeque::new(),
            has_refresh_queued: false,
            has_warning_queued: false,
            queued_output_bytes: 0,
            max_output_bytes,
        }
    }

    fn queue_refresh_if_missing(&mut self) {
        if !self.has_refresh_queued {
            self.has_refresh_queued = true;
            self.queued.push_back(TmuxNotification::NeedsRefresh);
        }
    }

    fn queue_backpressure_warning_if_missing(&mut self, dropped_bytes: usize) {
        if self.has_warning_queued {
            return;
        }

        self.has_warning_queued = true;
        self.queued.push_back(TmuxNotification::Warning(format!(
            "tmux output backlog exceeded {} bytes; discarded {} stale byte(s)",
            self.max_output_bytes, dropped_bytes
        )));
    }

    fn drop_oldest_output_chunk(&mut self) -> Option<usize> {
        let output_index = self
            .queued
            .iter()
            .position(|notification| matches!(notification, TmuxNotification::Output { .. }))?;
        let removed = self.queued.remove(output_index)?;
        match removed {
            TmuxNotification::Output { pane_id, bytes } => {
                let dropped = bytes.len();
                self.queued_output_bytes = self.queued_output_bytes.saturating_sub(dropped);
                self.queued.insert(
                    output_index,
                    TmuxNotification::OutputLost {
                        pane_id: Some(pane_id),
                    },
                );
                Some(dropped)
            }
            _ => None,
        }
    }

    fn handle_output_backpressure(&mut self, dropped_bytes: usize) {
        self.queue_backpressure_warning_if_missing(dropped_bytes);
    }

    fn collapse_for_notification_backpressure(&mut self) {
        // The app-side notification channel overflowed, which means the UI
        // consumer is behind. We no longer know which pane streams are intact.
        self.queued.clear();
        self.has_refresh_queued = false;
        self.has_warning_queued = false;
        self.queued_output_bytes = 0;
        self.queued
            .push_back(TmuxNotification::OutputLost { pane_id: None });
    }

    pub fn push(&mut self, notification: TmuxNotification) {
        match notification {
            TmuxNotification::NeedsRefresh => {
                self.queue_refresh_if_missing();
            }
            TmuxNotification::Output { pane_id, bytes } => {
                if bytes.is_empty() {
                    return;
                }

                let Some(mut queued_output_bytes) =
                    self.queued_output_bytes.checked_add(bytes.len())
                else {
                    self.queued.push_back(TmuxNotification::OutputLost {
                        pane_id: Some(pane_id),
                    });
                    self.handle_output_backpressure(bytes.len());
                    return;
                };

                if queued_output_bytes > self.max_output_bytes {
                    let mut bytes_to_free =
                        queued_output_bytes.saturating_sub(self.max_output_bytes);
                    while bytes_to_free > 0 {
                        let Some(dropped) = self.drop_oldest_output_chunk() else {
                            break;
                        };
                        self.handle_output_backpressure(dropped);
                        bytes_to_free = bytes_to_free.saturating_sub(dropped);
                    }

                    let Some(next_queued_output_bytes) =
                        self.queued_output_bytes.checked_add(bytes.len())
                    else {
                        self.queued.push_back(TmuxNotification::OutputLost {
                            pane_id: Some(pane_id),
                        });
                        self.handle_output_backpressure(bytes.len());
                        return;
                    };
                    queued_output_bytes = next_queued_output_bytes;

                    if queued_output_bytes > self.max_output_bytes {
                        self.queued.push_back(TmuxNotification::OutputLost {
                            pane_id: Some(pane_id),
                        });
                        self.handle_output_backpressure(bytes.len());
                        return;
                    }
                }

                if let Some(TmuxNotification::Output {
                    pane_id: tail_pane_id,
                    bytes: tail_bytes,
                }) = self.queued.back_mut()
                    && *tail_pane_id == pane_id
                {
                    tail_bytes.extend_from_slice(&bytes);
                    self.queued_output_bytes = queued_output_bytes;
                    return;
                }

                self.queued
                    .push_back(TmuxNotification::Output { pane_id, bytes });
                self.queued_output_bytes = queued_output_bytes;
            }
            cutover @ (TmuxNotification::OutputLost { .. }
            | TmuxNotification::PaneRecovered { .. }) => {
                self.queued.push_back(cutover);
            }
            TmuxNotification::Warning(message) => {
                if !self.has_warning_queued {
                    self.has_warning_queued = true;
                    self.queued.push_back(TmuxNotification::Warning(message));
                }
            }
            subscription @ TmuxNotification::SubscriptionChanged { .. } => {
                // Subscription updates are low-volume (tmux caps each subscription
                // at ~1/sec) and a later value cannot be reconstructed from an
                // earlier one, so enqueue in order rather than coalescing.
                //
                // They are best-effort: `collapse_for_notification_backpressure`
                // clears the whole backlog (including pending subscription
                // updates) and forces one refresh when the UI channel overflows.
                // Consumers must therefore treat a session-wide `OutputLost` as the signal to
                // reconcile subscription-derived state from a fresh snapshot.
                self.queued.push_back(subscription);
            }
            TmuxNotification::Exit(reason) => {
                // Exit is terminal for the UI client. Drop stale backlog so the
                // consumer sees one deterministic shutdown signal.
                self.queued.clear();
                self.has_refresh_queued = false;
                self.has_warning_queued = false;
                self.queued_output_bytes = 0;
                self.queued.push_back(TmuxNotification::Exit(reason));
            }
        }
    }

    pub fn pop_next(&mut self) -> Option<TmuxNotification> {
        let notification = self.queued.pop_front()?;
        match &notification {
            TmuxNotification::NeedsRefresh => {
                self.has_refresh_queued = false;
            }
            TmuxNotification::Output { bytes, .. } => {
                self.queued_output_bytes = self.queued_output_bytes.saturating_sub(bytes.len());
            }
            TmuxNotification::Warning(_) => {
                self.has_warning_queued = false;
            }
            _ => {}
        }
        Some(notification)
    }

    pub fn drain(&mut self) -> Vec<TmuxNotification> {
        let mut drained = Vec::with_capacity(self.queued.len());
        while let Some(notification) = self.pop_next() {
            drained.push(notification);
        }
        drained
    }
}

fn try_send_notification(
    notifications_tx: &Sender<TmuxNotification>,
    notification: TmuxNotification,
) -> std::result::Result<(), TrySendNotificationError> {
    match notifications_tx.try_send(notification) {
        Ok(()) => Ok(()),
        Err(TrySendError::Full(notification)) => Err(TrySendNotificationError::Full(notification)),
        Err(TrySendError::Disconnected(_)) => Err(TrySendNotificationError::Disconnected(
            TmuxControlError::channel("tmux notification channel is closed"),
        )),
    }
}

enum TrySendNotificationError {
    Full(TmuxNotification),
    Disconnected(TmuxControlError),
}

fn send_notification_blocking(
    notifications_tx: &Sender<TmuxNotification>,
    notification: TmuxNotification,
) -> std::result::Result<(), TmuxControlError> {
    notifications_tx
        .send(notification)
        .map_err(|_| TmuxControlError::channel("tmux notification channel is closed"))
}

pub fn signal_event_wakeup(event_wakeup_tx: Option<&Sender<()>>) {
    let Some(event_wakeup_tx) = event_wakeup_tx else {
        return;
    };

    match event_wakeup_tx.try_send(()) {
        Ok(()) | Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {}
    }
}

pub fn flush_notification_coalescer(
    coalescer: &mut NotificationCoalescer,
    notifications_tx: &Sender<TmuxNotification>,
    event_wakeup_tx: Option<&Sender<()>>,
) -> std::result::Result<(), TmuxControlError> {
    let mut sent_notifications = false;
    while let Some(notification) = coalescer.pop_next() {
        match try_send_notification(notifications_tx, notification) {
            Ok(()) => {
                sent_notifications = true;
            }
            Err(TrySendNotificationError::Full(notification)) => {
                let recovery_notification = match notification {
                    // Keep stream cutovers and shutdown in order even when the
                    // consumer has to free a slot for them.
                    cutover @ (TmuxNotification::Exit(_)
                    | TmuxNotification::PaneRecovered { .. }) => cutover,
                    notification => {
                        coalescer.collapse_for_notification_backpressure();
                        coalescer.pop_next().unwrap_or(notification)
                    }
                };
                signal_event_wakeup(event_wakeup_tx);
                // Once the UI drains one stale queued notification, force the
                // recovery signal through immediately so the worker cannot
                // strand shutdown or refresh state locally.
                send_notification_blocking(notifications_tx, recovery_notification)?;
                sent_notifications = true;
                break;
            }
            Err(TrySendNotificationError::Disconnected(error)) => return Err(error),
        }
    }
    if sent_notifications {
        signal_event_wakeup(event_wakeup_tx);
    }
    Ok(())
}

pub fn signal_fatal_exit(fatal_exit_tx: &Sender<Option<String>>, reason: Option<String>) {
    match fatal_exit_tx.try_send(reason) {
        Ok(()) | Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tmux_control_core::types::TmuxPaneCapture;

    #[test]
    fn notification_coalescer_collapses_redundant_refresh_events() {
        let mut c = NotificationCoalescer::default();
        c.push(TmuxNotification::NeedsRefresh);
        c.push(TmuxNotification::NeedsRefresh);

        let drained = c.drain();
        let refresh_count = drained
            .iter()
            .filter(|notification| matches!(notification, TmuxNotification::NeedsRefresh))
            .count();
        assert_eq!(refresh_count, 1);
    }

    #[test]
    fn notification_coalescer_merges_adjacent_output_bursts_per_pane() {
        let mut c = NotificationCoalescer::default();
        c.push(TmuxNotification::Output {
            pane_id: "%1".to_string(),
            bytes: b"hello".to_vec(),
        });
        c.push(TmuxNotification::Output {
            pane_id: "%1".to_string(),
            bytes: b" world".to_vec(),
        });
        c.push(TmuxNotification::Output {
            pane_id: "%2".to_string(),
            bytes: b"!".to_vec(),
        });

        let drained = c.drain();
        assert_eq!(
            drained,
            vec![
                TmuxNotification::Output {
                    pane_id: "%1".to_string(),
                    bytes: b"hello world".to_vec(),
                },
                TmuxNotification::Output {
                    pane_id: "%2".to_string(),
                    bytes: b"!".to_vec(),
                }
            ]
        );
    }

    #[test]
    fn dropped_pane_output_has_a_distinct_marker_before_later_output() {
        let mut coalescer = NotificationCoalescer::with_output_byte_limit(4);
        for (pane_id, text) in [("%1", b"old!"), ("%2", b"new!")] {
            coalescer.push(TmuxNotification::Output {
                pane_id: pane_id.to_string(),
                bytes: text.to_vec(),
            });
        }
        let notifications = coalescer.drain();
        assert!(
            matches!(
                notifications.first(),
                Some(TmuxNotification::OutputLost { pane_id: Some(id) }) if id == "%1"
            ),
            "a pane stream gap must not be mistaken for a metadata refresh"
        );
    }

    #[test]
    fn notification_coalescer_drops_stale_output_and_emits_warning_on_backpressure() {
        let mut c = NotificationCoalescer::with_output_byte_limit(4);
        c.push(TmuxNotification::Output {
            pane_id: "%1".to_string(),
            bytes: b"abcd".to_vec(),
        });

        c.push(TmuxNotification::Output {
            pane_id: "%2".to_string(),
            bytes: b"efgh".to_vec(),
        });

        let drained = c.drain();
        assert!(
            drained
                .iter()
                .any(|notification| matches!(notification, TmuxNotification::OutputLost { pane_id: Some(id) } if id == "%1")),
            "backpressure should identify the affected stream"
        );
        assert!(
            drained
                .iter()
                .any(|notification| matches!(notification, TmuxNotification::Warning(_))),
            "backpressure should emit an explicit warning"
        );
        assert!(
            drained.iter().any(|notification| matches!(
                notification,
                TmuxNotification::Output { pane_id, bytes }
                if pane_id == "%2" && bytes == b"efgh"
            )),
            "newest output burst should survive after stale-drop cutover"
        );
    }

    #[test]
    fn notification_coalescer_oversized_single_burst_emits_one_warning_and_one_gap() {
        let mut c = NotificationCoalescer::with_output_byte_limit(4);
        c.push(TmuxNotification::Output {
            pane_id: "%1".to_string(),
            bytes: b"abcdef".to_vec(),
        });

        let drained = c.drain();
        let gap_count = drained
            .iter()
            .filter(|notification| matches!(notification, TmuxNotification::OutputLost { pane_id: Some(id) } if id == "%1"))
            .count();
        let warning_count = drained
            .iter()
            .filter(|notification| matches!(notification, TmuxNotification::Warning(_)))
            .count();
        let output_count = drained
            .iter()
            .filter(|notification| matches!(notification, TmuxNotification::Output { .. }))
            .count();

        assert_eq!(gap_count, 1);
        assert_eq!(warning_count, 1);
        assert_eq!(output_count, 0);
    }

    #[test]
    fn notification_flush_signals_wakeup_when_notifications_are_enqueued() {
        let mut c = NotificationCoalescer::default();
        c.push(TmuxNotification::NeedsRefresh);

        let (notifications_tx, notifications_rx) = flume::bounded(4);
        let (event_wakeup_tx, event_wakeup_rx) = flume::bounded(1);

        flush_notification_coalescer(&mut c, &notifications_tx, Some(&event_wakeup_tx))
            .expect("flush should succeed");

        assert!(matches!(
            notifications_rx.try_recv(),
            Ok(TmuxNotification::NeedsRefresh)
        ));
        assert!(event_wakeup_rx.try_recv().is_ok());
    }

    #[test]
    fn notification_flush_skips_wakeup_when_no_notifications_are_enqueued() {
        let mut c = NotificationCoalescer::default();
        let (notifications_tx, _notifications_rx) = flume::bounded(4);
        let (event_wakeup_tx, event_wakeup_rx) = flume::bounded(1);

        flush_notification_coalescer(&mut c, &notifications_tx, Some(&event_wakeup_tx))
            .expect("flush should succeed");

        assert!(event_wakeup_rx.try_recv().is_err());
    }

    #[test]
    fn notification_flush_queue_overflow_reports_a_session_wide_gap() {
        let mut c = NotificationCoalescer::default();
        c.push(TmuxNotification::Output {
            pane_id: "%1".to_string(),
            bytes: b"bench".to_vec(),
        });

        let (notifications_tx, notifications_rx) = flume::bounded(0);
        let (event_wakeup_tx, event_wakeup_rx) = flume::bounded(1);

        let flush_thread = std::thread::spawn(move || {
            flush_notification_coalescer(&mut c, &notifications_tx, Some(&event_wakeup_tx))
                .expect("queue overflow should degrade instead of failing");
            c
        });

        event_wakeup_rx.recv().expect("recovery wakeup");
        assert!(matches!(
            notifications_rx.recv(),
            Ok(TmuxNotification::OutputLost { pane_id: None })
        ));
        let mut c = flush_thread.join().expect("flush thread should complete");
        assert!(
            c.drain().is_empty(),
            "recovery path should collapse to one session-wide gap"
        );
    }

    #[test]
    fn notification_flush_queue_overflow_preserves_exit_notification() {
        let mut c = NotificationCoalescer::default();
        c.push(TmuxNotification::Exit(Some("tmux exited".to_string())));

        let (notifications_tx, notifications_rx) = flume::bounded(0);
        let (event_wakeup_tx, event_wakeup_rx) = flume::bounded(1);

        let flush_thread = std::thread::spawn(move || {
            flush_notification_coalescer(&mut c, &notifications_tx, Some(&event_wakeup_tx))
                .expect("queue overflow should preserve exit");
            c
        });

        event_wakeup_rx.recv().expect("recovery wakeup");
        assert!(matches!(
            notifications_rx.recv(),
            Ok(TmuxNotification::Exit(Some(reason))) if reason == "tmux exited"
        ));
        let mut c = flush_thread.join().expect("flush thread should complete");
        assert!(
            c.drain().is_empty(),
            "exit recovery should not leave stale backlog"
        );
    }

    #[test]
    fn notification_flush_preserves_the_capture_cutover_when_the_queue_is_full() {
        let cutover = TmuxNotification::PaneRecovered {
            pane_id: "%1".into(),
            capture: Box::new(TmuxPaneCapture {
                viewport: "12 3 4 1 0".into(),
                contents: "base".into(),
                saved_screen: String::new(),
                pending_output: String::new(),
            }),
        };
        let mut coalescer = NotificationCoalescer::default();
        coalescer.push(cutover.clone());
        let (notifications_tx, notifications_rx) = flume::bounded(0);
        let (wakeup_tx, wakeup_rx) = flume::bounded(1);
        let writer = std::thread::spawn(move || {
            flush_notification_coalescer(&mut coalescer, &notifications_tx, Some(&wakeup_tx))
        });
        let timeout = std::time::Duration::from_secs(2);
        wakeup_rx.recv_timeout(timeout).expect("consumer wakeup");
        assert_eq!(notifications_rx.recv_timeout(timeout), Ok(cutover));
        writer
            .join()
            .expect("writer finishes")
            .expect("flush succeeds");
    }
}
