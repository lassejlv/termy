//! Compaction changes no line: a terminal that packs its scrollback at random points reads,
//! searches, reflows and evicts exactly like one that never does. `TERMY_FUZZ_ROUNDS` raises
//! the rounds. Unit tests keep a hot window of a few lines, so most history is packed.

use crate::search::{Case, Direction, Query};
use crate::{Terminal, TerminalOptions};

struct Rng(u64);

#[test]
fn narrow_reflow_retains_the_cursor_window_and_maps_discarded_anchors() {
    use super::{Grid, ShellMarks};
    use crate::{Cell, CellFlags, StyleId};
    let mut grid = Grid::new(12, 3, 2);
    for (y, text) in ["abcdefghijkl", "ABCDEFGHIJKL", "mnopqrstuvwx"]
        .iter()
        .enumerate()
    {
        let mut row = grid.row_mut(y as u16);
        for (cell, ch) in row.cells_mut(12).iter_mut().zip(text.chars()) {
            *cell = Cell::new(ch as u32, StyleId(0), CellFlags::EMPTY);
        }
    }
    grid.row_mut(1).add_marks(ShellMarks::PROMPT, None);
    let mut cursor = (4, 1);
    let mut anchors = [(0, 11), (1, 5), (2, 0)];
    grid.resize(2, 3, &mut cursor, true, &mut anchors);
    assert_eq!(grid.history_len(), 2);
    assert_eq!(cursor, (0, 0));
    assert_eq!(grid.row(0).cell(0).char(), Some('E'));
    assert_eq!(grid.row(2).cell(1).char(), Some('J'));
    assert!(grid.line(0).marks().contains(ShellMarks::PROMPT));
    assert_eq!(anchors, [(-1, 1), (2, 1), (6, 0)]);
}

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

fn rounds() -> usize {
    std::env::var("TERMY_FUZZ_ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(300)
}

/// Output pieces: plain, Latin-1, two-byte and astral text, wide characters, clusters, styles,
/// links, shell marks, double rows, erasing, scrolling and the alternate screen.
const PIECES: &[&str] = &[
    "hello ",
    "world",
    "drwxr-xr-x  2 user staff   64 Dec 11 09:41 src",
    "héllo wörld ",
    "─┼─ ж ",
    "中文",
    "😀",
    "e\u{301}",
    "👨\u{200d}👩",
    "\x1b[1;31m",
    "\x1b[38;5;123m",
    "\x1b[38;2;10;20;30m",
    "\x1b[m",
    "\x1b[44m\x1b[K",
    "\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\",
    "\x1b]133;A\x1b\\$ ",
    "\x1b]133;B\x1b\\",
    "\x1b]133;C\x1b\\",
    "\x1b]133;D;1\x1b\\",
    "\x1b]1337;SetMark\x07",
    "\x1b#6",
    "\x1b#3",
    "\r\n",
    "\r\n",
    "\r\n",
    "\n",
    "\t",
    "\x1b[2K",
    "\x1b[3J",
    "\x1b[2;4r\x1b[3S\x1b[r",
    "\x1bM",
    "\x1b[?1049h",
    "\x1b[?1049l",
    "\x1b[?7l",
    "\x1b[?7h",
];

fn noise(rng: &mut Rng) -> Vec<u8> {
    let mut out = Vec::new();
    for _ in 0..rng.below(400) {
        out.extend_from_slice(PIECES[rng.below(PIECES.len())].as_bytes());
        match rng.below(8) {
            0 => out.extend(std::iter::repeat_n(b'x', rng.below(30))),
            1 => out.extend_from_slice(
                format!(
                    "\x1b]8;;https://e.com/{}\x1b\\L\x1b]8;;\x1b\\",
                    rng.below(500)
                )
                .as_bytes(),
            ),
            _ => {}
        }
    }
    out
}

fn same(a: &Terminal, b: &Terminal, at: &str) {
    assert_eq!(a.lines(), b.lines(), "{at}");
    assert_eq!(a.history_len(), b.history_len(), "{at}");
    assert_eq!(a.display_offset(), b.display_offset(), "{at}");
    assert_eq!(a.cursor(), b.cursor(), "{at}");
    for line in a.lines() {
        let (ra, rb) = (a.line_row(line).unwrap(), b.line_row(line).unwrap());
        assert_eq!(ra.cells(), rb.cells(), "{at}: line {line}");
        assert_eq!(ra.cols(), rb.cols(), "{at}: line {line}");
        assert_eq!(ra.wrapped(), rb.wrapped(), "{at}: line {line}");
        assert_eq!(ra.marks(), rb.marks(), "{at}: line {line}");
        assert_eq!(ra.exit_status(), rb.exit_status(), "{at}: line {line}");
        assert_eq!(ra.line_size(), rb.line_size(), "{at}: line {line}");
    }
    assert_eq!(a.text(), b.text(), "{at}");
    for query in ["xx", "wörld", "中", "link"] {
        let query = Query::new(query, Case::Smart).unwrap();
        assert_eq!(a.search_all(&query), b.search_all(&query), "{at}");
    }
    for direction in [Direction::Forward, Direction::Backward] {
        assert_eq!(
            a.prompt_line(None, direction),
            b.prompt_line(None, direction),
            "{at}"
        );
    }
    assert_eq!(a.last_command(), b.last_command(), "{at}");
}

#[test]
fn packed_scrollback_reads_like_unpacked() {
    let mut rng = Rng(0x7f4a_7c15_2545_f491 ^ rounds() as u64);
    let mut packed_any = false;
    for round in 0..rounds() {
        let opts = TerminalOptions {
            cols: 1 + rng.below(40) as u16,
            rows: 1 + rng.below(8) as u16,
            scrollback_lines: 1 + rng.below(80),
            // Small budgets take old links off packed rows.
            link_budget: [2_000, 8_000, 1 << 20][rng.below(3)],
            ..Default::default()
        };
        let (mut a, mut b) = (Terminal::new(opts.clone()), Terminal::new(opts));
        for step in 0..12 {
            let input = noise(&mut rng);
            a.feed(&input);
            b.feed(&input);
            match rng.below(6) {
                0 => {
                    let (cols, rows) = (1 + rng.below(40) as u16, 1 + rng.below(8) as u16);
                    a.resize(cols, rows);
                    b.resize(cols, rows);
                }
                1 => {
                    let delta = rng.below(60) as isize - 20;
                    a.scroll_display(delta);
                    b.scroll_display(delta);
                }
                _ => {}
            }
            let budget = [0, 1, 3, usize::MAX][rng.below(4)];
            while a.compact(budget) && budget > 0 && rng.below(3) > 0 {}
            packed_any |= a.cold_lines() > 0;
            same(&a, &b, &format!("round {round} step {step}"));
        }
    }
    assert!(packed_any);
}

#[test]
fn compaction_packs_all_but_the_hot_window_and_drops_decoded_rows() {
    let mut t = Terminal::new(TerminalOptions {
        cols: 20,
        rows: 4,
        scrollback_lines: 1000,
        ..Default::default()
    });
    for i in 0..200 {
        t.feed(format!("line {i}\r\n").as_bytes());
    }
    assert!(t.needs_compaction());
    assert!(t.compact(50));
    assert_eq!(t.cold_lines(), 50);
    assert!(!t.compact(usize::MAX));
    assert!(!t.needs_compaction());
    assert_eq!(t.cold_lines(), t.history_len() - super::HOT_HISTORY);
    let first = t.lines().start;
    for line in first..first + super::DECODED_KEEP as u64 + 1 {
        assert_eq!(t.line_row(line).unwrap().cells()[0].char(), Some('l'));
    }
    assert!(t.needs_compaction());
    assert!(!t.compact(0));
    let text = |row: crate::RowView<'_>| -> String {
        row.cells().iter().filter_map(|c| c.char()).collect()
    };
    assert_eq!(text(t.line_row(first + 7).unwrap()), "line 7");
    // A taller screen takes rows back from the packed history, the newest first.
    t.resize(20, 4 + super::HOT_HISTORY as u16 + 10);
    assert_eq!(t.cold_lines(), t.history_len());
    assert_eq!(text(t.viewport_row(0)), "line 181");
    assert_eq!(text(t.line_row(first + 180).unwrap()), "line 180");
}
