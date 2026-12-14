//! ConEmu's OSC 9 sub-commands (<https://ghostty.org/docs/vt/osc/conemu>): progress
//! (9;4) and the working directory (9;9). The rest are ignored, never shown as
//! notifications.

use super::Terminal;
use super::event::Event;

/// What OSC 9;4 last said about the program's progress.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ProgressState {
    /// No progress to show.
    #[default]
    None,
    /// Running at `value` percent.
    Normal,
    /// Failed, at `value` percent.
    Error,
    /// Running, with no percentage.
    Indeterminate,
    /// Paused (or warning), at `value` percent.
    Paused,
}

checkpoint_enum!(ProgressState { 0 => None, 1 => Normal, 2 => Error, 3 => Indeterminate, 4 => Paused });

/// OSC 9;4 progress. The protocol has no lifetime: a program killed mid-way leaves its
/// progress behind, so embedders should let it lapse (Ghostty: about 15 s without an
/// update).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Progress {
    pub state: ProgressState,
    /// 0-100.
    pub value: u8,
}

checkpoint!(Progress { state, value });

impl Terminal {
    /// OSC 9 ; rest: `true` when `rest` was a ConEmu sub-command (1 to 12 then `;`).
    pub(super) fn osc_conemu(&mut self, rest: &[u8]) -> bool {
        let Some(semi) = rest.iter().position(|&b| b == b';') else {
            return false;
        };
        let command = match std::str::from_utf8(&rest[..semi]).map(str::parse::<u8>) {
            Ok(Ok(n @ 1..=12)) if rest[..semi].iter().all(u8::is_ascii_digit) => n,
            _ => return false,
        };
        let args = &rest[semi + 1..];
        match command {
            4 => self.set_progress(args),
            9 => {
                let path = args.strip_prefix(b"\"").and_then(|p| p.strip_suffix(b"\""));
                let path = path.unwrap_or(args);
                if !path.is_empty() {
                    let path = String::from_utf8_lossy(path).into_owned();
                    self.events.push(Event::Cwd(path));
                }
            }
            _ => {}
        }
        true
    }

    /// OSC 9 ; 4 ; state [; value]
    fn set_progress(&mut self, args: &[u8]) {
        let mut parts = args.split(|&b| b == b';');
        let number = |p: Option<&[u8]>| {
            let p =
                p.filter(|p| !p.is_empty() && p.len() <= 5 && p.iter().all(u8::is_ascii_digit))?;
            std::str::from_utf8(p).ok()?.parse::<u32>().ok()
        };
        let state = number(parts.next());
        let value = number(parts.next()).map(|v| v.min(100) as u8);
        let old = self.progress;
        let new = match state {
            Some(0) => Progress::default(),
            Some(1) => Progress {
                state: ProgressState::Normal,
                value: value.unwrap_or(0),
            },
            Some(2) => Progress {
                state: ProgressState::Error,
                value: value.unwrap_or(old.value),
            },
            Some(3) => Progress {
                state: ProgressState::Indeterminate,
                value: old.value,
            },
            Some(4) => Progress {
                state: ProgressState::Paused,
                value: value.unwrap_or(old.value),
            },
            _ => return,
        };
        if new != old {
            self.progress = new;
            self.events.push(Event::Progress(new));
            if new.state == ProgressState::None {
                self.session_status_progress_ended();
            }
        }
    }

    /// What OSC 9;4 last reported.
    pub fn progress(&self) -> Progress {
        self.progress
    }
}
