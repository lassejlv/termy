//! The platform features: app actions, the theme picker, dropped files, the overlay
//! scrollbar, the link preview, the update notice, the debug overlay and queued input.

use std::path::PathBuf;

use rune::Shell;
use termy_engine::config::{Action, ScrollbarVisibility, Theme};

use super::*;
use crate::updates::{Found, Notice, Release, Version};

fn act(rt: &mut Runtime<Term>, action: Action) {
    rt.update(move |s, tx| s.run(action, tx));
    rt.frame(FRAME);
}

#[test]
fn quit_and_restart_ask_the_runtime() {
    for (action, shell) in [
        (Action::Quit, Shell::Quit),
        (Action::RestartApp, Shell::Relaunch),
    ] {
        let mut rt = runtime("");
        act(&mut rt, action);
        assert_eq!(rt.take_shell_request(), Some(shell), "{action:?}");
    }
    let mut rt = runtime("");
    act(&mut rt, Action::MinimizeWindow);
    assert_eq!(rt.take_shell_request(), None, "minimizing isn't quitting");
}

#[test]
fn release_notes_open_in_the_browser() {
    let mut rt = runtime("");
    act(&mut rt, Action::ViewReleaseNotes);
    act(&mut rt, Action::BrowseReleaseNotes);
    let urls = rt.take_url_requests();
    let version = crate::platform::VERSION;
    assert_eq!(
        urls,
        [
            format!("https://github.com/lassejlv/termy/releases/tag/v{version}"),
            "https://github.com/lassejlv/termy/releases".to_owned()
        ]
    );
}

#[test]
fn the_theme_picker_previews_and_puts_the_theme_back() {
    let mut rt = runtime("");
    let before = rt.state.config.theme;
    act(&mut rt, Action::SwitchTheme);
    assert!(rt.find("themes").is_some());
    assert!(
        rt.find("theme-termy").is_some(),
        "the theme in use is listed"
    );
    for c in "dracul".chars() {
        press(&mut rt, text(&c.to_string()), Mods::default());
    }
    assert!(rt.find("theme-dracula").is_some());
    assert_eq!(
        rt.state.config.theme,
        Theme::named("dracula").unwrap(),
        "previewed"
    );
    press(&mut rt, Key::Down, Mods::default());
    press(&mut rt, Key::Up, Mods::default());
    assert_eq!(rt.state.config.theme, Theme::named("dracula").unwrap());
    assert!(sent(&mut rt).is_empty(), "the shell gets none of it");
    press(&mut rt, Key::Escape, Mods::default());
    assert!(rt.find("themes").is_none());
    assert_eq!(rt.state.config.theme, before, "put back");
}

#[test]
fn dropped_paths_are_quoted_into_the_pane_as_a_paste() {
    let mut rt = runtime("");
    let paths = [PathBuf::from("/tmp/a b"), PathBuf::from("/tmp/c")];
    let (x, y) = cell(&rt, 3, 3);
    rt.update(move |s, tx| s.dropped(&paths, (x, y), tx));
    rt.frame(FRAME);
    assert_eq!(sent(&mut rt), b"'/tmp/a b' /tmp/c ");
    feed(&mut rt, "\x1b[?2004h");
    let paths = [PathBuf::from("/x")];
    rt.update(move |s, tx| s.dropped(&paths, (x, y), tx));
    rt.frame(FRAME);
    assert_eq!(sent(&mut rt), b"\x1b[200~/x \x1b[201~", "bracketed");
}

#[test]
fn the_overlay_scrollbar_shows_while_scrolling_then_fades() {
    let lines: String = (0..200).map(|i| format!("line {i}\r\n")).collect();
    let mut rt = runtime(&lines);
    assert!(
        rt.find("scrollbar-strip").is_some(),
        "there is history to scroll"
    );
    assert!(rt.find("scrollbar").is_none(), "hidden at rest");
    let (x, y) = cell(&rt, 10, 10);
    rt.wheel_event(WheelEvent::new(0.0, rt.state.metrics.cell_h * 5.0).at(x, y));
    rt.frame(FRAME);
    rt.frame(2.0 * FRAME);
    assert!(rt.find("scrollbar").is_some(), "shown while scrolling");
    rt.frame(3.0);
    rt.frame(3.0 + FRAME);
    assert!(rt.find("scrollbar").is_none(), "gone a moment after");
    let (bx, by) = rt.find("scrollbar-strip").unwrap();
    rt.pointer_move(bx, by);
    rt.frame(3.0 + 2.0 * FRAME);
    assert!(rt.find("scrollbar").is_some(), "shown under the pointer");
}

#[test]
fn always_shows_the_scrollbar_and_a_click_on_the_track_jumps() {
    let lines: String = (0..200).map(|i| format!("line {i}\r\n")).collect();
    let mut rt = runtime_with(&lines, |s| {
        s.config.window.scrollbar_visibility = ScrollbarVisibility::Always
    });
    assert!(rt.find("scrollbar").is_some());
    let (bx, _) = rt.find("scrollbar-strip").unwrap();
    let y = rt.state.area_top + 8.0;
    rt.pointer_down(bx, y);
    rt.frame(FRAME);
    rt.pointer_up(bx, y);
    rt.frame(FRAME);
    let history = with_terminal(&mut rt, |t| t.history_len());
    assert!(
        with_terminal(&mut rt, |t| t.display_offset()) > history * 9 / 10,
        "near the top"
    );
}

#[test]
fn the_link_preview_shows_the_target_while_the_modifier_is_held() {
    let mut rt = runtime("\x1b]8;;https://example.com/a/long/path\x1b\\link\x1b]8;;\x1b\\\r\n");
    let (x, y) = cell(&rt, 1, 0);
    rt.pointer_move(x, y);
    rt.frame(FRAME);
    assert!(
        rt.find("link-preview").is_none(),
        "not without the modifier"
    );
    rt.update(|s, _| s.pane_mut().links.held = true);
    rt.frame(FRAME);
    let (_, ty) = rt.find("link-preview").expect("the preview");
    assert!(ty > y, "under the link");
    assert_eq!(
        rt.state.pane().link_preview().map(|(t, _)| t),
        Some("https://example.com/a/long/path".into())
    );
}

#[test]
fn the_update_notice_offers_notes_and_download_and_goes_when_closed() {
    let mut rt = runtime("");
    rt.update(|s, tx| {
        s.extras.update = Some(Notice {
            found: Found::Newer(Release {
                tag: "v9.0.0".into(),
                version: Version::parse("9.0.0").unwrap(),
                page: "https://github.com/lassejlv/termy/releases/tag/v9.0.0".into(),
                download: Some("https://example.com/termy.dmg".into()),
                manifest: None,
                files: Vec::new(),
            }),
            since: tx.clock(),
        })
    });
    rt.frame(FRAME);
    rt.click("update-notes");
    rt.frame(FRAME);
    rt.click("update-download");
    rt.frame(FRAME);
    let urls = rt.take_url_requests();
    assert_eq!(
        urls,
        [
            "https://github.com/lassejlv/termy/releases/tag/v9.0.0",
            "https://example.com/termy.dmg"
        ]
    );
    assert!(rt.find("update").is_some(), "it stays until closed");
}

#[test]
fn a_ready_update_offers_a_restart_and_stays() {
    let mut rt = runtime("");
    rt.update(|s, _| crate::platform_scenes::update_ready(s));
    rt.frame(FRAME);
    assert!(rt.find("update-restart").is_some());
    assert!(rt.find("update-download").is_none());
    rt.frame(60.0);
    rt.frame(60.0 + FRAME);
    assert!(rt.find("update").is_some(), "it doesn't lapse");
    rt.click("update-close");
    rt.frame(60.0 + 2.0 * FRAME);
    assert!(rt.find("update").is_none());
}

#[test]
fn up_to_date_lapses() {
    let mut rt = runtime("");
    rt.update(|s, tx| {
        s.extras.update = Some(Notice {
            found: Found::Latest,
            since: tx.clock(),
        })
    });
    rt.frame(FRAME);
    assert!(rt.find("update").is_some());
    rt.frame(20.0);
    rt.frame(20.0 + FRAME);
    assert!(rt.find("update").is_none());
}

#[test]
fn the_debug_overlay_shows_figures_once_a_second_and_costs_nothing_off() {
    let mut rt = runtime("");
    assert!(rt.find("debug-overlay").is_none());
    rt.update(|s, _| s.config.general.show_debug_overlay = true);
    rt.frame(FRAME);
    rt.frame(2.0);
    rt.frame(2.0 + FRAME);
    assert!(rt.find("debug-overlay").is_some());
    let sample = &rt.state.extras.meter.as_ref().unwrap().sample;
    assert!(sample.memory.is_some_and(|m| m > 0));
    rt.update(|s, _| s.config.general.show_debug_overlay = false);
    rt.frame(3.0);
    assert!(rt.find("debug-overlay").is_none());
    assert!(rt.state.extras.meter.is_none());
}

#[test]
fn input_waits_for_the_shell_then_is_typed_with_enter() {
    let mut rt = runtime("");
    rt.update(|s, _| {
        let pane = s.tab().focus;
        s.extras.type_later(pane, "git status".into());
    });
    rt.frame(FRAME);
    assert!(sent(&mut rt).is_empty(), "no prompt yet");
    feed(&mut rt, "\x1b]133;A\x07$ ");
    assert_eq!(sent(&mut rt), b"git status\r");
    rt.update(|s, _| {
        let pane = s.tab().focus;
        s.extras.type_later(pane, "ls".into());
    });
    rt.frame(1.0);
    feed(&mut rt, "\x1b[2J");
    rt.frame(3.5);
    assert_eq!(
        sent(&mut rt),
        b"ls\r",
        "typed anyway once the prompt is late"
    );
}

#[test]
fn quit_asks_in_a_native_dialog_under_warn_on_quit() {
    let mut rt = runtime_with("", |s| s.config.general.warn_on_quit = true);
    act(&mut rt, Action::Quit);
    let dialog = rt.state.extras.asking.as_ref().expect("a native dialog");
    assert_eq!(dialog.message, "Quit Termy?");
    assert_eq!(dialog.buttons, ["Cancel", "Quit"]);
    assert_eq!(
        rt.take_shell_request(),
        None,
        "nothing quits before the answer"
    );
    answer(&mut rt, Some(1));
    assert_eq!(rt.take_shell_request(), Some(Shell::Quit));
}

#[test]
fn a_link_runs_its_command_only_after_the_person_agrees() {
    let mut rt = runtime("");
    rt.update(|s, tx| s.open_link("termy://new?cmd=echo%20hi", tx));
    rt.frame(FRAME);
    let dialog = rt.state.extras.asking.as_ref().expect("a native dialog");
    assert_eq!(dialog.message, "Run a command from a link?");
    assert!(dialog.detail.contains("echo hi"), "{}", dialog.detail);
    assert_eq!(rt.state.tabs.len(), 1, "nothing opens before the answer");
    answer(&mut rt, Some(0));
    assert_eq!(rt.state.tabs.len(), 2, "the tab opens");
    rt.frame(2.0 * FRAME);
    assert!(sent(&mut rt).is_empty(), "the command isn't typed");
    rt.update(|s, tx| s.open_link("termy://new?cmd=echo%20hi", tx));
    rt.frame(FRAME);
    answer(&mut rt, Some(1));
    rt.frame(3.0);
    rt.frame(3.0 + FRAME);
    assert_eq!(rt.state.tabs.len(), 3);
    assert_eq!(sent(&mut rt), b"echo hi\r");
}

#[test]
fn a_config_that_stops_parsing_raises_a_native_alert() {
    let mut rt = runtime("");
    let path = std::env::temp_dir().join(format!("termy-broken-{}.toml", std::process::id()));
    std::fs::write(&path, "[font\nsize = 12\n").unwrap();
    let before = rt.state.config.font.size;
    let at = path.clone();
    rt.update(move |s, tx| s.reload_from(&at, tx));
    rt.frame(FRAME);
    std::fs::remove_file(&path).unwrap();
    let dialog = rt.state.extras.asking.as_ref().expect("a native dialog");
    assert_eq!(dialog.message, "The config file has an error");
    assert!(
        dialog
            .detail
            .starts_with(&format!("termy-broken-{}.toml: ", std::process::id()))
    );
    assert_eq!(dialog.buttons, ["Open config", "OK"]);
    assert!(rt.state.notice.is_none(), "no notice in the window");
    assert_eq!(rt.state.config.font.size, before, "the settings it had");
    answer(&mut rt, Some(1));
    assert!(rt.state.extras.asking.is_none());
}
