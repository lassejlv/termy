//! The OSC 8 link budget: live links stay within `TerminalOptions::link_budget`
//! however many distinct links the output carries; the oldest scrollback loses
//! its links first, and the screen keeps its own.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell as StdCell;
use std::sync::Mutex;

use termy_engine::{CellFlags, Terminal, TerminalOptions};

/// Counts the live heap bytes of the current thread.
struct Counting;

thread_local! {
    static LIVE: StdCell<isize> = const { StdCell::new(0) };
}

fn add(bytes: isize) {
    let _ = LIVE.try_with(|live| live.set(live.get() + bytes));
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        add(layout.size() as isize);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        add(-(layout.size() as isize));
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        add(new_size as isize - layout.size() as isize);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

fn live() -> isize {
    LIVE.with(StdCell::get)
}

/// Memory-measuring tests run one at a time.
static SERIAL: Mutex<()> = Mutex::new(());

const COLS: u16 = 80;
const ROWS: u16 = 24;
const PER_LINE: usize = 4;
const URI_PREFIX: &str = "https://example.com/";

/// An 8 KiB URI naming link `n`.
fn uri(n: usize) -> String {
    let mut uri = format!("{URI_PREFIX}{n:08}/");
    uri.push_str(&"a".repeat(8192 - uri.len()));
    uri
}

/// Feeds `links` distinct links, `PER_LINE` per line, each on its own number.
/// Returns the most the heap grew after any line.
fn feed_links(t: &mut Terminal, links: usize) -> isize {
    let before = live();
    let mut peak = 0;
    let mut line = String::new();
    for n in 0..links {
        line.push_str(&format!("\x1b]8;;{}\x1b\\{n:08}\x1b]8;;\x1b\\ ", uri(n)));
        if (n + 1) % PER_LINE == 0 {
            line.push_str("\r\n");
            t.feed(line.as_bytes());
            line.clear();
            peak = peak.max(live() - before);
        }
    }
    t.feed(line.as_bytes());
    peak.max(live() - before)
}

/// The linked words of a row: (number shown, number in the URI or `None` without a link).
fn words(t: &Terminal, y: u16) -> Vec<(usize, Option<usize>)> {
    let row = t.viewport_row(y);
    let mut out = Vec::new();
    for start in (0..PER_LINE).map(|i| i * 9) {
        let text: String = (start..start + 8)
            .filter_map(|x| row.cell(x as u16).char())
            .collect();
        let Ok(shown) = text.parse() else { continue };
        let cell = row.cell(start as u16);
        let link = t
            .hyperlink(&cell)
            .map(|link| link.uri()[URI_PREFIX.len()..][..8].parse().unwrap());
        assert_eq!(
            link.is_some(),
            cell.flags().contains(CellFlags::HYPERLINK),
            "row {y}: a link flag without a link"
        );
        out.push((shown, link));
    }
    out
}

/// Feeds `links` links under `budget` and checks the heap stayed within it,
/// every link on screen is intact and the oldest scrollback lost its links.
fn check_budget(budget: usize, links: usize, scrollback: usize) {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut t = Terminal::new(TerminalOptions {
        cols: COLS,
        rows: ROWS,
        scrollback_lines: scrollback,
        link_budget: budget,
        ..Default::default()
    });
    // Fill the scrollback with plain lines first, so growth below is the links'.
    for _ in 0..scrollback + ROWS as usize {
        t.feed(b"00000000 00000000 00000000 00000000\r\n");
    }
    let grown = feed_links(&mut t, links);
    assert!(
        grown <= budget as isize,
        "links grew the heap by {grown} bytes, over the {budget} byte budget"
    );
    for y in 0..ROWS - 1 {
        for (shown, link) in words(&t, y) {
            assert_eq!(link, Some(shown), "screen row {y}");
        }
    }
    t.scroll_display(t.history_len() as isize);
    let oldest = words(&t, 0);
    assert_eq!(oldest.len(), PER_LINE);
    assert!(oldest.iter().all(|&(_, link)| link.is_none()), "{oldest:?}");
}

#[test]
fn links_past_the_budget_leave_the_oldest_scrollback() {
    check_budget(4 << 20, 3000, 1000);
}

#[test]
#[ignore = "feeds 2.4 GB; run with --release -- --ignored"]
fn three_hundred_thousand_8_kib_links_stay_under_the_default_budget() {
    check_budget(TerminalOptions::default().link_budget, 300_000, 10_000);
}
