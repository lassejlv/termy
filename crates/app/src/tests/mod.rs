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
    let metrics = Metrics::measure(&config, 2.0);
    let spec = app::spec(&metrics);
    let size = (spec.size.0, spec.size.1 + titlebar());
    let output = output.to_owned();
    let app = App::new(spec).init(move || {
        let mut term = Term::new(config, &metrics);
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
    match &mut rt.state.pane_mut().backend {
        Backend::Local(local) => std::mem::take(&mut local.sent),
        _ => panic!("tests run on a local terminal"),
    }
}

fn feed(rt: &mut Runtime<Term>, bytes: &str) {
    if let Backend::Local(local) = &mut rt.state.pane_mut().backend {
        local.terminal.feed(bytes.as_bytes());
    }
    rt.frame(FRAME);
}

/// Answers the native dialog up (headless, it waits in `Extras::asking`) with button `choice`.
fn answer(rt: &mut Runtime<Term>, choice: Option<usize>) {
    assert!(rt.state.extras.asking.is_some(), "a dialog is up");
    rt.update(move |s, tx| s.answer_asked(choice, tx));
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

fn titlebar() -> f32 {
    if crate::chrome::mac() {
        crate::chrome::BAND
    } else {
        0.0
    }
}

/// Cmd on macOS, Ctrl+Shift on the other platforms.
fn shortcut() -> Mods {
    Mods {
        shift: !cfg!(target_os = "macos"),
        ..open_mods()
    }
}

/// The default `[links] open_modifier`: ⌘ on macOS, Ctrl elsewhere.
fn open_mods() -> Mods {
    if cfg!(target_os = "macos") {
        Mods {
            logo: true,
            cmd: true,
            ..Mods::default()
        }
    } else {
        ctrl()
    }
}

/// The centre of viewport cell `(col, row)` in window points.
fn cell(rt: &Runtime<Term>, col: u16, row: u16) -> (f32, f32) {
    let m = &rt.state.metrics;
    (
        m.pad[0] + (f32::from(col) + 0.5) * m.cell_w,
        rt.state.area_top + m.pad[1] + (f32::from(row) + 0.5) * m.cell_h,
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
    rt.state
        .pane_mut()
        .backend
        .with_terminal(f)
        .expect("a terminal")
}

#[test]
fn resizing_the_window_resizes_the_grid() {
    let mut rt = runtime("hello");
    let m = rt.state.metrics;
    assert_eq!(rt.state.pane().size, (80, 24));
    let (w, h) = m.window_size(100, 30);
    let h = h + rt.state.area_top;
    rt.set_viewport((w, h), 2.0);
    rt.frame(FRAME);
    rt.frame(FRAME);
    assert_eq!(rt.state.pane().size, (100, 30));
    assert_eq!(with_terminal(&mut rt, |t| (t.cols(), t.rows())), (100, 30));
    assert_eq!(rt.state.pane().screen.rows().len(), 30);
    rt.set_viewport((w - m.cell_w * 10.5, h - m.cell_h * 3.5), 2.0);
    rt.frame(FRAME);
    rt.frame(FRAME);
    assert_eq!(rt.state.pane().size, (89, 26));
}

#[test]
fn synchronized_output_holds_the_frame_until_it_ends() {
    let mut rt = runtime("$ ");
    let before = rt.state.pane().screen.caret.clone();
    feed(&mut rt, "\x1b[?2026habc");
    assert_eq!(rt.state.pane().screen.caret, before, "held mid-update");
    feed(&mut rt, "\x1b[?2026l");
    assert_ne!(
        rt.state.pane().screen.caret,
        before,
        "drawn when the update ends"
    );
    feed(&mut rt, "\x1b[?2026hdef");
    let held = rt.state.pane().screen.caret.clone();
    rt.frame(FRAME);
    assert_eq!(rt.state.pane().screen.caret, held, "still held");
    std::thread::sleep(std::time::Duration::from_millis(160));
    rt.frame(FRAME);
    assert_ne!(
        rt.state.pane().screen.caret,
        held,
        "drawn anyway after the hold limit"
    );
}

#[test]
fn leaving_a_full_screen_program_reuses_the_rows_it_covered() {
    let lines: String = (0..30)
        .map(|i| format!("\x1b[3{}mline {i}\x1b[0m\r\n", i % 8))
        .collect();
    let mut rt = runtime(&lines);
    let before: Vec<_> = rt.state.pane().screen.rows().to_vec();
    feed(&mut rt, "\x1b[?1049h\x1b[2J\x1b[Hvim");
    feed(&mut rt, "\x1b[?1049l");
    let after = rt.state.pane().screen.rows();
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
        rt.state.pane().screen.caret.as_ref().map(|c| c.shape),
        Some(termy_engine::CursorShape::Bar)
    );
    feed(&mut rt, "\x1b[?25l");
    assert!(rt.state.pane().screen.caret.is_none());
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
fn only_an_image_between_fills_and_text_splits_the_accessible_grid() {
    let mut rt = runtime("\x1b[41mLayered text\x1b[m");
    let initial = rt.state.pane().screen.rows().to_vec();
    let at = rt.find("grid").unwrap();
    assert!(rt.find("grid-fills").is_none());
    let original = rt.accessibility_json().to_string();
    for (z, layer, split) in [
        (-1_073_741_825, "BelowBackground", false),
        (-1_073_741_824, "Under", true),
        (-1_073_741_823, "Under", true),
        (-1, "Under", true),
        (0, "Over", false),
        (1, "Over", false),
    ] {
        let command = format!(
            "\x1b[s\x1b[H\x1b_Ga=T,f=24,s=1,v=1,i=7,c=12,r=1,C=1,z={z},q=2;/wAA\x1b\\\x1b[u"
        );
        feed(&mut rt, &command);
        assert_eq!(rt.find("grid-fills"), split.then_some(at), "z={z}");
        assert_eq!(rt.find(&format!("images-{layer}")), Some(at), "z={z}");
        assert_eq!(rt.find("grid"), Some(at));
        let tree = rt.accessibility_json().to_string();
        assert_eq!(tree.matches(r#""role":"terminal""#).count(), 1);
        assert_eq!(
            tree.matches("Layered text").count(),
            original.matches("Layered text").count()
        );
        assert!(tree.contains(r#""selection":[1,12,1,12]"#), "{tree}");
    }
    feed(&mut rt, "\x1b_Ga=d,d=A,q=2\x1b\\");
    assert!(rt.find("grid-fills").is_none());
    assert!(rt.find("images-Over").is_none());
    for (before, after) in initial.iter().zip(rt.state.pane().screen.rows()) {
        assert!(std::rc::Rc::ptr_eq(before, after));
    }
}

#[test]
fn unchanged_rows_are_not_rebuilt() {
    let lines: String = (0..30)
        .map(|i| format!("\x1b[3{}mline {i}\x1b[0m\r\n", i % 8))
        .collect();
    let mut rt = runtime(&lines);
    let before: Vec<_> = rt.state.pane().screen.rows().to_vec();
    feed(&mut rt, "x");
    let after = rt.state.pane().screen.rows();
    let same = before
        .iter()
        .zip(after)
        .filter(|(a, b)| std::rc::Rc::ptr_eq(a, b))
        .count();
    assert_eq!(same, 23, "only the cursor's row changed");
    feed(&mut rt, "\r\n\r\n");
    let moved = rt.state.pane().screen.rows();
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
    let metrics = Metrics::measure(&config, 2.0);
    let spec = app::spec(&metrics);
    let size = spec.size;
    let app = App::new(spec).init(move || {
        let mut term = Term::new(config.clone(), &metrics);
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
        term.pane_mut().backend = Backend::Live(Session::spawn(opts, || {}).expect("spawn sh"));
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
        rt.state.pane().cwd.as_deref(),
        Some(std::path::Path::new("/home/lasse/my src"))
    );
}

mod a11y;
mod bidi;
mod clipboard;
mod extras;
mod input;
mod links;
mod live;
mod motion;
mod mouse;
mod search;
mod selection;
mod status;
mod tabs;
mod timings;
