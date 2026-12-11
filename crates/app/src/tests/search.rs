//! The search bar: typing, moving between matches, the highlights, and closing.

use super::*;

fn open_search(rt: &mut Runtime<Term>) {
    press(
        rt,
        Key::Command('f'),
        Mods {
            shift: true,
            ..ctrl()
        },
    );
}

fn search_state(rt: &Runtime<Term>) -> (String, (usize, usize), Option<u16>) {
    let s = rt.state.pane().search.as_ref().expect("the bar is open");
    let col = s.current.map(|m| m.start.col);
    (s.text.clone(), s.count, col)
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
    rt.paste("beta\nignored");
    rt.frame(FRAME);
    assert_eq!(
        search_state(&rt).0,
        "beta",
        "a paste fills the bar with its first line"
    );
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
