//! The right-click menu: it opens where the application doesn't take the click, its items run
//! their actions, and where the platform has no native menus the window draws it.

use super::*;
use rune::PopupEntry;

fn right_click(rt: &mut Runtime<Term>, at: (u16, u16)) {
    let (x, y) = cell(rt, at.0, at.1);
    rt.secondary_down(x, y);
    rt.frame(FRAME);
    rt.secondary_up(x, y);
    rt.frame(FRAME);
}

fn item_ids(rt: &Runtime<Term>) -> Vec<String> {
    let menu = rt.popup_menu().expect("a menu is open");
    menu.entries()
        .iter()
        .filter_map(|e| match e {
            PopupEntry::Item(item) => Some(item.id().to_owned()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_right_click_opens_the_menu_and_its_items_run_their_actions() {
    let mut rt = runtime("hello");
    right_click(&mut rt, (1, 0));
    let ids = item_ids(&rt);
    for id in [
        "copy",
        "paste",
        "select_all",
        "split_right",
        "split_down",
        "clear_screen",
        "search",
        "close_pane",
    ] {
        assert!(ids.iter().any(|i| i == id), "{id} in {ids:?}");
    }
    assert!(
        !ids.iter().any(|i| i == "open_link"),
        "no link under the click"
    );
    rt.resolve_popup(Some("split_right")).unwrap();
    rt.frame(FRAME);
    rt.frame(FRAME);
    assert_eq!(rt.state.tab().panes.len(), 2);
}

#[test]
fn a_right_click_over_a_url_offers_to_open_and_copy_it() {
    let mut rt = runtime("see https://example.com/docs now");
    let board = rune::clipboard::memory();
    rt.use_clipboard(&board);
    right_click(&mut rt, (8, 0));
    let ids = item_ids(&rt);
    assert_eq!(ids[..2], ["open_link", "copy_link"]);
    rt.resolve_popup(Some("copy_link")).unwrap();
    rt.frame(FRAME);
    assert_eq!(
        board.text().as_deref().map(String::as_str),
        Some("https://example.com/docs")
    );
}

#[test]
fn an_application_reporting_the_mouse_gets_the_right_click() {
    let mut rt = runtime("\x1b[?1000h\x1b[?1006h");
    right_click(&mut rt, (2, 1));
    assert!(rt.popup_menu().is_none());
    assert_eq!(sent(&mut rt), b"\x1b[<2;3;2M\x1b[<2;3;2m");
}

#[test]
fn without_native_menus_the_window_draws_the_menu_and_the_keyboard_picks() {
    if rune::popup_menu_supported() {
        return;
    }
    let mut rt = runtime("hello");
    right_click(&mut rt, (1, 0));
    assert!(rt.state.open_menu().is_some(), "the window has the menu");
    assert!(rt.find("menu").is_some(), "drawn over the panes");
    press(&mut rt, Key::Down, Mods::default());
    press(&mut rt, Key::Down, Mods::default());
    press(&mut rt, Key::Enter, Mods::default());
    rt.frame(FRAME);
    assert!(rt.state.open_menu().is_none());
    assert!(sent(&mut rt).is_empty(), "the keys stayed with the menu");
    assert!(
        rt.state.selection().is_some(),
        "Select All, past the disabled Copy"
    );
}
