//! Compact scrollback: the heap a full scrollback takes before and after packing, counted by
//! a global allocator in glibc-sized chunks. The 100k-line table is ignored by default:
//! `cargo test --release -p termy-engine --test scrollback_memory -- --ignored --nocapture`.

#[path = "common/streams.rs"]
#[allow(
    dead_code,
    reason = "full-screen traffic leaves no scrollback to measure"
)]
mod streams;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use termy_engine::{Terminal, TerminalOptions};

/// Bytes of the live heap chunks, headers and rounding included.
static LIVE: AtomicUsize = AtomicUsize::new(0);
/// Measurements run one at a time: the count is global.
static SERIAL: Mutex<()> = Mutex::new(());

fn chunk(size: usize) -> usize {
    (size + 8).next_multiple_of(16).max(32)
}

struct Counting;

// SAFETY: every call forwards to the system allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            LIVE.fetch_add(chunk(layout.size()), Ordering::Relaxed);
        }
        p
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc_zeroed(layout) };
        if !p.is_null() {
            LIVE.fetch_add(chunk(layout.size()), Ordering::Relaxed);
        }
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        LIVE.fetch_sub(chunk(layout.size()), Ordering::Relaxed);
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let p = unsafe { System.realloc(ptr, layout, new_size) };
        if !p.is_null() {
            LIVE.fetch_add(chunk(new_size), Ordering::Relaxed);
            LIVE.fetch_sub(chunk(layout.size()), Ordering::Relaxed);
        }
        p
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Heap of a `cols` x 24 terminal whose `lines` of scrollback are full of `stream`, before
/// and after packing.
fn measure(lines: usize, cols: u16, stream: &[u8]) -> (usize, usize) {
    let start = LIVE.load(Ordering::Relaxed);
    let mut t = Terminal::new(TerminalOptions {
        cols,
        rows: 24,
        scrollback_lines: lines,
        ..Default::default()
    });
    let mut chunks = stream.chunks(4096);
    while t.history_len() < lines {
        t.feed(chunks.next().expect("the stream fills the scrollback"));
    }
    let unpacked = LIVE.load(Ordering::Relaxed) - start;
    while t.compact(1024) {}
    let packed = LIVE.load(Ordering::Relaxed) - start;
    (unpacked, packed)
}

/// Measures each kind of output; returns the ratios.
fn table(lines: usize, cols: u16) -> Vec<(&'static str, f64)> {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let bytes = lines * 160;
    let kinds = [
        ("plain text", streams::ascii(bytes, 1)),
        ("colored ls/git log", streams::sgr_heavy(bytes, 2)),
        ("CJK, emoji, clusters", streams::unicode(bytes, 3)),
    ];
    let mut ratios = Vec::new();
    for (name, stream) in &kinds {
        let (unpacked, packed) = measure(lines, cols, stream);
        let ratio = unpacked as f64 / packed as f64;
        println!(
            "{lines:>7} lines x {cols:>3} cols  {name:<22} {:>9.2} MiB -> {:>7.2} MiB  {:>5.0} -> {:>4.0} B/line  {ratio:.1}x",
            unpacked as f64 / (1 << 20) as f64,
            packed as f64 / (1 << 20) as f64,
            unpacked as f64 / lines as f64,
            packed as f64 / lines as f64,
        );
        ratios.push((*name, ratio));
    }
    ratios
}

#[test]
fn packed_scrollback_takes_under_half_the_memory() {
    let ratios = table(10_000, 80);
    assert!(ratios[0].1 >= 2.0, "{ratios:?}");
    assert!(ratios[1].1 >= 2.0, "{ratios:?}");
}

#[test]
#[ignore = "slow in debug builds; prints the 100k-line table"]
fn scrollback_memory_at_100k_lines() {
    for cols in [80, 200] {
        let ratios = table(100_000, cols);
        assert!(ratios[0].1 >= 2.0, "{ratios:?}");
    }
}
