//! Shell integration: OSC 133 marks on rows, moving between prompts and
//! finding the last command's output, and OSC 9 / OSC 777 notifications.

use std::ops::Range;

use super::Terminal;
use super::event::Event;
use crate::grid::ShellMarks;
use crate::search::Direction;

/// Longest notification title or body kept, in bytes.
const MAX_NOTIFICATION: usize = 4096;

/// A command found through its OSC 133 marks, in absolute line numbers
/// (see [`Terminal::lines`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    /// The line its prompt starts on (OSC 133;A), if marked.
    pub prompt: Option<u64>,
    /// Its output: from the line OSC 133;C marked to the line OSC 133;D
    /// marked (included when the output ended mid-line); through the cursor
    /// line while it runs.
    pub output: Range<u64>,
    /// It finished (OSC 133;D).
    pub finished: bool,
    /// The exit status it finished with, if the shell sent one.
    pub exit: Option<u8>,
}

impl Terminal {
    /// OSC 133 ; L | A | N | P | B | I | C | D [; status] [; options]: marks the cursor row
    /// and follows the prompt (see `prompt.rs`).
    pub(super) fn osc_shell_mark(&mut self, rest: &[u8]) {
        let (command, options) = super::osc::split_once(rest, b';');
        let (marks, exit) = match command {
            b"L" => {
                self.fresh_line();
                return;
            }
            b"A" | b"N" => {
                self.fresh_line();
                (self.prompt_start(options, true), None)
            }
            b"P" => (self.prompt_start(options, false), None),
            b"B" | b"I" => {
                self.input_start(command == b"I");
                (ShellMarks::INPUT, None)
            }
            b"C" => {
                self.output_start(options);
                (ShellMarks::OUTPUT, None)
            }
            b"D" => {
                self.command_end();
                let at_start = self.cursor.x == 0 && !self.cursor.pending_wrap;
                let marks = if at_start {
                    ShellMarks::DONE.union(ShellMarks::DONE_AT_START)
                } else {
                    ShellMarks::DONE
                };
                (marks, exit_status(super::osc::split_once(options, b';').0))
            }
            _ => return,
        };
        if marks.is_empty() {
            return;
        }
        let y = self.cursor.y;
        self.grid.row_mut(y).add_marks(marks, exit);
        self.mark_row(y);
    }

    /// OSC 9 ; body (iTerm2), unless it is one of ConEmu's numbered commands.
    pub(super) fn osc_notify(&mut self, rest: &[u8]) {
        if !self.osc_conemu(rest) {
            self.notify(b"", rest);
        }
    }

    /// OSC 777 ; notify ; title ; body (urxvt).
    pub(super) fn osc_rxvt(&mut self, rest: &[u8]) {
        let mut parts = rest.splitn(3, |&b| b == b';');
        if parts.next() == Some(b"notify") {
            let title = parts.next().unwrap_or_default();
            self.notify(title, parts.next().unwrap_or_default());
        }
    }

    fn notify(&mut self, title: &[u8], body: &[u8]) {
        if title.is_empty() && body.is_empty() {
            return;
        }
        self.events.push(Event::Notification {
            title: super::osc::text_prefix(title, MAX_NOTIFICATION),
            body: super::osc::text_prefix(body, MAX_NOTIFICATION),
        });
    }

    /// The absolute line of the next prompt (OSC 133;A) or mark (OSC 1337
    /// SetMark) after line `from` toward newer lines, or of the previous one
    /// before it toward older lines, on the active screen; without `from`, from
    /// the oldest or the newest line.
    pub fn prompt_line(&self, from: Option<u64>, direction: Direction) -> Option<u64> {
        let (first, total) = (self.grid.first_line(), self.grid.total_lines());
        let index = |line: u64| line.saturating_sub(first).min(total as u64) as usize;
        let prompt = |&i: &usize| {
            let marks = self.grid.meta(i).marks();
            marks.contains(ShellMarks::PROMPT) || marks.contains(ShellMarks::BOOKMARK)
        };
        let found = match direction {
            Direction::Forward => {
                let start = from.map_or(0, |line| index(line.saturating_add(1)));
                (start..total).find(prompt)
            }
            Direction::Backward => {
                let end = from.map_or(total, index);
                (0..end).rev().find(prompt)
            }
        };
        found.map(|i| first + i as u64)
    }

    /// The most recent command that started output (OSC 133;C) on the active screen.
    pub fn last_command(&self) -> Option<Command> {
        let (first, total) = (self.grid.first_line(), self.grid.total_lines());
        let marks = |i: usize| self.grid.meta(i).marks();
        let output = (0..total)
            .rev()
            .find(|&i| marks(i).contains(ShellMarks::OUTPUT))?;
        let prompt = (0..=output)
            .rev()
            .find(|&i| marks(i).contains(ShellMarks::PROMPT));
        let done = (output..total).find(|&i| marks(i).contains(ShellMarks::DONE));
        let (end, exit) = match done {
            Some(d) if marks(d).contains(ShellMarks::DONE_AT_START) => {
                (d, self.grid.meta(d).exit_status())
            }
            Some(d) => (d + 1, self.grid.meta(d).exit_status()),
            None => (self.grid.history_len() + self.cursor.y as usize + 1, None),
        };
        Some(Command {
            prompt: prompt.map(|i| first + i as u64),
            output: first + output as u64..first + end.max(output) as u64,
            finished: done.is_some(),
            exit,
        })
    }
}

/// An OSC 133;D status: a decimal number, 255 for anything above or negative.
fn exit_status(digits: &[u8]) -> Option<u8> {
    let (negative, digits) = match digits {
        [b'-', rest @ ..] => (true, rest),
        _ => (false, digits),
    };
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let value = digits.iter().try_fold(0u32, |v, &d| {
        v.checked_mul(10)?.checked_add((d - b'0') as u32)
    });
    Some(match value {
        Some(v) if !negative && v < 255 => v as u8,
        _ => 255,
    })
}
