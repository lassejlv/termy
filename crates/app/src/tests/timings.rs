//! Measurements, ignored by default: run them in release.

use super::*;

/// Frame cost on a 200x50 screen: `cargo test -p termy --release -- --ignored frame_timings --nocapture`.
/// Each sample is one `Runtime::frame`: the poll that reads the terminal into rows, the view, layout
/// and the headless paint (shaping, glyph rasterization and instances; no GPU upload or present).
/// Two screens: worst-case SGR (every cell its own colour, every 7th bold, background runs) and
/// syntax-highlighting-like output (a colour per word, some bold).
/// `TERMY_PROFILE_FULL=dense` (or `word`) only draws 400 new screens, for a profiler.
#[test]
#[ignore = "measurement; run in release"]
fn frame_timings() {
    use std::time::Instant;
    let mut rt = runtime("");
    let (w, h) = rt.state.metrics.window_size(200, 50);
    rt.set_viewport((w, h), 2.0);
    rt.frame(FRAME);
    rt.frame(FRAME);
    assert_eq!(rt.state.pane().size, (200, 50));
    let screen = |dense: bool, seed: usize, rows: std::ops::Range<usize>| -> String {
        let mut out = String::new();
        for y in rows {
            out.push_str(&format!("\x1b[{};1H", y + 1));
            for x in 0..200 {
                let c = (b'!' + ((x * 31 + y * 17 + seed * 7) % 94) as u8) as char;
                if dense {
                    let n = (x * 7 + y * 13 + seed) % 256;
                    let bold = if (x + seed).is_multiple_of(7) {
                        ";1"
                    } else {
                        ""
                    };
                    let bg = if (x / 13 + y + seed).is_multiple_of(5) {
                        format!(";48;5;{}", (n + 100) % 256)
                    } else {
                        String::new()
                    };
                    out.push_str(&format!("\x1b[38;5;{n}{bold}{bg}m{c}"));
                } else if x.is_multiple_of(6) {
                    let bold = if (x / 6 + seed).is_multiple_of(5) {
                        "1;"
                    } else {
                        ""
                    };
                    out.push_str(&format!("\x1b[0;{bold}3{}m ", (x / 6 + y + seed) % 8));
                } else {
                    out.push(c);
                }
            }
            out.push_str("\x1b[0m");
        }
        out
    };
    let time = |rt: &mut Runtime<Term>, bytes: &str| {
        feed_only(rt, bytes);
        let t = Instant::now();
        rt.frame(FRAME);
        t.elapsed().as_secs_f64() * 1e3
    };
    let median = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    if let Ok(n) = std::env::var("TERMY_PROFILE_FULL") {
        let dense = n.starts_with('d');
        for seed in 0..400 {
            time(&mut rt, &screen(dense, seed, 0..50));
        }
        return;
    }
    for dense in [true, false] {
        for seed in 0..5 {
            time(&mut rt, &screen(dense, seed, 0..50));
        }
        let full: Vec<f64> = (10..40)
            .map(|seed| time(&mut rt, &screen(dense, seed, 0..50)))
            .collect();
        let row: Vec<f64> = (40..100)
            .map(|seed| time(&mut rt, &screen(dense, seed, 24..25)))
            .collect();
        let scroll: Vec<f64> = (100..160)
            .map(|seed| {
                time(
                    &mut rt,
                    &format!("\x1b[50;1H\r\n{}", screen(dense, seed, 49..50)),
                )
            })
            .collect();
        let idle: Vec<f64> = (0..60).map(|_| time(&mut rt, "")).collect();
        let (a, b) = (screen(dense, 1000, 0..50), screen(dense, 2000, 0..50));
        time(&mut rt, &a);
        // The same rows drawn one point to the right each frame: Rune keeps their shaping but
        // emits every glyph again, which splits a full redraw into shaping and emission.
        let emit: Vec<f64> = (0..30)
            .map(|i| {
                rt.state.metrics.pad[0] = if i % 2 == 0 { 13.0 } else { 12.0 };
                rt.invalidate();
                time(&mut rt, "")
            })
            .collect();
        rt.state.metrics.pad[0] = 12.0;
        let flip: Vec<f64> = (0..30)
            .map(|i| time(&mut rt, if i % 2 == 0 { &b } else { &a }))
            .collect();
        let rows: Vec<f64> = (160..190)
            .map(|seed| {
                feed_only(&mut rt, &screen(dense, seed, 0..50));
                let t = Instant::now();
                rt.state.refresh(crate::app::View::Keep, false);
                let ms = t.elapsed().as_secs_f64() * 1e3;
                rt.frame(FRAME);
                ms
            })
            .collect();
        eprintln!(
            "200x50 {} frame p50: full screen {:.3} ms (rows read and built {:.3} ms), glyphs emitted again (shaping kept) {:.3} ms, back to the screen before {:.3} ms, one row changed {:.3} ms, one-line scroll {:.3} ms, nothing changed {:.3} ms",
            if dense { "dense SGR" } else { "word-coloured" },
            median(full),
            median(rows),
            median(emit),
            median(flip),
            median(row),
            median(scroll),
            median(idle)
        );
    }
}

fn feed_only(rt: &mut Runtime<Term>, bytes: &str) {
    if let Backend::Local(local) = &mut rt.state.pane_mut().backend {
        local.terminal.feed(bytes.as_bytes());
    }
}

#[test]
#[ignore = "measurement; run in release"]
fn split_motion_frame_timings() {
    let mut rt = runtime("");
    rt.set_viewport(rt.state.metrics.window_size(200, 50), 2.0);
    rt.frame(FRAME);
    rt.frame(FRAME);
    let mut samples = Vec::new();
    for round in 0..4 {
        press(&mut rt, Key::Command('d'), shortcut());
        for n in 0..60 {
            feed_only(
                &mut rt,
                &format!("pass {round} row {n}: \x1b[32mok\x1b[0m\r\n"),
            );
            let start = std::time::Instant::now();
            rt.frame(1.0 / 120.0);
            if rt.animating() {
                samples.push(start.elapsed().as_secs_f64() * 1000.0);
            }
        }
        press(&mut rt, Key::Command('w'), shortcut());
        for _ in 0..60 {
            rt.frame(1.0 / 120.0);
        }
    }
    samples.sort_by(f64::total_cmp);
    let n = samples.len();
    assert!(n > 0);
    eprintln!(
        "200x50 split with live output: {n} moving frames, p50 {:.3} ms, p95 {:.3} ms, max {:.3} ms",
        samples[n / 2],
        samples[n * 95 / 100],
        samples[n - 1]
    );
}
