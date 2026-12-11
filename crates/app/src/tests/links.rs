//! Plain-text URLs and paths (`[links]`): underlined while the open modifier is held, opened
//! by a click with it; paths only once found on disk.

use std::time::{Duration, Instant};

use super::*;
use crate::links::{Link, Target};

fn open_key(pressed: bool) -> KeyEvent {
    KeyEvent {
        key: Key::Modifier {
            modifier: if cfg!(target_os = "macos") {
                Modifier::SuperLeft
            } else {
                Modifier::ControlLeft
            },
            pressed,
        },
        mods: if pressed {
            open_mods()
        } else {
            Mods::default()
        },
    }
}

/// A runtime whose app handle works, so path checks come back.
fn runtime_with_handle(output: &str, prepare: impl FnOnce(&mut Term) + 'static) -> Runtime<Term> {
    let config = Config::default();
    let metrics = Metrics::measure(&config, 2.0);
    let spec = app::spec(&metrics);
    let size = spec.size;
    let output = output.to_owned();
    let app = App::new(spec).init(move || {
        let mut term = Term::new(config, &metrics);
        prepare(&mut term);
        term.show(output.as_bytes());
        term
    });
    let handle = app.handle();
    let mut rt = app::hooks(app).headless_runtime(size, Env::new(true, 2.0));
    rt.frame(0.0);
    rt.state.handle = Some(handle);
    rt.frame(FRAME);
    rt
}

fn hover(rt: &mut Runtime<Term>, col: u16, row: u16) {
    let (x, y) = cell(rt, col, row);
    rt.pointer_move(x, y);
    rt.frame(FRAME);
}

fn click(rt: &mut Runtime<Term>, col: u16, row: u16) {
    let (x, y) = cell(rt, col, row);
    rt.pointer_down(x, y);
    rt.frame(FRAME);
    rt.pointer_up(x, y);
    rt.frame(FRAME);
}

/// Frames until `done`, for at most `ms` milliseconds.
fn until(rt: &mut Runtime<Term>, ms: u64, done: impl Fn(&Runtime<Term>) -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(ms) {
        rt.frame(FRAME);
        if done(rt) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    false
}

fn link(rt: &Runtime<Term>) -> Option<Link> {
    rt.state.pane().links.link.clone()
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("termy-links-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/main.rs"), "fn main() {}\n").unwrap();
    dir
}

#[test]
fn replacing_a_url_on_the_same_cells_never_opens_the_old_target() {
    let mut rt = runtime("https://old.example");
    rt.physical_input(PhysicalInput::Modifiers(open_mods()));
    hover(&mut rt, 8, 0);
    assert_eq!(
        link(&rt).unwrap().target,
        Target::Url("https://old.example".into())
    );
    feed(&mut rt, "\rhttps://new.example");
    click(&mut rt, 8, 0);
    assert!(
        rt.take_url_requests().is_empty(),
        "the displayed target changed"
    );
    assert_eq!(
        link(&rt).unwrap().target,
        Target::Url("https://new.example".into())
    );
    click(&mut rt, 8, 0);
    assert_eq!(rt.take_url_requests(), ["https://new.example"]);
}

#[test]
fn a_url_underlines_while_the_modifier_is_held_and_opens_on_click() {
    let mut rt = runtime("see https://example.com/docs, then go");
    let before = rt.state.pane().screen.rows()[0].clone();
    hover(&mut rt, 8, 0);
    assert_eq!(link(&rt), None, "nothing without the modifier");

    rt.key(open_key(true));
    rt.frame(FRAME);
    let l = link(&rt).expect("pressing the modifier over the URL underlines it");
    assert_eq!(l.target, Target::Url("https://example.com/docs".into()));
    assert_eq!((l.start.col, l.end.col), (4, 27));
    assert!(
        !std::rc::Rc::ptr_eq(&before, &rt.state.pane().screen.rows()[0]),
        "the row is redrawn underlined"
    );
    rt.physical_input(PhysicalInput::Modifiers(open_mods()));
    click(&mut rt, 20, 0);
    assert_eq!(rt.take_url_requests(), ["https://example.com/docs"]);
    assert!(
        rt.state.selection().is_none(),
        "the click opens, it doesn't select"
    );

    hover(&mut rt, 33, 0);
    assert_eq!(link(&rt), None, "off the URL");
    hover(&mut rt, 10, 0);
    assert!(link(&rt).is_some());
    rt.key(open_key(false));
    rt.physical_input(PhysicalInput::Modifiers(Mods::default()));
    rt.frame(FRAME);
    assert_eq!(link(&rt), None, "releasing the modifier drops it");
    assert!(!rt.state.pane().links.held);
    click(&mut rt, 10, 0);
    assert!(
        rt.take_url_requests().is_empty(),
        "a plain click doesn't open"
    );
}

#[test]
fn a_path_shows_once_found_and_opens_in_the_editor_at_its_line() {
    let dir = scratch("open");
    let cwd = dir.to_string_lossy().into_owned();
    let marker = dir.join("opened");
    let template = format!(
        r#"/bin/sh -c 'printf "%s %s:%s" "$1" "$2" "$3" > "$4"' editor "{{path}}" {{line}} {{col}} "{}""#,
        marker.display()
    );
    let mut rt = runtime_with_handle(
        &format!("\x1b]7;file://h{cwd}\x07  --> src/main.rs:12:5\r\nsrc/missing.rs:1\r\n src/"),
        move |s| {
            s.config.links.file_opener = termy_engine::config::FileOpener::Editor;
            s.config.links.editor = template;
        },
    );
    rt.physical_input(PhysicalInput::Modifiers(open_mods()));
    hover(&mut rt, 8, 0);
    assert!(
        until(&mut rt, 2000, |rt| link(rt).is_some()),
        "the path is found"
    );
    let l = link(&rt).unwrap();
    let path = format!("{cwd}/src/main.rs");
    assert_eq!(
        l.target,
        Target::Path {
            path: path.clone(),
            dir: false,
            line: Some(12),
            column: Some(5)
        }
    );
    assert_eq!((l.start.col, l.end.col), (6, 21));
    click(&mut rt, 20, 0);
    assert!(rt.take_url_requests().is_empty());
    let start = Instant::now();
    while !marker.exists() && start.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(
        std::fs::read_to_string(&marker).unwrap(),
        format!("{path} 12:5")
    );

    hover(&mut rt, 3, 1);
    assert!(
        !until(&mut rt, 200, |rt| link(rt).is_some()),
        "a missing file isn't a link"
    );

    hover(&mut rt, 2, 2);
    assert!(until(&mut rt, 2000, |rt| link(rt).is_some()));
    assert!(matches!(
        link(&rt).unwrap().target,
        Target::Path { dir: true, .. }
    ));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn osc8_links_open_with_the_modifier_and_win_over_detection() {
    let mut rt = runtime("\x1b]8;;https://a.example\x1b\\https://b.example\x1b]8;;\x1b\\");
    rt.physical_input(PhysicalInput::Modifiers(open_mods()));
    hover(&mut rt, 3, 0);
    assert_eq!(link(&rt), None);
    assert!(rt.state.pane().links.held);
    assert_eq!(
        rt.state.pane().hover.as_ref().map(|l| l.uri()),
        Some("https://a.example")
    );
    click(&mut rt, 3, 0);
    assert_eq!(rt.take_url_requests(), ["https://a.example"]);
}

#[test]
fn links_turn_off_in_the_config() {
    let mut rt = runtime_with_handle("https://example.com src/", |s| {
        s.config.links.detect_urls = false;
        s.config.links.detect_paths = false;
    });
    rt.physical_input(PhysicalInput::Modifiers(open_mods()));
    hover(&mut rt, 3, 0);
    assert_eq!(link(&rt), None);
}
