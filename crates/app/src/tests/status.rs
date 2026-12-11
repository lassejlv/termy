//! What programs report: OSC 9;4 progress on the tab (lapsing after 15 s), OSC 7501 status
//! marks and the background notice, and OSC 22 pointer shapes.

use termy_engine::{PointerShape, ProgressState, StatusState};

use super::*;

fn two_tabs(rt: &mut Runtime<Term>) {
    let mods = Mods {
        shift: true,
        ..ctrl()
    };
    press(rt, Key::Command('t'), mods);
    press(rt, Key::Tab, ctrl());
}

#[test]
fn progress_shows_on_the_tab_until_it_lapses() {
    let mut rt = runtime("");
    two_tabs(&mut rt);
    assert_eq!(rt.state.active, 0);
    feed(&mut rt, "\x1b]9;4;1;40\x07");
    let (progress, _) = rt.state.pane().work.progress.expect("a report");
    assert_eq!(
        (progress.state, progress.value),
        (ProgressState::Normal, 40)
    );
    assert!(rt.find("progress").is_some());
    rt.frame(16.0);
    rt.frame(FRAME);
    assert!(rt.state.pane().work.progress.is_none(), "lapsed");
    assert!(rt.find("progress").is_none());
}

#[test]
fn a_blocked_program_marks_its_tab_and_speaks_up_in_the_background() {
    let mut rt = runtime("");
    two_tabs(&mut rt);
    rt.update(|s, _| s.focused = false);
    // title "Run tests?" in base64
    feed(
        &mut rt,
        "\x1b]7501;state=blocked:kind=permission:app=claude:title=UnVuIHRlc3RzPw==\x07",
    );
    assert_eq!(rt.state.pane().work.status, Some(StatusState::Blocked));
    assert_eq!(rt.state.pane().work.blocked, 1);
    assert!(rt.find("mark").is_some());
    let notice = rt.state.notice.as_ref().expect("a notice");
    assert_eq!(
        notice.text,
        "Tab 1: claude needs your permission: Run tests?"
    );
    feed(&mut rt, "\x1b]7501;state=working\x07");
    assert_eq!(rt.state.pane().work.blocked, 0);
    assert!(rt.find("mark").is_none());
}

#[test]
fn a_program_picks_the_pointer_shape() {
    let mut rt = runtime("");
    feed(&mut rt, "\x1b]22;pointer\x07");
    assert_eq!(rt.state.pane().pointer_shape, Some(PointerShape::Pointer));
    feed(&mut rt, "\x1b]22;\x07");
    assert_eq!(rt.state.pane().pointer_shape, None);
}

#[test]
fn a_desktop_notification_shows_and_reports_its_click_and_close() {
    let mut rt = runtime("");
    feed(&mut rt, "\x1b]99;i=7:a=report:c=1;Build done\x1b\\");
    let notice = rt.state.notice.as_ref().expect("a notice");
    assert_eq!(notice.text, "This window: Build done");
    let (x, y) = rt.find("notice").expect("the notice");
    rt.pointer_down(x + 4.0, y + 4.0);
    rt.frame(FRAME);
    rt.pointer_up(x + 4.0, y + 4.0);
    rt.frame(FRAME);
    assert!(rt.state.notice.is_none());
    let sent = String::from_utf8(sent(&mut rt)).unwrap();
    assert_eq!(sent, "\x1b]99;i=7;\x1b\\\x1b]99;i=7:p=close;\x1b\\");
}

#[test]
fn an_unfocused_only_notification_waits_for_the_background() {
    let mut rt = runtime("");
    rt.update(|s, _| s.focused = true);
    feed(&mut rt, "\x1b]99;i=1:o=unfocused;Hidden\x1b\\");
    assert!(rt.state.notice.is_none());
    rt.update(|s, _| s.focused = false);
    feed(&mut rt, "\x1b]99;i=2:o=unfocused;Shown\x1b\\");
    assert_eq!(
        rt.state.notice.as_ref().map(|n| n.text.as_str()),
        Some("This window: Shown")
    );
}
