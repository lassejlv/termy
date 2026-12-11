//! Feed throughput and memory. `cargo bench -p termy-engine`.
//!
//! Each workload is at least 32 MB fed through `Terminal::feed` in 64 KiB
//! chunks (the I/O thread's read size) at 120x40 with 10 000 lines of
//! scrollback; the best of three runs is reported.

#[path = "../tests/common/streams.rs"]
mod streams;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use termy_engine::detect::DetectOptions;
use termy_engine::{Case, Params, Parser, Perform, Point, Query, Terminal, TerminalOptions};

/// Counts live heap bytes.
struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LIVE.fetch_add(layout.size(), Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        LIVE.fetch_add(new_size, Ordering::Relaxed);
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

const SIZE: usize = 32 << 20;
const CHUNK: usize = 64 << 10;
const RUNS: usize = 3;

fn options(cols: u16, rows: u16) -> TerminalOptions {
    TerminalOptions {
        cols,
        rows,
        scrollback_lines: 10_000,
        ..Default::default()
    }
}

fn best(mut run: impl FnMut() -> Duration) -> Duration {
    (0..RUNS).map(|_| run()).min().unwrap()
}

fn report(name: &str, bytes: usize, time: Duration) {
    let mbps = bytes as f64 / time.as_secs_f64() / 1e6;
    println!(
        "{name:<28} {:>7.1} MB  {:>8.1} ms  {mbps:>8.1} MB/s",
        bytes as f64 / 1e6,
        time.as_secs_f64() * 1e3
    );
}

fn feed(data: &[u8]) -> Duration {
    let mut t = Terminal::new(options(120, 40));
    // Warm up: fill the scrollback so the run measures steady state.
    t.feed(&data[..data.len().min(4 << 20)]);
    let start = Instant::now();
    for chunk in data.chunks(CHUNK) {
        t.feed(chunk);
    }
    let elapsed = start.elapsed();
    std::hint::black_box(&t);
    elapsed
}

/// Parser cost alone: a performer that only counts.
#[derive(Default)]
struct Count(usize);

impl Perform for Count {
    fn print(&mut self, _: char) {
        self.0 += 1;
    }
    fn print_ascii(&mut self, bytes: &[u8]) {
        self.0 += bytes.len();
    }
    fn execute(&mut self, _: u8) {
        self.0 += 1;
    }
    fn csi_dispatch(&mut self, _: &Params, _: &[u8], _: bool, _: u8) {
        self.0 += 1;
    }
    fn esc_dispatch(&mut self, _: &[u8], _: bool, _: u8) {
        self.0 += 1;
    }
    fn osc_dispatch(&mut self, _: &[u8], _: bool) {
        self.0 += 1;
    }
}

fn parse(data: &[u8]) -> Duration {
    let mut parser = Parser::new();
    let mut count = Count::default();
    let start = Instant::now();
    for chunk in data.chunks(CHUNK) {
        parser.advance(&mut count, chunk);
    }
    let elapsed = start.elapsed();
    std::hint::black_box(count.0);
    elapsed
}

fn memory() {
    let before = LIVE.load(Ordering::Relaxed);
    let mut t = Terminal::new(options(200, 50));
    let empty = LIVE.load(Ordering::Relaxed) - before;
    let line = format!("{}\r\n", "x".repeat(200));
    for _ in 0..10_100 {
        t.feed(line.as_bytes());
    }
    let full = LIVE.load(Ordering::Relaxed) - before;
    let cells = 200 * (50 + t.history_len());
    println!(
        "memory 200x50 + {} lines: {:.2} MB heap ({:.2} bytes/cell incl. overhead; empty terminal {:.1} KB; Cell = {} bytes)",
        t.history_len(),
        full as f64 / 1e6,
        full as f64 / cells as f64,
        empty as f64 / 1e3,
        std::mem::size_of::<termy_engine::Cell>(),
    );
    let start = Instant::now();
    while t.compact(1024) {}
    let packing = start.elapsed();
    let packed = LIVE.load(Ordering::Relaxed) - before;
    println!(
        "  scrollback packed in {packing:.1?}: {:.2} MB heap ({:.2} bytes/cell)",
        packed as f64 / 1e6,
        packed as f64 / cells as f64,
    );
}

/// Search over 100 000 lines of ASCII scrollback: a needle that never occurs
/// (every cell is scanned) and a common word, case-sensitive and not.
fn search() {
    let mut t = Terminal::new(TerminalOptions {
        cols: 120,
        rows: 40,
        scrollback_lines: 100_000,
        ..Default::default()
    });
    let data = streams::ascii(16 << 20, 5);
    t.feed(&data);
    let lines = t.lines();
    // Text kept: the stream's text bytes in proportion to the lines kept.
    let fed_lines = data.iter().filter(|&&b| b == b'\n').count();
    let text_bytes = data.len() - 2 * fed_lines;
    let bytes = text_bytes * (lines.end - lines.start) as usize / fed_lines;
    println!(
        "Terminal::search_all over {} lines ({:.1} MB of text), best of {RUNS}:",
        lines.end - lines.start,
        bytes as f64 / 1e6
    );
    for (name, needle, case) in [
        ("absent", "zebra!", Case::Sensitive),
        ("absent, any case", "zebra!", Case::Insensitive),
        ("common word", "cursor", Case::Sensitive),
    ] {
        let query = Query::new(needle, case).unwrap();
        let mut count = 0;
        let time = best(|| {
            let start = Instant::now();
            count = t.search_all(&query).len();
            start.elapsed()
        });
        report(&format!("{name} ({count})"), bytes, time);
    }
    while t.compact(usize::MAX) {}
    println!("the same lines packed, unpacked by each search:");
    for (name, needle) in [("absent", "zebra!"), ("common word", "cursor")] {
        let query = Query::new(needle, Case::Sensitive).unwrap();
        let mut count = 0;
        let time = best(|| {
            t.compact(0);
            let start = Instant::now();
            count = t.search_all(&query).len();
            start.elapsed()
        });
        report(&format!("{name} ({count})"), bytes, time);
    }
    t.compact(0);
    println!("regex, the same lines:");
    for (name, pattern, case) in [
        ("literal, absent", "zebra!", Case::Sensitive),
        ("prefix, absent", r"zebra\d+", Case::Sensitive),
        ("prefix, any case", r"zebra\d+", Case::Insensitive),
        ("prefix, common", r"cursor\s+\w+", Case::Sensitive),
        ("word boundary", r"\bcursor\b", Case::Sensitive),
        ("no prefix, absent", r"\d{4}-\d\d", Case::Sensitive),
        ("no prefix, class", r"[A-Z]{3,}", Case::Sensitive),
        ("alternation", r"error|warn(ing)?", Case::Smart),
    ] {
        let query = Query::regex(pattern, case).unwrap();
        let mut count = 0;
        let time = best(|| {
            let start = Instant::now();
            count = t.search_all(&query).len();
            start.elapsed()
        });
        report(&format!("{name} ({count})"), bytes, time);
    }
}

/// Link detection on a 120x40 screen: realistic compiler and log output, and the worst case
/// of a screen-long soft-wrapped line with nothing to find.
fn detect() {
    const CALLS: u32 = 2_000;
    let lines = [
        "error[E0425]: cannot find value `x` in this scope",
        "  --> crates/engine/src/terminal/print.rs:118:17",
        "src/index.ts(12,5): error TS2322: Type 'string' is not assignable to type 'number'.",
        "2026-12-11 09:12:00 INFO listening on http://127.0.0.1:8080/ (see https://termy.dev/docs)",
        "\tmodified:   crates/app/src/view.rs",
        "-rw-r--r--  1 lasse staff  1310 Dec 11 09:12 Cargo.toml",
        "    at Object.<anonymous> (/srv/app/index.js:3:9)",
        "plain words without anything to find in them at all, just text and more text",
    ];
    let mut screen = String::new();
    for i in 0..40 {
        screen.push_str(lines[i % lines.len()]);
        screen.push_str("\r\n");
    }
    let wrapped = "word ".repeat(120 * 40 / 5);
    for (name, text) in [
        ("compiler/log output", screen),
        ("one wrapped line, no links", wrapped),
    ] {
        let mut t = Terminal::new(options(120, 40));
        t.feed(text.as_bytes());
        let mut found = 0;
        let viewport = best(|| {
            let start = Instant::now();
            for _ in 0..CALLS {
                found = t.detect_viewport(DetectOptions::default()).len();
            }
            start.elapsed() / CALLS
        });
        let at = Point {
            line: t.viewport_line(20),
            col: 60,
        };
        let hover = best(|| {
            let start = Instant::now();
            for _ in 0..CALLS {
                std::hint::black_box(t.detect_at(at, DetectOptions::default()));
            }
            start.elapsed() / CALLS
        });
        println!("  {name:<28} viewport ({found} links) {viewport:>9.1?}  at a cell {hover:>9.1?}");
    }
}

/// `Terminal::visual_row` over a 120x40 screen: left-to-right text (the scan only), and
/// Hebrew and Arabic mixed with English laid out fresh and from the cache.
fn bidi() {
    const PASSES: u32 = 2_000;
    let ascii = "cargo build --release && ./target/release/termy --config ~/.config/termy.toml\r\n";
    let mixed = "commit 3f2a: \u{5e9}\u{5dc}\u{5d5}\u{5dd} \u{5e2}\u{5d5}\u{5dc}\u{5dd} (hello) \u{645}\u{631}\u{62d}\u{628}\u{627} \u{628}\u{627}\u{644}\u{639}\u{627}\u{644}\u{645} 2026-12-11 v1.2\r\n";
    let screen = |line: &str| {
        let mut t = Terminal::new(options(120, 40));
        t.feed(line.repeat(40).as_bytes());
        t
    };
    let pass = |t: &mut Terminal| {
        let mut n = 0;
        for y in 0..40 {
            n += usize::from(t.visual_row(y).is_some());
        }
        n
    };
    for (name, line) in [("left-to-right text", ascii), ("mixed RTL, cached", mixed)] {
        let mut t = screen(line);
        let mut reordered = 0;
        let time = best(|| {
            let start = Instant::now();
            for _ in 0..PASSES {
                reordered = pass(&mut t);
            }
            start.elapsed() / PASSES
        });
        println!("  {name:<28} 40 rows ({reordered} reordered) {time:>9.1?}");
    }
    let time = best(|| {
        let mut total = Duration::ZERO;
        for _ in 0..50 {
            let mut t = screen(mixed);
            let start = Instant::now();
            std::hint::black_box(pass(&mut t));
            total += start.elapsed();
        }
        total / 50
    });
    println!("  {:<28} 40 rows {time:>9.1?}", "mixed RTL, laid out fresh");
}

fn main() {
    let workloads = [
        ("ascii", streams::ascii(SIZE, 1)),
        ("sgr (ls/git colored)", streams::sgr_heavy(SIZE, 2)),
        ("utf-8 / cjk / emoji", streams::unicode(SIZE, 3)),
        ("cursor (vim-like)", streams::cursor_heavy(SIZE, 4, 120, 40)),
    ];
    println!("Terminal::feed at 120x40, 10k scrollback, best of {RUNS}:");
    for (name, data) in &workloads {
        report(name, data.len(), best(|| feed(data)));
    }
    println!("Parser::advance only:");
    for (name, data) in &workloads {
        report(name, data.len(), best(|| parse(data)));
    }
    memory();
    search();
    println!("Link detection, best of {RUNS}:");
    detect();
    println!("BiDi layout (Terminal::visual_row), best of {RUNS}:");
    bidi();
}
