//! Synchronized output, DEC mode 2026, buffered in the engine as Termy's previous engine
//! did: once a program sets the mode, its output is held as bytes (never a copy of the screen)
//! until it resets the mode, sends RIS, fills [`MAX_SYNC_BYTES`], or [`SYNC_TIMEOUT`] passes
//! without a new begin; then the held bytes are parsed at once. Whoever reads the screen sees
//! the frame before the update or after it, never half of one. A second parser scans the held
//! bytes for the end, so a split escape sequence or string ends it exactly where the screen
//! parser would.

use std::time::{Duration, Instant};

use super::Terminal;
use super::handler::Handler;
use super::osc::{number, split_once};
use crate::parser::{Params, Parser, Perform};

/// Most bytes held; an update this large is shown at once.
pub(super) const MAX_SYNC_BYTES: usize = 2 << 20;
/// How long an update may wait for its end after its last begin.
pub(super) const SYNC_TIMEOUT: Duration = Duration::from_millis(150);
/// Repeated begins extend the wait, but never past this from the first: a program can't keep
/// the screen frozen.
const SYNC_MAX_HOLD: Duration = Duration::from_secs(1);
/// The held bytes' buffer is kept between updates up to this size.
const RETAINED_SYNC_BYTES: usize = 64 << 10;

#[derive(Default)]
pub(super) struct SyncUpdate {
    scanner: Parser,
    marker: Marker,
    bytes: Vec<u8>,
    deadline: Option<Instant>,
    started: Option<Instant>,
    /// The screen parser should stop: an update began in what it is parsing.
    pause: bool,
    /// The held bytes are being parsed: a begin among them doesn't start another update.
    replaying: bool,
}

checkpoint!(SyncUpdate {
    scanner,
    marker,
    bytes,
    deadline,
    started,
    pause,
    replaying
});

impl std::fmt::Debug for SyncUpdate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SyncUpdate")
            .field("bytes", &self.bytes.len())
            .field("deadline", &self.deadline)
            .finish_non_exhaustive()
    }
}

/// Finds where a held update ends: its end, RIS, or a query. A program that asks something
/// mid-update and waits for the answer would otherwise stall until the timeout, so a query
/// shows what came before it, is answered, and the rest of the update is held again.
#[derive(Default)]
struct Marker {
    saved_sync: Option<bool>,
    ended: bool,
    begun: bool,
    query: bool,
    /// A DECRQSS, XTGETTCAP or XTGETXRES string is open; its end is a query.
    dcs_query: bool,
    preload: crate::image::Preload,
    defer: bool,
}

checkpoint!(Marker {
    saved_sync,
    ended,
    begun,
    query,
    dcs_query
} skip {preload,defer});

impl Perform for Marker {
    fn print(&mut self, _: char) {}
    fn print_ascii(&mut self, _: &[u8]) {}
    fn execute(&mut self, _: u8) {}

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], ignore: bool, action: u8) {
        if ignore {
            return;
        }
        let first = params.get(0).unwrap_or(0);
        self.query |= match (intermediates, action) {
            ([] | [b'?'], b'n') | ([] | [b'>' | b'='], b'c') => true,
            ([b'$'] | [b'?', b'$'], b'p') | ([b'?'], b'u' | b'm' | b'S') | ([b'>'], b'q') => true,
            ([], b'x') => first <= 1,
            ([b'$'], b'w') => matches!(first, 1 | 2),
            ([b'*'], b'y')
            | ([b'#'], b'|' | b'R' | b'S')
            | ([b'"'], b'v')
            | ([b'&'], b'u')
            | ([b'>'], b'g')
            | ([b'\''], b'|')
            | ([b'?'], b'e') => true,
            ([], b't') => matches!(first, 11 | 13..=16 | 18..=21),
            _ => false,
        };
        if intermediates == b"?" && params.iter().any(|p| p == [2026]) {
            match action {
                b'h' => self.begun = true,
                b'l' => self.ended = true,
                b's' => self.saved_sync = Some(true),
                b'r' => match self.saved_sync {
                    Some(true) => self.begun = true,
                    Some(false) => self.ended = true,
                    None => {}
                },
                _ => {}
            }
        }
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], ignore: bool, byte: u8) {
        if !ignore && intermediates.is_empty() {
            self.ended |= byte == b'c';
            self.query |= byte == b'Z';
        }
    }

    fn apc_dispatch(&mut self, data: &[u8]) {
        if self.defer {
            self.preload.apc(data);
        }
    }
    fn osc_dispatch(&mut self, data: &[u8], _: bool) {
        if self.defer {
            self.preload.osc(data);
        }
        let (command, rest) = split_once(data, b';');
        let metadata = || split_once(rest, b';').0.split(|&b| b == b':');
        self.query |= match number(command) {
            Some(4 | 5 | 10..=19) => rest.split(|&b| b == b';').any(|f| f == b"?"),
            Some(21) => rest.split(|&b| b == b';').any(|f| f.ends_with(b"=?")),
            Some(22 | 50) => rest.starts_with(b"?"),
            Some(52) => split_once(rest, b';').1 == b"?",
            Some(60..=62) => true,
            Some(99) => metadata().any(|f| matches!(f, b"p=?" | b"p=alive")),
            Some(1337) => matches!(
                split_once(rest, b'=').0,
                b"ReportCellSize" | b"ReportVariable"
            ),
            Some(5522) => metadata().any(|f| f == b"type=read"),
            Some(7501) => rest == b"?",
            _ => false,
        };
    }

    fn hook(&mut self, _: &Params, intermediates: &[u8], ignore: bool, action: u8) {
        self.dcs_query = !ignore
            && matches!(
                (intermediates, action),
                ([b'$'], b'q') | ([b'+'], b'q' | b'Q')
            );
    }

    fn unhook(&mut self) {
        self.query |= std::mem::take(&mut self.dcs_query);
    }

    fn paused(&mut self) -> bool {
        self.ended || self.query
    }
}

impl Terminal {
    /// Mode 2026 was set: hold what follows, unless it is the held bytes being parsed.
    pub(super) fn begin_sync(&mut self) {
        if self.sync.replaying || self.sync.deadline.is_some() {
            return;
        }
        let now = Instant::now();
        self.hold_from(now, now);
        self.sync.pause = true;
    }

    fn hold_from(&mut self, now: Instant, started: Instant) {
        let sync = &mut self.sync;
        sync.bytes.clear();
        sync.scanner = Parser::new();
        sync.scanner.set_utf8(self.utf8);
        sync.marker = Marker {
            saved_sync: self
                .saved_modes
                .iter()
                .find(|(mode, _)| *mode == 2026)
                .map(|(_, on)| *on),
            ..Marker::default()
        };
        let limit = started + SYNC_MAX_HOLD;
        (sync.deadline, sync.started) = (
            Some((now + SYNC_TIMEOUT).min(limit.max(now))),
            Some(started),
        );
    }

    /// For the screen parser: stop after the sequence that began an update.
    pub(super) fn take_sync_pause(&mut self) -> bool {
        std::mem::take(&mut self.sync.pause)
    }

    pub(super) fn holding_sync(&self) -> bool {
        self.sync.deadline.is_some()
    }

    /// Holds bytes of an update and shows it when it ends (or asks something); returns how
    /// many bytes it took, up to and including that sequence.
    pub(super) fn hold_sync(&mut self, bytes: &[u8], defer: bool) -> usize {
        let sync = &mut self.sync;
        let room = bytes.len().min(MAX_SYNC_BYTES - sync.bytes.len());
        let marker = &mut sync.marker;
        (marker.begun, marker.ended, marker.query) = (false, false, false);
        marker.defer = defer;
        let taken = sync.scanner.advance(marker, &bytes[..room]);
        sync.bytes.extend_from_slice(&bytes[..taken]);
        let (begun, ended, query) = (marker.begun, marker.ended, marker.query);
        let now = Instant::now();
        if begun && !ended {
            let limit = sync.started.map_or(now, |s| s + SYNC_MAX_HOLD);
            sync.deadline = Some((now + SYNC_TIMEOUT).min(limit.max(now)));
        }
        if ended || query || sync.bytes.len() == MAX_SYNC_BYTES {
            if defer && !sync.marker.preload.is_empty() {
                let queue = std::mem::take(&mut sync.marker.preload);
                self.graphics.pending = Some(Box::new(crate::image::Decode::batch(
                    queue,
                    self.graphics.limit(),
                )));
            } else {
                self.complete_batch();
            }
        }
        taken
    }

    pub(super) fn complete_batch(&mut self) {
        let marker = &self.sync.marker;
        let resume = marker.query && !marker.ended;
        let started = self.sync.started;
        self.commit_sync();
        if resume
            && self.modes.sync_output
            && let Some(started) = started
        {
            self.hold_from(Instant::now(), started);
        }
    }

    /// Parses the held update.
    pub(super) fn commit_sync(&mut self) {
        if self.sync.deadline.take().is_none() {
            return;
        }
        self.sync.started = None;
        self.sync.marker.preload = Default::default();
        let bytes = std::mem::take(&mut self.sync.bytes);
        self.invalidate_content();
        self.sync.replaying = true;
        let mut parser = std::mem::take(&mut self.parser);
        parser.advance(&mut Handler(self), &bytes);
        self.parser = parser;
        self.sync.replaying = false;
        self.graphics.ready = Default::default();
        let mut bytes = bytes;
        bytes.clear();
        bytes.shrink_to(RETAINED_SYNC_BYTES);
        self.sync.bytes = bytes;
    }

    /// When a held synchronized update (mode 2026) must be shown even without its end: wake
    /// up then and call [`Terminal::commit_sync_if_due`]. `None` while nothing is held.
    pub fn sync_deadline(&self) -> Option<Instant> {
        self.sync.deadline
    }

    /// Shows a held update whose deadline passed; returns whether it did.
    pub fn commit_sync_if_due(&mut self, now: Instant) -> bool {
        self.sync.deadline.is_some_and(|d| now >= d) && self.flush_sync()
    }

    /// Shows a held update now (an embedder's own hold limit, a screenshot); returns whether
    /// one was held.
    pub fn flush_sync(&mut self) -> bool {
        if !self.holding_sync() {
            return false;
        }
        self.commit_sync();
        self.flush_cluster();
        true
    }
}
