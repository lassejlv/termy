//! The find panel: typing, moving between matches, the highlights, the field's own editing
//! chords, and closing.

use super::*;

fn open_search(rt: &mut Runtime<Term>) {
    press(rt, Key::Command('f'), shortcut());
}

fn modifier(rt: &mut Runtime<Term>, key: rune::PhysicalKeyCode, pressed: bool, mods: Mods) {
    rt.physical_input(PhysicalInput::Key {
        key,
        mods,
        pressed,
        repeat: false,
        text: None,
        consumed_mods: Default::default(),
    });
    rt.frame(FRAME);
}

#[test]
fn find_pairs_modifier_releases_without_sending_its_own_input_to_kitty() {
    use rune::PhysicalKeyCode::{ControlLeft, ShiftLeft};
    for flags in [11, 31] {
        let mut rt = runtime(&format!("\x1b[>{flags}u"));
        modifier(&mut rt, ControlLeft, true, Mods::default());
        modifier(&mut rt, ShiftLeft, true, ctrl());
        open_search(&mut rt);
        modifier(
            &mut rt,
            ShiftLeft,
            false,
            Mods {
                shift: true,
                ..ctrl()
            },
        );
        modifier(&mut rt, ControlLeft, false, ctrl());
        assert_eq!(
            sent(&mut rt),
            b"\x1b[57442;5u\x1b[57441;6u\x1b[57441;5:3u\x1b[57442;1:3u"
        );
        modifier(&mut rt, ShiftLeft, true, Mods::default());
        press(&mut rt, text("example"), Mods::default());
        assert_eq!(search_state(&rt).0, "example");
        press(&mut rt, Key::Escape, Mods::default());
        modifier(
            &mut rt,
            ShiftLeft,
            false,
            Mods {
                shift: true,
                ..Default::default()
            },
        );
        assert!(sent(&mut rt).is_empty());
    }
}

#[test]
fn a_modifier_release_goes_to_the_pane_that_received_the_press() {
    let mut rt = runtime("\x1b[>11u");
    modifier(
        &mut rt,
        rune::PhysicalKeyCode::ControlLeft,
        true,
        Mods::default(),
    );
    open_search(&mut rt);
    rt.update(|s, _| s.new_tab());
    feed(&mut rt, "\x1b[>11u");
    modifier(&mut rt, rune::PhysicalKeyCode::ControlLeft, false, ctrl());
    assert!(sent(&mut rt).is_empty());
    rt.update(|s, _| s.select_tab(0));
    assert_eq!(sent(&mut rt), b"\x1b[57442;5u\x1b[57442;1:3u");
}

fn search_state(rt: &Runtime<Term>) -> (String, (usize, usize), Option<u16>) {
    let s = rt.state.pane().search.as_ref().expect("the bar is open");
    let col = s.current.map(|m| m.start.col);
    (s.text.clone(), s.count, col)
}

#[test]
fn output_updates_search_even_when_the_viewport_stays_put() {
    let mut rt = runtime("");
    open_search(&mut rt);
    press(&mut rt, text("x"), Mods::default());
    assert_eq!(search_state(&rt).1, (0, 0));
    feed(&mut rt, "x");
    assert_eq!(search_state(&rt), ("x".into(), (1, 1), Some(0)));
    feed(&mut rt, "xx");
    assert_eq!(search_state(&rt).1, (3, 3));
    feed(&mut rt, "\ry");
    assert_eq!(search_state(&rt), ("x".into(), (1, 2), Some(2)));
    feed(&mut rt, "\r\x1b[2K");
    assert_eq!(search_state(&rt), ("x".into(), (0, 0), None));
}

#[test]
fn dense_search_keeps_the_current_highlight_past_the_visible_cap() {
    use crate::search::Found;
    use termy_engine::{Case, Query, Terminal, TerminalOptions};
    let mut t = Terminal::new(TerminalOptions {
        cols: 200,
        rows: 50,
        ..Default::default()
    });
    t.feed(&[b'x'; 10_000]);
    let q = Query::new("xx", Case::Sensitive).unwrap();
    let mut matches = Vec::new();
    t.search_visible(&q, 4096, &mut matches);
    let current = t.search(&q, None, termy_engine::Direction::Backward);
    let found = Found {
        matches: &matches,
        current,
        bg: Default::default(),
        current_bg: Default::default(),
        fg: Default::default(),
    };
    let mut hits = Vec::new();
    found.hits(0, 200, &mut hits);
    assert_eq!(hits, [(0, 199, false)]);
    found.hits(49, 200, &mut hits);
    assert_eq!(hits, [(198, 199, true)]);
}

#[test]
fn typing_searches_history_and_enter_walks_older_matches() {
    let log: String = (0..200).map(|i| format!("step {i} done\r\n")).collect();
    let mut rt = runtime(&log);
    open_search(&mut rt);
    for c in ["s", "t", "e", "p", " ", "1", "9"] {
        press(&mut rt, text(c), Mods::default());
    }
    assert!(
        sent(&mut rt).is_empty(),
        "typing goes to the bar, not the shell"
    );
    // "step 19", "step 190".."step 199": the newest is current.
    assert_eq!(search_state(&rt).1, (1, 11));
    let newest = rt
        .state
        .pane()
        .search
        .as_ref()
        .unwrap()
        .current
        .unwrap()
        .start
        .line;
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(search_state(&rt).1, (2, 11));
    let older = rt
        .state
        .pane()
        .search
        .as_ref()
        .unwrap()
        .current
        .unwrap()
        .start
        .line;
    assert_eq!(older + 1, newest);
    press(
        &mut rt,
        Key::Enter,
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    assert_eq!(search_state(&rt).1, (1, 11));
    // Newer than the newest wraps to the oldest ("step 19").
    press(
        &mut rt,
        Key::Enter,
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    assert_eq!(search_state(&rt).1, (11, 11));
    let current = rt.state.pane().search.as_ref().unwrap().current.unwrap();
    let row = with_terminal(&mut rt, |t| t.line_viewport_row(current.start.line));
    assert!(
        row.is_some_and(|r| r >= 2),
        "the current match is scrolled clear of the bar"
    );
    press(&mut rt, Key::Backspace, Mods::default());
    assert_eq!(search_state(&rt).0, "step 1");
    press(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.pane().search.is_none());
    press(&mut rt, text("x"), Mods::default());
    assert_eq!(sent(&mut rt), b"x", "keys reach the shell again");
}

#[test]
fn matches_on_screen_are_highlighted_and_the_bar_shows_the_count() {
    let mut rt = runtime("alpha beta\r\nbeta gamma\r\n");
    let fills = |rt: &Runtime<Term>| rt.instances.len();
    let before = fills(&rt);
    open_search(&mut rt);
    rt.paste("beta");
    rt.frame(FRAME);
    assert_eq!(search_state(&rt).0, "beta", "a paste goes into the field");
    assert_eq!(search_state(&rt).1, (1, 2));
    assert!(fills(&rt) > before, "highlight fills and the bar are drawn");
    assert!(rt.find("search").is_some());
    press(&mut rt, text("x"), Mods::default());
    assert_eq!(search_state(&rt).1, (0, 0));
    open_search(&mut rt);
    assert!(
        rt.state.pane().search.is_none(),
        "the search chord closes an open bar"
    );
}

#[test]
fn editing_chords_stay_with_the_find_field() {
    let mut rt = runtime("hello there\r\n$ ");
    let board = rune::clipboard::memory();
    rt.use_clipboard(&board);
    open_search(&mut rt);
    for c in ["t", "h", "e", "r", "e"] {
        press(&mut rt, text(c), Mods::default());
    }
    assert_eq!(search_state(&rt).0, "there");
    let ctrl_shift = shortcut();
    press(&mut rt, Key::Command('a'), ctrl_shift);
    assert!(rt.state.selection().is_none(), "select_all is the field's");
    let field = &rt.state.pane().search.as_ref().unwrap().field;
    assert_eq!(
        (field.anchor.min(field.focus), field.anchor.max(field.focus)),
        (0, 5)
    );
    press(&mut rt, Key::Command('c'), ctrl_shift);
    assert_eq!(board.text().as_deref().map(String::as_str), Some("there"));
    press(&mut rt, Key::Backspace, Mods::default());
    assert_eq!(
        search_state(&rt).0,
        "",
        "the selection goes in one keystroke"
    );
    assert!(sent(&mut rt).is_empty(), "nothing reaches the shell");
    press(&mut rt, Key::Escape, Mods::default());
    press(&mut rt, Key::Command('a'), ctrl_shift);
    assert!(
        rt.state.selection().is_some(),
        "without the field, select_all is the terminal's"
    );
}

#[test]
fn search_chords_act_only_while_the_panel_is_open() {
    let log: String = (0..20).map(|i| format!("step {i} done\r\n")).collect();
    let mut rt = runtime(&log);
    press(&mut rt, Key::Escape, Mods::default());
    assert_eq!(sent(&mut rt), b"\x1b", "Escape reaches the terminal");
    press(&mut rt, Key::Function(3), Mods::default());
    assert_eq!(sent(&mut rt), b"\x1bOR", "and so does F3");
    open_search(&mut rt);
    for c in ["d", "o", "n", "e"] {
        press(&mut rt, text(c), Mods::default());
    }
    assert_eq!(search_state(&rt).1, (1, 20));
    let (key, mods) = if cfg!(target_os = "macos") {
        (Key::Command('g'), open_mods())
    } else {
        (Key::Function(3), Mods::default())
    };
    press(&mut rt, key.clone(), mods);
    assert_eq!(search_state(&rt).1, (2, 20), "the next older match");
    press(
        &mut rt,
        key,
        Mods {
            shift: true,
            ..mods
        },
    );
    assert_eq!(search_state(&rt).1, (1, 20));
    press(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.pane().search.is_none());
    assert!(sent(&mut rt).is_empty());
}

#[test]
fn the_regex_toggle_searches_by_pattern_and_says_when_it_isnt_one() {
    let log: String = (0..30).map(|i| format!("step {i} done\r\n")).collect();
    let mut rt = runtime(&log);
    open_search(&mut rt);
    let regex = Mods {
        alt: true,
        ..shortcut()
    };
    press(&mut rt, Key::Command('r'), regex);
    assert!(rt.state.pane().search.as_ref().unwrap().regex);
    for c in ["s", "t", "e", "p", " ", "1", "\\", "d", " "] {
        press(&mut rt, text(c), Mods::default());
    }
    assert_eq!(search_state(&rt).1, (1, 10), "step 10 to step 19");
    press(&mut rt, text("("), Mods::default());
    let search = rt.state.pane().search.as_ref().unwrap();
    assert!(search.error.is_some() && search.count == (0, 0));
}
