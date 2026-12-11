//! Semantic prompts beyond the row marks: OSC 133 as Per Bothner's proposal describes it, with
//! extensions for shell integration. Fresh lines, secondary prompts, clearing the prompt the
//! shell redraws after a resize, click-to-move in the command line, and the command line sent
//! with OSC 133;C.

use super::Terminal;
use crate::cell::{Cell, CellFlags};
use crate::grid::ShellMarks;
use crate::input::{Key, KeyEvent, Mods, encode_key};

/// Longest command line kept from OSC 133;C, in bytes.
const MAX_COMMAND_LINE: usize = 4096;
/// Most arrow keys one click sends.
const MAX_CLICK_MOVES: usize = 4096;

/// How the shell takes clicks in its command line (OSC 133;A `click_events`, `cl`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Click {
    #[default]
    Off,
    /// kitty's `click_events=1`: an SGR left-button press at the screen position.
    Events,
    /// `click_events=2`: the same with y counted from the top line of the current prompt.
    RelativeEvents,
    /// `cl=line`: left and right arrows within one line.
    Line,
    /// `cl=m`, `v` and `w`: left and right arrows across the command's lines.
    Lines,
}

/// What of its prompt the shell redraws after a resize (`redraw=0`, `1` or `last`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Redraw {
    #[default]
    All,
    Last,
    Never,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Prompt {
    /// After A, N, P, B or I and before C or D: the cursor is in the prompt or command line.
    active: bool,
    /// OSC 133;I: the command line ends with the line that starts at this absolute line.
    eol: Option<u64>,
    redraw: Redraw,
    click: Click,
    /// kitty's `special_key=1`: `CSI 1 u` and `CSI 1;1 u` move instead of the arrow keys.
    special_keys: bool,
    command_line: Option<String>,
}

impl Prompt {
    /// The options of a primary OSC 133;A or N, which replace the previous prompt's.
    fn set_options(&mut self, options: &[u8]) {
        self.redraw = match option(options, b"redraw") {
            Some(b"0") => Redraw::Never,
            Some(b"last") => Redraw::Last,
            _ => Redraw::All,
        };
        self.special_keys = option(options, b"special_key") == Some(b"1");
        self.click = match option(options, b"click_events") {
            Some(b"1") => Click::Events,
            Some(b"2") => Click::RelativeEvents,
            _ => match option(options, b"cl") {
                Some(b"line") => Click::Line,
                Some(b"m" | b"v" | b"w") => Click::Lines,
                _ => Click::Off,
            },
        };
    }
}

impl Terminal {
    /// OSC 133;L, and A and N before they mark: a new line unless the cursor is at the start
    /// of one.
    pub(super) fn fresh_line(&mut self) {
        let left = if self.cursor.x < self.margins.left {
            0
        } else {
            self.margins.left
        };
        if self.cursor.x != left || self.cursor.pending_wrap {
            self.carriage_return();
            self.index();
        }
    }

    /// OSC 133;A and N (`fresh`) or P: a prompt starts on the cursor row; returns its mark.
    pub(super) fn prompt_start(&mut self, options: &[u8], fresh: bool) -> ShellMarks {
        let kind = option(options, b"k");
        let primary = matches!(kind, None | Some(b"i"));
        if fresh {
            // A new prompt starts its own line: output that wrapped onto this row stays a line
            // of its own when the screen reflows.
            if self.cursor.x == 0 && self.cursor.y > 0 {
                self.grid.row_mut(self.cursor.y - 1).set_wrapped(false);
            }
            if primary {
                self.prompt.set_options(options);
            }
        }
        if primary {
            self.drop_running_status();
        }
        self.prompt.active = true;
        self.prompt.eol = None;
        match kind {
            None | Some(b"i") => ShellMarks::PROMPT,
            Some(b"s" | b"c") => ShellMarks::CONTINUATION,
            // k=r: a right-side prompt, on a row already marked.
            _ => ShellMarks::NONE,
        }
    }

    /// OSC 133;B, and I (`to_eol`): the command line starts.
    pub(super) fn input_start(&mut self, to_eol: bool) {
        self.prompt.active = true;
        self.prompt.eol = to_eol.then(|| self.screen_line(self.first_line_row(self.cursor.y)));
    }

    /// OSC 133;C: the command runs; kitty's `cmdline` and `cmdline_url` say what it is.
    pub(super) fn output_start(&mut self, options: &[u8]) {
        self.command_end();
        self.prompt.command_line = command_line(options);
    }

    /// OSC 133;D, and C.
    pub(super) fn command_end(&mut self) {
        self.prompt.active = false;
        self.prompt.eol = None;
    }

    /// The cursor is at a shell prompt or in its command line, on the primary screen: after
    /// OSC 133;A, P, B or I, before C or D (or, after I, the end of that line).
    pub fn at_prompt(&self) -> bool {
        !self.alt_active
            && self.prompt.active
            && self
                .prompt
                .eol
                .is_none_or(|line| self.screen_line(self.first_line_row(self.cursor.y)) <= line)
    }

    /// The command line the shell sent with the latest OSC 133;C (kitty's `cmdline` or
    /// `cmdline_url`), decoded, without control characters but newlines and tabs. It is the
    /// program's text: show it as plain text.
    pub fn command_line(&self) -> Option<&str> {
        self.prompt.command_line.as_deref()
    }

    /// A plain left click on absolute `line` (see [`Terminal::lines`]), column `col`. When the
    /// cursor is at a prompt whose shell takes clicks (OSC 133;A `click_events` or `cl`) and
    /// the click is on or below that prompt, queues what moves the shell's cursor there (an SGR
    /// mouse press, or arrow keys) and returns true: the click is then the shell's, not the
    /// start of a selection. Call it for a click released where it was pressed while mouse
    /// tracking is off.
    pub fn click_prompt(&mut self, line: u64, col: u16) -> bool {
        if self.prompt.click == Click::Off || !self.at_prompt() || !self.modes.cursor_visible {
            return false;
        }
        let Some(y) = line
            .checked_sub(self.screen_line(0))
            .filter(|&y| y < self.rows() as u64)
        else {
            return false;
        };
        let (y, x) = (y as u16, col.min(self.cols() - 1));
        match self.prompt_row(self.cursor.y, false) {
            Some(top) if y >= top => {
                if let Click::Events | Click::RelativeEvents = self.prompt.click {
                    let row = if self.prompt.click == Click::Events {
                        y
                    } else {
                        y - self.prompt_row(y, true).unwrap_or(top).max(top)
                    };
                    self.reply(format_args!("\x1b[<0;{};{}M", x + 1, row + 1));
                } else {
                    self.move_to_click(y, x);
                }
                true
            }
            _ => false,
        }
    }

    /// Before a resize: blanks the prompt the shell redraws, from its first row (or with
    /// `redraw=last` from the cursor's line) to the bottom, so the reflow neither rewraps it
    /// nor leaves the old copy behind, and keeps `cursor` within `cols` so its blank row stays
    /// one row. The rows keep their marks.
    pub(super) fn clear_prompt_for_redraw(&mut self, cols: u16, cursor: &mut (u16, u16)) {
        if !self.at_prompt() {
            return;
        }
        let start = match self.prompt.redraw {
            Redraw::Never => return,
            Redraw::Last => self.first_line_row(self.cursor.y),
            Redraw::All => match self.prompt_row(self.cursor.y, false) {
                Some(y) => y,
                None => return,
            },
        };
        let width = self.cols() as usize;
        for y in start..self.rows() {
            let mut row = self.grid.row_mut(y);
            row.erase(0, width, Cell::BLANK);
            row.set_wrapped(false);
            self.mark_row(y);
        }
        cursor.0 = cursor.0.min(cols - 1);
        self.cursor.pending_wrap = false;
    }

    /// After a resize: OSC 133;I's line is wherever the cursor's line went, if the cursor was
    /// on it.
    pub(super) fn prompt_resized(&mut self, was_at_prompt: bool) {
        if self.prompt.eol.is_some() {
            if was_at_prompt {
                self.prompt.eol = Some(self.screen_line(self.first_line_row(self.cursor.y)));
            } else {
                self.command_end();
            }
        }
    }

    /// Queues the arrow keys (or kitty's special keys) that move the shell's cursor to row `y`,
    /// column `x`.
    fn move_to_click(&mut self, y: u16, x: u16) {
        let moves = self.click_moves(y, x);
        let mut press = Vec::new();
        match (self.prompt.special_keys, moves < 0) {
            (true, true) => press.extend_from_slice(b"\x1b[1;1u"),
            (true, false) => press.extend_from_slice(b"\x1b[1u"),
            (false, left) => {
                let key = if left { Key::Left } else { Key::Right };
                encode_key(
                    &KeyEvent::new(key, Mods::NONE),
                    &self.input_modes(),
                    &mut press,
                );
            }
        }
        for _ in 0..moves.unsigned_abs().min(MAX_CLICK_MOVES) {
            self.reply_bytes(&press);
        }
    }

    /// Left (negative) or right presses from the cursor to row `y`, column `x`. With `cl=line`
    /// the target stays on the cursor's line.
    fn click_moves(&self, mut y: u16, mut x: u16) -> isize {
        let flags = self.grid.row(y).cell(x).flags();
        if flags.contains(CellFlags::WIDE_SPACER) && x > 0 {
            x -= 1;
        } else if flags.contains(CellFlags::WRAP_SPACER) && y + 1 < self.rows() {
            (y, x) = (y + 1, 0);
        }
        let cursor = (self.cursor.y, self.cursor.x);
        if self.prompt.click == Click::Line {
            let (start, end) = (self.first_line_row(cursor.0), self.last_line_row(cursor.0));
            if y < start {
                (y, x) = (start, 0);
            } else if y > end {
                (y, x) = (end, self.cols());
            }
        }
        let from = y.min(cursor.0);
        self.text_index(from, y, x) as isize - self.text_index(from, cursor.0, cursor.1) as isize
    }

    /// Characters of the command from the start of row `from` to row `y`, column `x`: each
    /// line break counts one, a wide character one, a line's leading empty cells none (fish
    /// indents continuation lines with them).
    fn text_index(&self, from: u16, y: u16, x: u16) -> usize {
        let before: usize = (from..y)
            .map(|r| self.row_chars(r, self.cols()) + usize::from(!self.grid.row(r).wrapped()))
            .sum();
        before + self.row_chars(y, x)
    }

    fn row_chars(&self, y: u16, x: u16) -> usize {
        let row = self.grid.row(y);
        let mut end = if row.wrapped() {
            row.cols() as usize
        } else {
            row.cells()
                .iter()
                .rposition(|c| !c.is_empty())
                .map_or(0, |i| i + 1)
        };
        if y == self.cursor.y {
            end = end.max(self.cursor.x as usize);
        }
        let end = end.min(x as usize);
        let continued = y > 0 && self.grid.row(y - 1).wrapped();
        let start = if continued {
            0
        } else {
            (0..end)
                .find(|&i| !row.cell(i as u16).is_empty())
                .unwrap_or(end)
        };
        (start..end)
            .filter(|&i| {
                let flags = row.cell(i as u16).flags();
                !flags.contains(CellFlags::WIDE_SPACER) && !flags.contains(CellFlags::WRAP_SPACER)
            })
            .count()
    }

    /// The row of the prompt at or above row `y`: the nearest primary prompt mark, or with
    /// `secondary` the nearest of either kind; none when command output starts first.
    fn prompt_row(&self, y: u16, secondary: bool) -> Option<u16> {
        for r in (0..=y).rev() {
            let marks = self.grid.row(r).marks();
            if marks.contains(ShellMarks::PROMPT)
                || secondary && marks.contains(ShellMarks::CONTINUATION)
            {
                return Some(r);
            }
            if marks.contains(ShellMarks::OUTPUT) {
                return None;
            }
        }
        None
    }

    /// The first row of the line (soft wraps joined) that row `y` is part of.
    pub(super) fn first_line_row(&self, mut y: u16) -> u16 {
        while y > 0 && self.grid.row(y - 1).wrapped() {
            y -= 1;
        }
        y
    }

    /// The last row of the line that row `y` is part of.
    fn last_line_row(&self, mut y: u16) -> u16 {
        while y + 1 < self.rows() && self.grid.row(y).wrapped() {
            y += 1;
        }
        y
    }

    /// Absolute line number of screen row `y`.
    fn screen_line(&self, y: u16) -> u64 {
        self.lines().end - self.rows() as u64 + y as u64
    }
}

/// The value of `key=value` in `;`-separated OSC 133 options.
fn option<'a>(options: &'a [u8], key: &[u8]) -> Option<&'a [u8]> {
    options
        .split(|&b| b == b';')
        .find_map(|o| o.strip_prefix(key)?.strip_prefix(b"="))
}

/// kitty's `cmdline=` (quoted as printf %q quotes, semicolons included) or `cmdline_url=`
/// (percent-encoded), the rest of the sequence.
fn command_line(options: &[u8]) -> Option<String> {
    let bytes = if let Some(quoted) = options.strip_prefix(b"cmdline=") {
        unquote(quoted)
    } else {
        super::osc::percent_decode(options.strip_prefix(b"cmdline_url=")?)
    };
    let mut text = String::new();
    for c in String::from_utf8_lossy(&bytes).chars() {
        if c.is_control() && c != '\n' && c != '\t' {
            continue;
        }
        if text.len() + c.len_utf8() > MAX_COMMAND_LINE {
            break;
        }
        text.push(c);
    }
    Some(text)
}

/// Undoes shell quoting: backslash escapes, '...' and bash's $'...'.
fn unquote(s: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        match (s[i], s.get(i + 1)) {
            (b'\\', Some(&c)) => {
                out.push(c);
                i += 2;
            }
            (b'\'', _) => {
                let end = s[i + 1..]
                    .iter()
                    .position(|&b| b == b'\'')
                    .map_or(s.len(), |p| i + 1 + p);
                out.extend_from_slice(&s[i + 1..end]);
                i = end + 1;
            }
            (b'$', Some(b'\'')) => i = ansi_c(s, i + 2, &mut out),
            (b, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    out
}

/// The body of bash's $'...' from `i`, just past the opening quote, into `out`; returns the
/// index past the closing quote.
fn ansi_c(s: &[u8], mut i: usize, out: &mut Vec<u8>) -> usize {
    while i < s.len() {
        match (s[i], s.get(i + 1)) {
            (b'\'', _) => return i + 1,
            (b'\\', Some(&c)) => {
                i += 2;
                let (radix, max) = match c {
                    b'x' => (16, 2),
                    b'0'..=b'7' => {
                        i -= 1;
                        (8, 3)
                    }
                    _ => (0, 0),
                };
                if radix == 0 {
                    out.push(match c {
                        b'n' => b'\n',
                        b't' => b'\t',
                        b'r' => b'\r',
                        b'e' | b'E' => 0x1b,
                        b'a' => 0x07,
                        b'b' => 0x08,
                        b'f' => 0x0c,
                        b'v' => 0x0b,
                        c => c,
                    });
                    continue;
                }
                let digits = s[i..]
                    .iter()
                    .take(max)
                    .take_while(|&&b| (b as char).is_digit(radix))
                    .count();
                let value = std::str::from_utf8(&s[i..i + digits])
                    .ok()
                    .and_then(|d| u32::from_str_radix(d, radix).ok());
                out.push(value.map_or(c, |v| v as u8));
                i += digits;
            }
            (b, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    i
}

crate::snapshot::tags!(Redraw { All, Last, Never });
crate::snapshot::tags!(Click {
    Off,
    Events,
    RelativeEvents,
    Line,
    Lines
});
crate::snapshot::record!(
    Prompt {
        active,
        eol,
        redraw,
        click,
        special_keys,
        command_line
    },
    |v| v
        .command_line
        .as_ref()
        .is_none_or(|s| s.len() <= MAX_COMMAND_LINE)
);
