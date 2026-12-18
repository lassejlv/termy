//! Tabs and split panes through the window: opening, switching, moving and closing tabs;
//! splitting, focusing, resizing, zooming and closing panes; asking before closing a running
//! program; and where the band and the panes go.

use rune::ChromeInsets;
use termy_engine::Terminal;

use super::*;
use crate::chrome::BAND;
use crate::layout::PaneId;
use crate::tabs::{Closing, Confirm};
use std::rc::Rc;
use termy_engine::config::{PaneFocusEffect, TabCloseVisibility};

fn ctrl_alt() -> Mods {
    Mods {
        alt: true,
        ..open_mods()
    }
}

fn ctrl_shift_alt() -> Mods {
    if cfg!(target_os = "macos") {
        return Mods {
            shift: true,
            ..open_mods()
        };
    }
    Mods {
        alt: true,
        ..shortcut()
    }
}

fn alt() -> Mods {
    if cfg!(target_os = "macos") {
        return open_mods();
    }
    Mods {
        alt: true,
        ..Mods::default()
    }
}

/// Runs `f` on pane `id`'s terminal in the current tab.
fn on<R>(rt: &mut Runtime<Term>, id: PaneId, f: impl FnOnce(&mut Terminal) -> R) -> R {
    rt.state
        .tab_mut()
        .pane_mut(id)
        .expect("the pane")
        .backend
        .with_terminal(f)
        .expect("a terminal")
}

/// What the app wrote to pane `id`'s terminal since the last call.
fn sent_to(rt: &mut Runtime<Term>, id: PaneId) -> Vec<u8> {
    match &mut rt.state.tab_mut().pane_mut(id).expect("the pane").backend {
        Backend::Local(local) => std::mem::take(&mut local.sent),
        _ => panic!("tests run on local terminals"),
    }
}

fn ids(rt: &Runtime<Term>) -> Vec<PaneId> {
    rt.state.tab().panes.iter().map(|p| p.id).collect()
}

/// Each pane on screen: its id, its rectangle and its terminal's size.
fn panes(rt: &mut Runtime<Term>) -> Vec<(PaneId, [f32; 4], (u16, u16))> {
    let visible: Vec<(PaneId, [f32; 4])> =
        rt.state.tab().visible().map(|p| (p.id, p.rect)).collect();
    visible
        .into_iter()
        .map(|(id, rect)| (id, rect, on(rt, id, |t| (t.cols(), t.rows()))))
        .collect()
}

#[test]
fn a_new_tab_runs_its_own_terminal_below_a_tab_bar() {
    let mut rt = runtime("first tab");
    assert_eq!(
        rt.state.area_top,
        titlebar(),
        "no bar with one tab under a native frame"
    );
    let rows = rt.state.pane().size.1;
    press(&mut rt, Key::Command('t'), shortcut());
    rt.frame(FRAME);
    assert_eq!((rt.state.tabs.len(), rt.state.active), (2, 1));
    assert_eq!(rt.state.area_top, BAND);
    assert!(
        if titlebar() == 0.0 {
            rt.state.pane().size.1 < rows
        } else {
            rt.state.pane().size.1 == rows
        },
        "the panes give the bar its room"
    );
    assert!(!with_terminal(&mut rt, |t| t.text()).contains("first tab"));
    press(&mut rt, text("x"), Mods::default());
    let second = rt.state.tab().focus;
    assert_eq!(sent_to(&mut rt, second), b"x");
    press(&mut rt, text("1"), alt());
    assert_eq!(rt.state.active, 0);
    assert!(with_terminal(&mut rt, |t| t.text()).contains("first tab"));
    assert!(
        sent(&mut rt).is_empty(),
        "the other tab's typing stayed there"
    );
}

#[test]
fn tabs_cycle_and_move() {
    let mut rt = runtime("");
    for _ in 0..2 {
        press(&mut rt, Key::Command('t'), shortcut());
    }
    let order: Vec<PaneId> = rt.state.tabs.iter().map(|t| t.focus).collect();
    assert_eq!(rt.state.active, 2);
    press(&mut rt, Key::Tab, ctrl());
    assert_eq!(rt.state.active, 0, "the next tab wraps around");
    press(
        &mut rt,
        Key::Tab,
        Mods {
            shift: true,
            ..ctrl()
        },
    );
    assert_eq!(rt.state.active, 2);
    press(
        &mut rt,
        if cfg!(target_os = "macos") {
            Key::Left
        } else {
            Key::PageUp
        },
        Mods {
            shift: true,
            ..open_mods()
        },
    );
    let moved: Vec<PaneId> = rt.state.tabs.iter().map(|t| t.focus).collect();
    assert_eq!(moved, [order[0], order[2], order[1]]);
    assert_eq!(rt.state.active, 1);
    press(&mut rt, text("9"), alt());
    assert_eq!(rt.state.active, 2, "select_tab_9 is the last tab");
}

#[test]
fn closing_tabs_keeps_the_window_until_the_last() {
    let mut rt = runtime("");
    press(&mut rt, Key::Command('t'), shortcut());
    press(&mut rt, Key::Command('w'), shortcut());
    assert_eq!(rt.state.tabs.len(), 1);
    assert!(rt.take_shell_request().is_none());
    rt.frame(FRAME);
    assert_eq!(
        rt.state.area_top,
        titlebar(),
        "the bar goes with the second tab"
    );
    press(&mut rt, Key::Command('w'), shortcut());
    assert_eq!(rt.take_shell_request(), Some(Shell::Close));
}

#[test]
fn splitting_shares_the_pane_and_fits_each_terminal_to_its_half() {
    let mut rt = runtime("");
    let (cols, rows) = rt.state.pane().size;
    let area = rt.state.area;
    press(&mut rt, Key::Command('d'), shortcut());
    let p = panes(&mut rt);
    assert_eq!(p.len(), 2);
    assert!(rt.find("tab-0").is_none(), "a split is still one tab");
    assert!(rt.find("new-tab").is_none());
    assert_eq!(
        rt.state.tab().focus,
        p[1].0,
        "the new pane has the keyboard"
    );
    let m = rt.state.metrics;
    for (id, rect, size) in &p {
        assert_eq!(*size, m.grid_size(rect[2], rect[3]), "pane {id}");
        assert_eq!(size.1, rows);
        assert!(size.0 < cols / 2 + 1);
    }
    assert_eq!(
        p[0].1[2] + p[1].1[2] + 1.0,
        area[2],
        "the halves and the divider fill it"
    );
    press(&mut rt, Key::Command('d'), ctrl_shift_alt());
    let p = panes(&mut rt);
    assert_eq!(p.len(), 3);
    assert!(p[2].2.1 < rows / 2 + 1, "split down halves the rows");
}

#[test]
fn keys_and_clicks_reach_the_focused_pane() {
    let mut rt = runtime("");
    press(&mut rt, Key::Command('d'), shortcut());
    let [left, right] = ids(&rt)[..] else {
        panic!("two panes")
    };
    press(&mut rt, text("r"), Mods::default());
    press(&mut rt, Key::Left, ctrl_alt());
    assert_eq!(rt.state.tab().focus, left);
    press(&mut rt, text("l"), Mods::default());
    assert_eq!(sent_to(&mut rt, right), b"r");
    assert_eq!(sent_to(&mut rt, left), b"l");
    let r = rt.state.tab().pane(right).unwrap().rect;
    rt.pointer_down(r[0] + 40.0, r[1] + 40.0);
    rt.frame(FRAME);
    rt.pointer_up(r[0] + 40.0, r[1] + 40.0);
    rt.frame(FRAME);
    assert_eq!(
        rt.state.tab().focus,
        right,
        "a click focuses the pane under it"
    );
    press(&mut rt, Key::Right, ctrl_alt());
    assert_eq!(rt.state.tab().focus, right, "nothing further right");
}

#[test]
fn resizing_moves_the_divider_and_equalizing_evens_it_out() {
    let mut rt = runtime("");
    press(&mut rt, Key::Command('d'), shortcut());
    let before = panes(&mut rt);
    let resize = if cfg!(target_os = "macos") {
        Mods {
            ctrl: true,
            ..open_mods()
        }
    } else {
        ctrl_shift_alt()
    };
    press(&mut rt, Key::Left, resize);
    let after = panes(&mut rt);
    assert!(after[0].1[2] < before[0].1[2] && after[1].1[2] > before[1].1[2]);
    assert!(
        after[1].2.0 > before[1].2.0,
        "the right terminal gained columns"
    );
    press(&mut rt, Key::Command('='), resize);
    assert_eq!(panes(&mut rt), before);
}

#[test]
fn dragging_a_divider_moves_it() {
    let mut rt = runtime("");
    press(&mut rt, Key::Command('d'), shortcut());
    let before = panes(&mut rt);
    let x = before[1].1[0] - 0.5;
    let y = rt.state.area_top + 100.0;
    rt.pointer_down(x, y);
    rt.frame(FRAME);
    rt.pointer_move(x + 60.0, y);
    rt.frame(FRAME);
    rt.pointer_up(x + 120.0, y);
    rt.frame(FRAME);
    let after = panes(&mut rt);
    assert_eq!(after[0].1[2], before[0].1[2] + 120.0, "{after:?}");
    assert!(after[0].2.0 > before[0].2.0);
}

#[test]
fn zoom_shows_the_focused_pane_alone_and_back() {
    let mut rt = runtime("");
    press(&mut rt, Key::Command('d'), shortcut());
    let split = panes(&mut rt);
    press(
        &mut rt,
        Key::Enter,
        Mods {
            shift: true,
            ..open_mods()
        },
    );
    let zoomed = panes(&mut rt);
    assert_eq!(zoomed.len(), 1);
    assert_eq!(zoomed[0].1, rt.state.area);
    press(
        &mut rt,
        Key::Enter,
        Mods {
            shift: true,
            ..open_mods()
        },
    );
    assert_eq!(panes(&mut rt), split);
}

#[test]
fn closing_a_pane_gives_its_place_to_its_sibling() {
    let mut rt = runtime("");
    let whole = panes(&mut rt);
    press(&mut rt, Key::Command('d'), shortcut());
    let [left, _] = ids(&rt)[..] else {
        panic!("two panes")
    };
    press(&mut rt, Key::Command('w'), shortcut());
    assert_eq!(ids(&rt), [left]);
    assert_eq!(rt.state.tab().focus, left);
    assert_eq!(panes(&mut rt), whole);
    assert!(rt.take_shell_request().is_none());
}

#[test]
fn a_titlebar_band_keeps_the_panes_clear_of_the_window_controls() {
    let mut rt = runtime("");
    let mut insets = ChromeInsets::default();
    insets.trailing = 138.0;
    insets.height = BAND;
    rt.set_chrome_insets(insets);
    rt.frame(FRAME);
    rt.frame(FRAME);
    assert_eq!(
        rt.state.area_top, BAND,
        "the panes start below the titlebar"
    );
    let rows = rt.state.pane().size.1;
    press(&mut rt, Key::Command('='), open_mods());
    assert_eq!(
        rt.state.area_top, BAND,
        "the band keeps its height at any font size"
    );
    assert!(rt.state.pane().size.1 < rows);
    assert!(rt.find("tab-0").is_none(), "one tab: the window's title");
    press(&mut rt, Key::Command('t'), shortcut());
    assert!(rt.find("tab-1").is_some(), "the second tab brings the tabs");
    assert_eq!(rt.state.area_top, BAND);
}

#[test]
fn a_revealed_full_screen_menu_bar_pushes_the_panes_down() {
    let mut rt = runtime("");
    rt.set_full_screen(true);
    rt.set_full_screen_top_inset(24.0);
    rt.frame(FRAME);
    rt.frame(FRAME);
    assert_eq!(rt.state.area_top, 24.0);
}

#[test]
fn closing_a_tab_follows_its_id_and_a_late_answer_cannot_authorize_another_request() {
    let mut rt = runtime("");
    let order = three_tabs(&mut rt);
    run_cat(&mut rt);
    rt.update(|s, tx| s.close_tab(2, tx));
    rt.frame(FRAME);
    rt.update(|s, tx| s.remove_tab(0, tx));
    answer(&mut rt, Some(1));
    assert_eq!(rt.state.tabs.len(), 1);
    assert_eq!(rt.state.tab().focus, order[1]);

    press(&mut rt, Key::Command('t'), shortcut());
    run_cat(&mut rt);
    rt.update(|s, tx| s.close_tab(1, tx));
    rt.frame(FRAME);
    rt.update(|s, tx| {
        s.remove_tab(1, tx);
        assert!(s.confirm.is_none());
        s.clipboard_read(s.tab().focus, b'c', true, tx);
    });
    answer(&mut rt, Some(1));
    assert!(matches!(rt.state.confirm, Some(Confirm::ClipboardRead(..))));
    answer(&mut rt, Some(0));
}

#[test]
fn closing_a_running_program_asks_first() {
    let mut rt = runtime("");
    run_cat(&mut rt);
    assert_eq!(rt.state.pane().running().as_deref(), Some("cat"));
    press(&mut rt, Key::Command('w'), shortcut());
    assert!(rt.state.confirm.is_some(), "a close to confirm");
    let dialog = rt.state.extras.asking.as_ref().expect("a native dialog");
    assert_eq!(dialog.message, "Close this pane?");
    assert_eq!(dialog.detail, "cat is still running. Closing ends it.");
    assert_eq!(dialog.buttons, ["Cancel", "Close"]);
    press(&mut rt, Key::Enter, Mods::default());
    assert!(rt.state.confirm.is_some(), "keys don't answer it");
    answer(&mut rt, Some(0));
    assert!(rt.state.confirm.is_none());
    assert!(rt.take_shell_request().is_none(), "cancelled");
    press(&mut rt, Key::Command('w'), shortcut());
    answer(&mut rt, Some(1));
    assert_eq!(rt.take_shell_request(), Some(Shell::Close));
}

#[test]
fn the_splits_scene_shows_both_panes() {
    let scene = crate::scenes::SCENES
        .iter()
        .find(|(name, _)| *name == "splits")
        .expect("the scene")
        .1;
    let mut rt = runtime_with("", scene);
    rt.frame(FRAME);
    assert_eq!(rt.state.active, 1);
    assert_eq!(rt.state.tab().panes.len(), 2);
    let [left, right] = [0, 1].map(|i| {
        let pane = &mut rt.state.tab_mut().panes[i];
        assert!(pane.rect[2] > 0.0, "pane {} laid out", pane.id);
        pane.backend
            .with_terminal(|t| t.text())
            .expect("a terminal")
    });
    assert!(left.contains("build.sh"), "{left}");
    assert!(right.contains("count_lines"), "{right}");
}

/// Runs `cat` as its own job in the focused pane and returns once it is the foreground
/// process: the line written comes back twice, the tty's echo and then cat's copy.
fn run_cat(rt: &mut Runtime<Term>) {
    run_job(rt, "set -m; cat", b"go\n", |text| {
        text.matches("go").count() >= 2
    });
}

/// Runs `script` under `/bin/sh` in the focused pane and waits for the expected output.
fn run_job(rt: &mut Runtime<Term>, script: &str, input: &[u8], ready: impl Fn(&str) -> bool) {
    let config = Config::default();
    let pty = PtyOptions {
        program: Some("/bin/sh".to_owned()),
        args: vec!["-c".to_owned(), script.to_owned()],
        env: Vec::new(),
        cwd: None,
        cols: 80,
        rows: 24,
    };
    let opts = SessionOptions {
        pty,
        terminal: config.terminal_options(80, 24),
    };
    let (woke, wakes) = std::sync::mpsc::channel();
    let session = Session::spawn(opts, move || {
        let _ = woke.send(());
    })
    .expect("spawn sh");
    if !input.is_empty() {
        session.write(input);
    }
    rt.state.pane_mut().backend = Backend::Live(session);
    let shown = |rt: &mut Runtime<Term>| {
        let text = rt.state.pane_mut().backend.with_terminal(|t| t.text());
        text.is_some_and(|text| ready(&text))
    };
    while !shown(rt) {
        wakes
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the job answers");
    }
}

/// What a close asks about in the focused pane once `until` holds of it, polling for ten
/// seconds at most.
fn running_once(rt: &mut Runtime<Term>, until: impl Fn(&Option<String>) -> bool) -> Option<String> {
    let started = std::time::Instant::now();
    loop {
        let running = rt.state.pane().running();
        if until(&running) || started.elapsed().as_secs() >= 10 {
            return running;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[test]
fn a_shell_at_its_marked_prompt_closes_without_asking_however_deep() {
    let mut rt = runtime("");
    let marks = r"$(printf '\033]133;D\033\\\033]133;A\033\\')";
    let script = format!(r#"set -m; PS1="{marks}inner$ " sh -i"#);
    // Leave the shell idle: cat's echo probe would launch a program named `go`.
    run_job(&mut rt, &script, b"", |text| text.contains("inner$"));
    // macOS reports the executable behind sh (normally bash) as the process name.
    let shell = running_once(&mut rt, Option::is_some);
    assert!(
        matches!(shell.as_deref(), Some("sh" | "bash" | "dash" | "zsh")),
        "a nested shell that hasn't marked a command yet: asked about {shell:?}"
    );
    let command = r"printf '\033]133;C\033\\'";
    let write =
        |rt: &mut Runtime<Term>, line: String| rt.state.pane_mut().backend.write(line.as_bytes());
    write(&mut rt, format!("{command}; true\n"));
    assert_eq!(
        running_once(&mut rt, Option::is_none),
        None,
        "back at its marked prompt: no running program"
    );
    write(&mut rt, format!("{command}; cat\n"));
    assert_eq!(
        running_once(&mut rt, |name| name.as_deref() == Some("cat")).as_deref(),
        Some("cat")
    );
}

#[test]
fn closes_skip_the_question_when_running_programs_dont_warn() {
    let mut rt = runtime_with("", |s| {
        s.config.general.warn_on_quit_with_running_process = false;
    });
    run_cat(&mut rt);
    rt.update(|s, tx| {
        let _ = crate::app::on_close_request(s, tx);
    });
    assert!(rt.state.confirm.is_none());
}

#[test]
fn warn_on_quit_asks_before_every_close_of_the_window() {
    let mut rt = runtime_with("", |s| s.config.general.warn_on_quit = true);
    rt.update(|s, tx| {
        let _ = crate::app::on_close_request(s, tx);
    });
    rt.frame(FRAME);
    assert!(matches!(
        rt.state.confirm,
        Some(Confirm::Close(Closing::Window, None))
    ));
    let dialog = rt.state.extras.asking.as_ref().expect("a native dialog");
    assert_eq!(dialog.message, "Close this window?");
    assert!(rt.find("confirm").is_none(), "nothing drawn in the window");
}

#[test]
fn explicit_titles_name_the_tab_and_close_buttons_follow_the_config() {
    let mut rt = runtime_with("", |s| {
        s.config.tabs.tab_close_visibility = TabCloseVisibility::Always;
    });
    feed(&mut rt, "\x1b]2;termy:tab:Build\x07");
    let label = crate::title::tab(rt.state.tab(), &rt.state.config.tabs);
    assert_eq!(label, "Build");
    assert!(rt.find("close").is_none(), "a lone tab has no close button");
    press(&mut rt, Key::Command('t'), shortcut());
    assert!(rt.find("close").is_some(), "always shown");
}

#[test]
fn holding_the_tab_switch_modifier_numbers_the_tabs() {
    let mut rt = runtime("");
    press(&mut rt, Key::Command('t'), shortcut());
    let held = |pressed| KeyEvent {
        key: Key::Modifier {
            modifier: if cfg!(target_os = "macos") {
                Modifier::SuperLeft
            } else {
                Modifier::AltLeft
            },
            pressed,
        },
        mods: if pressed { alt() } else { Mods::default() },
    };
    rt.key(held(true));
    rt.frame(FRAME);
    assert!(rt.state.tab_hints);
    assert!(rt.find("hint").is_some());
    rt.key(held(false));
    rt.frame(FRAME);
    assert!(rt.find("hint").is_none());
}

/// Three tabs and the ids of their panes, in tab order.
fn three_tabs(rt: &mut Runtime<Term>) -> Vec<PaneId> {
    press(rt, Key::Command('t'), shortcut());
    press(rt, Key::Command('t'), shortcut());
    tab_order(rt)
}

fn tab_order(rt: &Runtime<Term>) -> Vec<PaneId> {
    rt.state.tabs.iter().map(|t| t.panes[0].id).collect()
}

#[test]
fn dragging_a_tab_moves_it_and_a_click_only_selects() {
    let mut rt = runtime("");
    let ids = three_tabs(&mut rt);
    let (a, y) = rt.find("tab-0").expect("tab 0");
    let (b, _) = rt.find("tab-1").expect("tab 1");
    let step = b - a;
    rt.pointer_down(a, y);
    rt.frame(FRAME);
    rt.pointer_move(a + 2.0, y);
    rt.frame(FRAME);
    rt.pointer_up(a + 2.0, y);
    rt.frame(FRAME);
    assert_eq!(tab_order(&rt), ids, "within the slop: a click");
    assert_eq!(rt.state.active, 0, "which shows the tab");
    rt.pointer_down(a, y);
    rt.frame(FRAME);
    for i in 1..=8 {
        rt.pointer_move(a + step * 2.0 * i as f32 / 8.0, y);
        rt.frame(FRAME);
    }
    rt.pointer_up(a + step * 2.0, y);
    rt.frame(FRAME);
    assert_eq!(
        tab_order(&rt),
        [ids[1], ids[2], ids[0]],
        "dropped two places on"
    );
    assert_eq!(rt.state.active, 2, "the dragged tab stays current");
}

#[test]
fn a_tab_dragged_past_the_end_clamps_and_escape_cancels() {
    let mut rt = runtime("");
    let ids = three_tabs(&mut rt);
    let (c, y) = rt.find("tab-2").expect("tab 2");
    rt.pointer_down(c, y);
    rt.frame(FRAME);
    rt.pointer_move(1.0, y);
    rt.frame(FRAME);
    rt.pointer_up(1.0, y);
    rt.frame(FRAME);
    assert_eq!(
        tab_order(&rt),
        [ids[2], ids[0], ids[1]],
        "clamped to the first place"
    );
    let (a, y) = rt.find("tab-0").expect("tab 0");
    rt.pointer_down(a, y);
    rt.frame(FRAME);
    rt.pointer_move(a + 300.0, y);
    rt.frame(FRAME);
    press(&mut rt, Key::Escape, Mods::default());
    rt.pointer_up(a + 300.0, y);
    rt.frame(FRAME);
    assert_eq!(tab_order(&rt), [ids[2], ids[0], ids[1]], "cancelled");
    assert!(
        sent_to(&mut rt, ids[2]).is_empty(),
        "Escape stayed with the drag"
    );
}

#[test]
fn the_font_size_chords_zoom_the_focused_pane_only() {
    let mut rt = runtime("");
    press(&mut rt, Key::Command('d'), shortcut());
    let [left, right] = [0, 1].map(|i| rt.state.tab().panes[i].id);
    let cols = |rt: &Runtime<Term>, id| rt.state.tab().pane(id).unwrap().size.0;
    let (l0, r0) = (cols(&rt, left), cols(&rt, right));
    assert_eq!(rt.state.tab().focus, right);
    press(&mut rt, Key::Command('='), open_mods());
    press(&mut rt, Key::Command('='), open_mods());
    assert!(cols(&rt, right) < r0, "the focused pane's grid shrinks");
    assert_eq!(cols(&rt, left), l0, "the other pane keeps its cells");
    let pane = |rt: &Runtime<Term>, id| rt.state.tab().pane(id).unwrap().metrics.cell_w;
    assert!(pane(&rt, right) > pane(&rt, left));
    assert_eq!(rt.state.font_size(), rt.state.config.font.size + 2.0);
    let size = on(&mut rt, right, |t| (t.cols(), t.rows()));
    assert_eq!(
        size,
        rt.state.tab().pane(right).unwrap().size,
        "its pty follows"
    );

    let mut config = rt.state.config.clone();
    config.font.size += 4.0;
    rt.update(move |s, tx| s.apply_config(config, tx.scale()));
    rt.frame(FRAME);
    let configured = rt.state.config.font.size;
    assert_eq!(
        rt.state.font_size(),
        configured + 2.0,
        "the zoom is kept over the new size"
    );
    press(&mut rt, Key::Command('t'), shortcut());
    assert_eq!(
        rt.state.font_size(),
        configured,
        "a new tab starts at the configured size"
    );
}

#[test]
fn moving_the_keyboard_rebuilds_only_the_panes_whose_look_changes() {
    let first_row =
        |rt: &Runtime<Term>, id| rt.state.tab().pane(id).unwrap().screen.rows()[0].clone();
    for effect in [PaneFocusEffect::SoftSpotlight, PaneFocusEffect::Off] {
        let mut rt = runtime_with("", move |s| s.config.window.pane_focus_effect = effect);
        press(&mut rt, Key::Command('d'), shortcut());
        let [left, right] = [0, 1].map(|i| rt.state.tab().panes[i].id);
        let before = [left, right].map(|id| first_row(&rt, id));
        press(&mut rt, Key::Left, ctrl_alt());
        assert_eq!(rt.state.tab().focus, left);
        let after = [left, right].map(|id| first_row(&rt, id));
        let rebuilt = (0..2).all(|i| !Rc::ptr_eq(&before[i], &after[i]));
        let kept = (0..2).all(|i| Rc::ptr_eq(&before[i], &after[i]));
        match effect {
            PaneFocusEffect::Off => assert!(kept, "no effect, nothing to rebuild"),
            _ => assert!(rebuilt, "both panes step forward or back"),
        }
    }
}

#[test]
fn pane_focus_actions_walk_the_layout_order() {
    let mut rt = runtime("");
    press(&mut rt, Key::Command('d'), shortcut());
    press(&mut rt, Key::Command('d'), ctrl_shift_alt());
    let order = ids(&rt);
    assert_eq!(order.len(), 3, "split right, then down");
    assert_eq!(rt.state.tab().focus, order[2]);
    press(&mut rt, Key::Command(']'), shortcut());
    assert_eq!(rt.state.tab().focus, order[0], "the next pane wraps round");
    press(&mut rt, Key::Command('['), shortcut());
    assert_eq!(rt.state.tab().focus, order[2]);
    let by_number = if cfg!(target_os = "macos") {
        ctrl_alt()
    } else {
        shortcut()
    };
    press(&mut rt, Key::Command('2'), by_number);
    assert_eq!(rt.state.tab().focus, order[1]);
    press(&mut rt, Key::Command('9'), by_number);
    assert_eq!(rt.state.tab().focus, order[2], "9 is the last pane");
}

fn tab_title(rt: &Runtime<Term>) -> String {
    crate::title::tab(rt.state.tab(), &rt.state.config.tabs)
}

#[test]
fn a_tab_is_renamed_in_place_and_escape_or_an_empty_name_undo_it() {
    let mut rt = runtime("");
    press(&mut rt, Key::Command('t'), shortcut());
    let automatic = tab_title(&rt);
    press(&mut rt, Key::Command('i'), ctrl_shift_alt());
    assert!(
        rt.find(crate::rename::FIELD).is_some(),
        "the title turns into a field"
    );
    press(&mut rt, text("Deploy"), Mods::default());
    assert!(sent(&mut rt).is_empty(), "typing goes to the field");
    press(&mut rt, Key::Enter, Mods::default());
    assert!(rt.find(crate::rename::FIELD).is_none());
    assert_eq!(tab_title(&rt), "Deploy");
    assert!(rt.state.title.starts_with("Deploy"), "the window title too");

    press(&mut rt, Key::Command('i'), ctrl_shift_alt());
    press(&mut rt, text("x"), Mods::default());
    press(&mut rt, Key::Escape, Mods::default());
    assert_eq!(tab_title(&rt), "Deploy", "escape drops the edit");

    press(&mut rt, Key::Command('i'), ctrl_shift_alt());
    press(&mut rt, Key::Command('a'), shortcut());
    press(&mut rt, Key::Backspace, Mods::default());
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.tab().name, None);
    assert_eq!(
        tab_title(&rt),
        automatic,
        "an empty name gives the title back"
    );
}

#[test]
fn a_double_click_on_a_tab_renames_it_and_a_click_away_keeps_the_name() {
    let mut rt = runtime("");
    three_tabs(&mut rt);
    let (x, y) = rt.find("tab-1").expect("tab 1");
    for _ in 0..2 {
        rt.pointer_down(x, y);
        rt.frame(0.02);
        rt.pointer_up(x, y);
        rt.frame(0.02);
    }
    assert_eq!(rt.state.active, 1);
    assert!(
        rt.state.tabs[1].rename.is_some(),
        "the double click starts a name"
    );
    press(&mut rt, text("Logs"), Mods::default());
    let pane = rt.state.tab().focused().rect;
    rt.pointer_down(pane[0] + 40.0, pane[1] + 40.0);
    rt.frame(FRAME);
    rt.pointer_up(pane[0] + 40.0, pane[1] + 40.0);
    rt.frame(FRAME);
    assert!(rt.state.tabs[1].rename.is_none());
    assert_eq!(rt.state.tabs[1].name.as_deref(), Some("Logs"));
}

#[test]
fn the_tab_bar_toggles_over_the_config_until_it_changes() {
    let mut rt = runtime("");
    assert!(rt.find("tab-0").is_none(), "one tab: no tab bar");
    press(&mut rt, Key::Command('t'), ctrl_shift_alt());
    assert!(rt.find("tab-0").is_some());
    press(&mut rt, Key::Command('t'), shortcut());
    press(&mut rt, Key::Command('t'), ctrl_shift_alt());
    assert!(rt.find("tab-0").is_none(), "hidden with two tabs too");
    let mut config = rt.state.config.clone();
    config.window.tab_bar = termy_engine::config::TabBar::Always;
    rt.update(move |s, tx| s.apply_config(config, tx.scale()));
    rt.frame(FRAME);
    assert!(rt.find("tab-0").is_some(), "a new tab_bar setting wins");
}

#[test]
fn a_tab_put_away_keeps_only_inactive_tab_lines_of_history() {
    let lines: String = (0..100).map(|i| format!("line {i}\r\n")).collect();
    let mut rt = runtime_with(&lines, |s| s.config.scrollback.inactive_tab_lines = Some(5));
    let history = |rt: &mut Runtime<Term>| {
        rt.state.tabs[0].panes[0]
            .backend
            .with_terminal(|t| t.history_len())
            .expect("a terminal")
    };
    assert!(history(&mut rt) > 50);
    press(&mut rt, Key::Command('t'), shortcut());
    assert_eq!(history(&mut rt), 5, "the oldest lines go");
    press(&mut rt, Key::Command('1'), alt());
    feed(&mut rt, &lines);
    assert!(
        history(&mut rt) > 50,
        "shown again, it keeps the whole scrollback"
    );
}

#[test]
fn a_marked_shell_titles_its_tab_by_directory_then_command_on_either_screen() {
    let home = std::env::var("HOME").unwrap_or_default();
    let prompt =
        format!("\x1b]7;file://box{home}\x07\x1b]0;user@box: ~\x07\x1b]133;A\x07$ \x1b]133;B\x07");
    let mut rt = runtime(&prompt);
    assert_eq!(
        tab_title(&rt),
        "~",
        "the prompt's directory, not the shell's title"
    );
    feed(
        &mut rt,
        "\x1b]2;vim notes.txt\x07\x1b]133;C;cmdline=vim\\ notes.txt\x07",
    );
    assert_eq!(tab_title(&rt), "vim notes.txt");
    feed(&mut rt, "\x1b[?1049h\x1b]2;notes.txt - VIM\x07");
    assert_eq!(
        tab_title(&rt),
        "vim notes.txt",
        "a full-screen program is still the command"
    );
    feed(&mut rt, "\x1b[?1049l\x1b]133;D;0\x07");
    feed(&mut rt, &prompt);
    assert_eq!(tab_title(&rt), "~");
}
