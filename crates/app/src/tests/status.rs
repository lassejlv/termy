//! What programs report: OSC 9;4 progress on the tab (lapsing after 15 s), OSC 7501 status
//! marks and the background notice, and OSC 22 pointer shapes.

use termy_engine::{PointerShape, ProgressState, StatusState};

use super::*;

fn two_tabs(rt: &mut Runtime<Term>) {
    let mods = shortcut();
    press(rt, Key::Command('t'), mods);
    press(rt, Key::Tab, ctrl());
}

#[test]
fn a_prompt_title_can_name_the_host_context_and_shell_variables() {
    let mut rt = runtime_with("", |s| {
        s.config.tabs.tab_title_prompt_format =
            "{remote_host} {context} {user.git.branch} {app_id}".into();
    });
    feed(
        &mut rt,
        "\x1b]133;A\x07\x1b]1337;RemoteHost=me@build\x07\x1b]3008;start=c;type=container;container=web\x07\x1b]1337;SetUserVar=git.branch=bWFpbg==\x07\x1b]176;editor\x07",
    );
    assert_eq!(
        crate::title::tab(rt.state.tab(), &rt.state.config.tabs),
        "me@build web main editor"
    );
}

#[test]
fn programs_style_their_own_pane_and_tab() {
    use termy_engine::Rgb;
    let mut rt = runtime("");
    two_tabs(&mut rt);
    feed(
        &mut rt,
        "\x1b]1337;SetBadgeFormat=YnVpbGQ=\x07\x1b]6;1;bg;red;brightness;255\x07",
    );
    assert_eq!(rt.state.pane().badge, "build");
    assert!(rt.find("pane-badge").is_some());
    assert_eq!(rt.state.pane().tab_color.unwrap().r, 255);
    feed(
        &mut rt,
        "\x1b]21337;indicator=#ff8000;status=Busy;status-color=rgb:00/80/ff\x07",
    );
    let work = &rt.state.pane().work;
    assert_eq!(work.indicator, Some(Rgb::new(255, 128, 0)));
    assert_eq!(work.title_color, Some(Rgb::new(0, 128, 255)));
    assert!(rt.find("mark").is_some());
    press(&mut rt, Key::Tab, ctrl());
    assert!(rt.find("pane-badge").is_none());
    assert!(rt.state.pane().tab_color.is_none());
    press(&mut rt, Key::Tab, ctrl());
    feed(
        &mut rt,
        "\x1b]1337;SetBadgeFormat=\x07\x1b]6;1;bg;*;default\x07",
    );
    assert!(rt.find("pane-badge").is_none());
    assert!(rt.state.pane().tab_color.is_none());
}

#[test]
fn font_queries_track_the_program_font_and_zoom() {
    let mut rt = runtime("");
    let mut config = rt.state.config.clone();
    config.security.allow_font_change = true;
    rt.update(move |s, tx| s.apply_config(config, tx.scale()));
    let initial = rt.state.pane().metrics;
    feed(&mut rt, "\x1b]50;Iosevka:size=21\x07");
    assert_eq!(rt.state.pane().family.as_deref(), Some("Iosevka"));
    assert_eq!(rt.state.pane().metrics.style.size, 21.0);
    feed(&mut rt, "\x1b]50;#+\x07");
    feed(&mut rt, "\x1b]50;?\x07");
    assert_eq!(sent(&mut rt), b"\x1b]50;Iosevka:size=22\x07");
    feed(&mut rt, "\x1b]50;#0\x07");
    assert_eq!(rt.state.pane().metrics, initial);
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
    assert!(rt.state.notice.is_none(), "nothing shows in the window");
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
fn a_desktop_notification_marks_a_tab_in_the_background_and_its_program_can_close_it() {
    let mut rt = runtime("");
    two_tabs(&mut rt);
    rt.update(|s, _| s.focused = true);
    if let crate::backend::Backend::Local(local) = &mut rt.state.tabs[1].panes[0].backend {
        local.terminal.feed(b"\x1b]99;i=7:c=1;Build done\x1b\\");
    }
    rt.frame(FRAME);
    assert!(rt.state.notice.is_none());
    assert!(rt.state.tabs[1].attention, "its tab is marked");
    assert!(!rt.state.tabs[0].attention);
    assert!(rt.find("mark").is_some());
    if let crate::backend::Backend::Local(local) = &mut rt.state.tabs[1].panes[0].backend {
        local.terminal.feed(b"\x1b]99;i=7:p=close;\x1b\\");
    }
    rt.frame(FRAME);
    assert!(!rt.state.tabs[1].attention, "closed by its program");
}

#[test]
fn an_unfocused_only_notification_waits_for_the_background() {
    let mut rt = runtime("");
    rt.update(|s, _| s.focused = true);
    feed(&mut rt, "\x1b]99;i=1:o=unfocused;Hidden\x1b\\");
    assert!(!rt.state.tab().attention);
    rt.update(|s, _| s.focused = false);
    feed(&mut rt, "\x1b]99;i=2:o=unfocused;Shown\x1b\\");
    assert!(rt.state.tab().attention);
    assert!(rt.state.notice.is_none());
}
