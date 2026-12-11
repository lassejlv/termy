//! Runtime tests: the real view and window hooks driven through input, on a terminal with no
//! shell whose output the tests write and whose input they read back.

use rune::{
    App, Env, Ime, Key, KeyEvent, Modifier, Mods, PhysicalInput, Runtime, Shell, WheelEvent,
};
use termy_engine::{Config, PtyOptions, Session, SessionOptions};

use crate::app::{self, Term};
use crate::backend::Backend;
use crate::metrics::Metrics;

const FRAME: f64 = 1.0 / 60.0;

fn runtime(output: &str) -> Runtime<Term> {
    runtime_with(output, |_| {})
}

fn runtime_with(output: &str, prepare: impl FnOnce(&mut Term) + 'static) -> Runtime<Term> {
    let config = Config::default();
    let metrics = Metrics::measure(&config);
    let spec = app::spec(&metrics);
    let size = spec.size;
    let output = output.to_owned();
    let app = App::new(spec).init(move || {
        let mut term = Term::new(config, metrics);
        term.show(output.as_bytes());
        prepare(&mut term);
        term
    });
    let mut rt = app::hooks(app).headless_runtime(size, Env::new(true, 2.0));
    rt.frame(0.0);
    rt.frame(FRAME);
    sent(&mut rt);
    rt
}

/// What the app wrote to the terminal since the last call.
fn sent(rt: &mut Runtime<Term>) -> Vec<u8> {
    match &mut rt.state.backend {
        Backend::Local(local) => std::mem::take(&mut local.sent),
        _ => panic!("tests run on a local terminal"),
    }
}

fn feed(rt: &mut Runtime<Term>, bytes: &str) {
    if let Backend::Local(local) = &mut rt.state.backend {
        local.terminal.feed(bytes.as_bytes());
    }
    rt.frame(FRAME);
}

fn press(rt: &mut Runtime<Term>, key: Key, mods: Mods) {
    rt.key(KeyEvent { key, mods });
    rt.frame(FRAME);
}

fn text(t: &str) -> Key {
    Key::Text(t.to_owned())
}

fn ctrl() -> Mods {
    Mods {
        ctrl: true,
        cmd: !cfg!(target_os = "macos"),
        ..Mods::default()
    }
}

/// The centre of viewport cell `(col, row)` in window points.
fn cell(rt: &Runtime<Term>, col: u16, row: u16) -> (f32, f32) {
    let m = &rt.state.metrics;
    (
        m.pad[0] + (f32::from(col) + 0.5) * m.cell_w,
        m.pad[1] + (f32::from(row) + 0.5) * m.cell_h,
    )
}

fn drag(rt: &mut Runtime<Term>, from: (u16, u16), to: (u16, u16)) {
    let (a, b) = (cell(rt, from.0, from.1), cell(rt, to.0, to.1));
    rt.pointer_down(a.0, a.1);
    rt.frame(FRAME);
    rt.pointer_move((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
    rt.frame(FRAME);
    rt.pointer_move(b.0, b.1);
    rt.frame(FRAME);
    rt.pointer_up(b.0, b.1);
    rt.frame(FRAME);
}

fn click(rt: &mut Runtime<Term>, at: (u16, u16), times: u32) {
    let (x, y) = cell(rt, at.0, at.1);
    for _ in 0..times {
        rt.pointer_down(x, y);
        rt.frame(0.02);
        rt.pointer_up(x, y);
        rt.frame(0.02);
    }
}

fn with_terminal<R>(rt: &mut Runtime<Term>, f: impl FnOnce(&mut termy_engine::Terminal) -> R) -> R {
    rt.state.backend.with_terminal(f).expect("a terminal")
}

#[test]
fn typed_keys_reach_the_shell() {
    let mut rt = runtime("$ ");
    press(&mut rt, text("l"), Mods::default());
    press(
        &mut rt,
        text("S"),
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    press(&mut rt, Key::Enter, Mods::default());
    press(&mut rt, Key::Tab, Mods::default());
    press(&mut rt, Key::Backspace, Mods::default());
    assert_eq!(sent(&mut rt), b"lS\r\t\x7f");
}

#[test]
fn control_and_alt_chords_encode_as_xterm_does() {
    let mut rt = runtime("$ ");
    press(&mut rt, Key::Command('c'), ctrl());
    press(
        &mut rt,
        text("b"),
        Mods {
            alt: true,
            ..Mods::default()
        },
    );
    press(
        &mut rt,
        Key::Up,
        Mods {
            ctrl: true,
            ..ctrl()
        },
    );
    assert_eq!(sent(&mut rt), b"\x03\x1bb\x1b[1;5A");
}

#[test]
fn cursor_keys_follow_application_cursor_mode() {
    let mut rt = runtime("$ ");
    press(&mut rt, Key::Up, Mods::default());
    feed(&mut rt, "\x1b[?1h");
    press(&mut rt, Key::Up, Mods::default());
    assert_eq!(sent(&mut rt), b"\x1b[A\x1bOA");
}

#[test]
fn kitty_keyboard_protocol_reports_releases() {
    let mut rt = runtime("\x1b[>3u");
    press(&mut rt, text("a"), Mods::default());
    rt.key_up(KeyEvent {
        key: text("a"),
        mods: Mods::default(),
    });
    rt.frame(FRAME);
    assert_eq!(sent(&mut rt), b"a\x1b[97;1:3u");
}

#[test]
fn paste_is_bracketed_when_the_app_asks() {
    let mut rt = runtime("\x1b[?2004h");
    rt.paste("echo one\necho two");
    rt.frame(FRAME);
    assert_eq!(sent(&mut rt), b"\x1b[200~echo one\recho two\x1b[201~");
}

#[test]
fn the_paste_shortcut_and_middle_click_paste() {
    let mut rt = runtime("$ ");
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    clipboard.set_text("make\n");
    press(
        &mut rt,
        Key::Command('v'),
        Mods {
            shift: true,
            ..ctrl()
        },
    );
    rt.frame(FRAME);
    assert_eq!(sent(&mut rt), b"make\r");
    clipboard.set_primary_text("from primary");
    let (x, y) = cell(&rt, 5, 5);
    rt.button_down(x, y, rune::PointerButton::Middle);
    rt.frame(FRAME);
    rt.button_up(x, y, rune::PointerButton::Middle);
    rt.frame(FRAME);
    rt.frame(FRAME);
    assert_eq!(sent(&mut rt), b"from primary");
}

#[test]
fn input_method_commits_are_typed() {
    let mut rt = runtime("$ ");
    rt.ime(Ime::Preedit("ka".to_owned(), None, Vec::new()));
    rt.frame(FRAME);
    assert_eq!(rt.state.preedit.as_deref(), Some("ka"));
    assert!(
        rt.find("preedit").is_some(),
        "the composition is drawn at the cursor"
    );
    rt.ime(Ime::Commit("か".to_owned()));
    rt.frame(FRAME);
    assert_eq!(sent(&mut rt), "か".as_bytes());
    assert!(rt.state.preedit.is_none());
}

#[test]
fn focus_changes_are_reported_when_asked() {
    let mut rt = runtime("\x1b[?1004h");
    rt.window_focus(false);
    rt.frame(FRAME);
    rt.window_focus(true);
    rt.frame(FRAME);
    assert_eq!(sent(&mut rt), b"\x1b[O\x1b[I");
}

#[test]
fn resizing_the_window_resizes_the_grid() {
    let mut rt = runtime("hello");
    let m = rt.state.metrics;
    assert_eq!(rt.state.size, (80, 24));
    let (w, h) = m.window_size(100, 30);
    rt.set_viewport((w, h), 2.0);
    rt.frame(FRAME);
    rt.frame(FRAME);
    assert_eq!(rt.state.size, (100, 30));
    assert_eq!(with_terminal(&mut rt, |t| (t.cols(), t.rows())), (100, 30));
    assert_eq!(rt.state.screen.rows().len(), 30);
    rt.set_viewport((w - m.cell_w * 10.5, h - m.cell_h * 3.5), 2.0);
    rt.frame(FRAME);
    rt.frame(FRAME);
    assert_eq!(rt.state.size, (89, 26));
}

#[test]
fn drag_selects_and_the_copy_shortcut_copies() {
    let mut rt = runtime("first line\r\nsecond line\r\nthird");
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    drag(&mut rt, (6, 0), (5, 1));
    assert_eq!(rt.state.selected_text(), "line\nsecond");
    press(
        &mut rt,
        Key::Command('c'),
        Mods {
            shift: true,
            ..ctrl()
        },
    );
    rt.frame(FRAME);
    assert_eq!(
        clipboard.text().as_deref().map(String::as_str),
        Some("line\nsecond")
    );
    assert!(
        sent(&mut rt).is_empty(),
        "the copy chord isn't sent to the shell"
    );
}

#[test]
fn double_click_selects_a_word_and_triple_click_a_line() {
    let mut rt = runtime("cargo build --release && ok\r\nnext");
    click(&mut rt, (8, 0), 2);
    assert_eq!(rt.state.selected_text(), "build");
    click(&mut rt, (14, 0), 3);
    assert_eq!(rt.state.selected_text(), "cargo build --release && ok");
}

#[test]
fn a_click_clears_the_selection() {
    let mut rt = runtime("some text here");
    drag(&mut rt, (0, 0), (3, 0));
    assert_eq!(rt.state.selected_text(), "some");
    click(&mut rt, (8, 0), 1);
    assert_eq!(rt.state.selected_text(), "");
}

#[test]
fn output_over_the_selection_clears_it() {
    let mut rt = runtime("keep\r\nchange");
    drag(&mut rt, (0, 1), (5, 1));
    assert_eq!(rt.state.selected_text(), "change");
    feed(&mut rt, "\x1b[1;1Hkept");
    assert_eq!(
        rt.state.selected_text(),
        "change",
        "output elsewhere leaves it"
    );
    feed(&mut rt, "\x1b[2;1Hother!");
    assert!(rt.state.selection().is_none());
}

#[test]
fn mouse_reports_go_to_the_app_and_shift_forces_selection() {
    let mut rt = runtime("\x1b[?1000h\x1b[?1006hhello world");
    let (x, y) = cell(&rt, 2, 1);
    rt.pointer_down(x, y);
    rt.frame(FRAME);
    rt.pointer_up(x, y);
    rt.frame(FRAME);
    assert_eq!(sent(&mut rt), b"\x1b[<0;3;2M\x1b[<0;3;2m");
    rt.physical_input(PhysicalInput::Modifiers(Mods {
        shift: true,
        ..Mods::default()
    }));
    drag(&mut rt, (0, 0), (4, 0));
    assert!(sent(&mut rt).is_empty());
    assert_eq!(rt.state.selected_text(), "hello");
}

#[test]
fn the_wheel_scrolls_history_on_the_primary_screen() {
    let lines: String = (0..100).map(|i| format!("line {i}\r\n")).collect();
    let mut rt = runtime(&lines);
    let (x, y) = cell(&rt, 10, 10);
    let cell_h = rt.state.metrics.cell_h;
    rt.wheel_event(WheelEvent::new(0.0, cell_h * 5.0).at(x, y));
    rt.frame(FRAME);
    assert_eq!(with_terminal(&mut rt, |t| t.display_offset()), 5);
    press(&mut rt, text("x"), Mods::default());
    assert_eq!(
        with_terminal(&mut rt, |t| t.display_offset()),
        0,
        "typing returns to the bottom"
    );
}

#[test]
fn the_wheel_sends_arrows_on_the_alternate_screen() {
    let mut rt = runtime("\x1b[?1049h");
    let (x, y) = cell(&rt, 10, 10);
    let cell_h = rt.state.metrics.cell_h;
    rt.wheel_event(WheelEvent::new(0.0, cell_h * 2.0).at(x, y));
    rt.frame(FRAME);
    assert_eq!(sent(&mut rt), b"\x1b[A\x1b[A");
}

#[test]
fn shift_page_up_pages_through_history() {
    let lines: String = (0..100).map(|i| format!("line {i}\r\n")).collect();
    let mut rt = runtime(&lines);
    press(
        &mut rt,
        Key::PageUp,
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    assert_eq!(with_terminal(&mut rt, |t| t.display_offset()), 23);
    assert!(sent(&mut rt).is_empty());
}

#[test]
fn synchronized_output_holds_the_frame_until_it_ends() {
    let mut rt = runtime("$ ");
    let before = rt.state.screen.caret.clone();
    feed(&mut rt, "\x1b[?2026habc");
    assert_eq!(rt.state.screen.caret, before, "held mid-update");
    feed(&mut rt, "\x1b[?2026l");
    assert_ne!(rt.state.screen.caret, before, "drawn when the update ends");
    feed(&mut rt, "\x1b[?2026hdef");
    let held = rt.state.screen.caret.clone();
    for _ in 0..12 {
        rt.frame(FRAME);
    }
    assert_ne!(
        rt.state.screen.caret, held,
        "drawn anyway after the hold limit"
    );
}

#[test]
fn leaving_a_full_screen_program_reuses_the_rows_it_covered() {
    let lines: String = (0..30)
        .map(|i| format!("\x1b[3{}mline {i}\x1b[0m\r\n", i % 8))
        .collect();
    let mut rt = runtime(&lines);
    let before: Vec<_> = rt.state.screen.rows().to_vec();
    feed(&mut rt, "\x1b[?1049h\x1b[2J\x1b[Hvim");
    feed(&mut rt, "\x1b[?1049l");
    let after = rt.state.screen.rows();
    let reused = before
        .iter()
        .zip(after)
        .filter(|(a, b)| std::rc::Rc::ptr_eq(a, b))
        .count();
    assert!(
        reused >= 23,
        "{reused} of 24 rows came back without shaping"
    );
}

#[test]
fn the_cursor_follows_the_terminal() {
    let mut rt = runtime("$ ");
    assert!(rt.find("caret").is_some());
    feed(&mut rt, "\x1b[6 q");
    assert_eq!(
        rt.state.screen.caret.as_ref().map(|c| c.shape),
        Some(termy_engine::CursorShape::Bar)
    );
    feed(&mut rt, "\x1b[?25l");
    assert!(rt.state.screen.caret.is_none());
    assert!(rt.find("caret").is_none(), "a hidden cursor isn't drawn");
    feed(&mut rt, "\x1b[?25h");
    assert!(rt.find("caret").is_some());
}

#[test]
fn the_grid_reaches_assistive_technology_as_a_terminal() {
    let rt = runtime("hello from termy");
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains(r#""role":"terminal""#), "{tree}");
    assert!(
        tree.contains(r#""selection":[1,16,1,16]"#),
        "the cursor is the reader's caret: {tree}"
    );
}

#[test]
fn unchanged_rows_are_not_rebuilt() {
    let lines: String = (0..30)
        .map(|i| format!("\x1b[3{}mline {i}\x1b[0m\r\n", i % 8))
        .collect();
    let mut rt = runtime(&lines);
    let before: Vec<_> = rt.state.screen.rows().to_vec();
    feed(&mut rt, "x");
    let after = rt.state.screen.rows();
    let same = before
        .iter()
        .zip(after)
        .filter(|(a, b)| std::rc::Rc::ptr_eq(a, b))
        .count();
    assert_eq!(same, 23, "only the cursor's row changed");
    feed(&mut rt, "\r\n\r\n");
    let moved = rt.state.screen.rows();
    let reused = moved
        .iter()
        .filter(|r| before.iter().any(|b| std::rc::Rc::ptr_eq(b, r)))
        .count();
    assert!(
        reused >= 21,
        "scrolled rows are reused, not shaped again ({reused})"
    );
}

#[test]
fn the_shell_exiting_closes_the_window() {
    let config = Config::default();
    let metrics = Metrics::measure(&config);
    let spec = app::spec(&metrics);
    let size = spec.size;
    let app = App::new(spec).init(move || {
        let mut term = Term::new(config.clone(), metrics);
        let pty = PtyOptions {
            program: Some("/bin/sh".to_owned()),
            args: vec!["-c".to_owned(), "printf done".to_owned()],
            env: Vec::new(),
            cwd: None,
            cols: 80,
            rows: 24,
        };
        let opts = SessionOptions {
            pty,
            terminal: config.terminal_options(80, 24),
        };
        term.backend = Backend::Live(Session::spawn(opts, || {}).expect("spawn sh"));
        term
    });
    let mut rt = app::hooks(app).headless_runtime(size, Env::new(true, 2.0));
    for _ in 0..300 {
        rt.frame(FRAME);
        if let Some(request) = rt.take_shell_request() {
            assert_eq!(request, Shell::Close);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("the window stayed open after the shell exited");
}

#[test]
fn links_underline_under_the_pointer_and_open_with_ctrl_click() {
    let mut rt = runtime(
        "\x1b]8;;https://example.com/docs\x1b\\the docs\x1b]8;;\x1b\\ and \x1b]8;;javascript:alert(1)\x1b\\bad\x1b]8;;\x1b\\",
    );
    let before = rt.state.screen.rows()[0].clone();
    let (x, y) = cell(&rt, 2, 0);
    rt.pointer_move(x, y);
    rt.frame(FRAME);
    assert_eq!(
        rt.state.hover.as_ref().map(|l| l.uri()),
        Some("https://example.com/docs")
    );
    assert!(
        !std::rc::Rc::ptr_eq(&before, &rt.state.screen.rows()[0]),
        "the link's row is redrawn underlined"
    );
    rt.physical_input(PhysicalInput::Modifiers(ctrl()));
    rt.pointer_down(x, y);
    rt.frame(FRAME);
    rt.pointer_up(x, y);
    rt.frame(FRAME);
    assert_eq!(rt.take_url_requests(), ["https://example.com/docs"]);
    assert!(
        rt.state.selection().is_none(),
        "the click opens, it doesn't select"
    );
    let (x, y) = cell(&rt, 14, 0);
    rt.pointer_move(x, y);
    rt.frame(FRAME);
    rt.pointer_down(x, y);
    rt.frame(FRAME);
    rt.pointer_up(x, y);
    rt.frame(FRAME);
    assert!(
        rt.take_url_requests().is_empty(),
        "only web, mail, ftp and file links open"
    );
    rt.physical_input(PhysicalInput::Modifiers(Mods::default()));
    let (x, y) = cell(&rt, 30, 5);
    rt.pointer_move(x, y);
    rt.frame(FRAME);
    assert!(rt.state.hover.is_none());
}

#[test]
fn the_bell_tints_a_focused_window_for_a_moment() {
    let mut rt = runtime("$ ");
    feed(&mut rt, "\x07");
    assert!(rt.find("bell").is_some());
    for _ in 0..12 {
        rt.frame(FRAME);
    }
    assert!(rt.find("bell").is_none());
}

#[test]
fn the_working_directory_follows_osc_7() {
    let mut rt = runtime("\x1b]7;file://capy-box/home/lasse/my%20src\x07");
    rt.frame(FRAME);
    assert_eq!(
        rt.state.cwd.as_deref(),
        Some(std::path::Path::new("/home/lasse/my src"))
    );
}

#[test]
fn dragging_a_selection_past_the_top_scrolls_history() {
    let lines: String = (0..100).map(|i| format!("line {i}\r\n")).collect();
    let mut rt = runtime(&lines);
    let (x, y) = cell(&rt, 3, 5);
    rt.pointer_down(x, y);
    rt.frame(FRAME);
    rt.pointer_move(x, y - 20.0);
    rt.frame(FRAME);
    rt.pointer_move(x, -15.0);
    for _ in 0..10 {
        rt.frame(0.05);
    }
    let scrolled = with_terminal(&mut rt, |t| t.display_offset());
    assert!(scrolled >= 5, "scrolled {scrolled} lines");
    rt.pointer_move(x, y);
    rt.frame(0.05);
    for _ in 0..10 {
        rt.frame(0.05);
    }
    assert_eq!(
        with_terminal(&mut rt, |t| t.display_offset()),
        scrolled,
        "stops once back inside"
    );
    rt.pointer_up(x, y);
    rt.frame(FRAME);
    let text = rt.state.selected_text();
    assert!(
        text.lines().count() > 10,
        "the selection reaches the lines scrolled in: {text:?}"
    );
}

#[test]
fn lone_modifiers_reach_kittys_report_all_keys() {
    let mut rt = runtime("$ ");
    let shift = |pressed| KeyEvent {
        key: Key::Modifier {
            modifier: Modifier::ShiftLeft,
            pressed,
        },
        mods: Mods {
            shift: pressed,
            ..Mods::default()
        },
    };
    rt.key(shift(true));
    rt.frame(FRAME);
    assert!(
        sent(&mut rt).is_empty(),
        "legacy mode sends nothing for Shift alone"
    );
    feed(&mut rt, "\x1b[>8u");
    rt.key(shift(true));
    rt.frame(FRAME);
    assert_eq!(sent(&mut rt), b"\x1b[57441;2u");
}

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
    assert_eq!(rt.state.size, (200, 50));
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
    if let Backend::Local(local) = &mut rt.state.backend {
        local.terminal.feed(bytes.as_bytes());
    }
}

mod input;
mod live;
mod search;
mod selection;
