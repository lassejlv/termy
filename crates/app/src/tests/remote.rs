use super::*;
use crate::remote::Window;

fn connected(s: &mut Term) {
    s.remote = Some(Window {
        alias: "build".into(),
        session: Some(12),
        paused: None,
    });
}

#[test]
fn remote_identity_stays_in_the_window_when_tabs_hide_and_while_reconnecting() {
    let mut rt = runtime_with("first", connected);
    assert!(rt.find("remote-alias").is_some());
    assert!(rt.find("new-tab").is_none());
    rt.update(|s, _| s.split(crate::layout::Axis::Row));
    rt.frame(FRAME);
    assert_eq!(rt.state.tab().panes.len(), 2);
    assert!(rt.find("new-tab").is_none());
    press(&mut rt, Key::Command('t'), shortcut());
    assert!(rt.find("new-tab").is_some());
    assert!(rt.state.title.starts_with("build — "));
    press(&mut rt, Key::Command('w'), shortcut());
    assert!(rt.find("new-tab").is_none());
    rt.state.tab_input.waiting = true;
    press(&mut rt, text("not delivered"), Mods::default());
    rt.update(|s, _| s.pause_remote("Reconnecting… Input paused.".into()));
    rt.frame(FRAME);
    assert!(rt.find("remote-alias").is_some() && rt.find("remote-state").is_some());
    press(&mut rt, text("x"), Mods::default());
    press(&mut rt, Key::Command('t'), shortcut());
    rt.paste("not now");
    rt.frame(FRAME);
    rt.update(|s, tx| {
        s.remote.as_mut().unwrap().paused = None;
        s.resume_tab(s.tab().focus, tx);
    });
    rt.frame(FRAME);
    assert_eq!(rt.state.tabs.len(), 1);
    assert!(sent(&mut rt).is_empty());
    press(&mut rt, text("y"), Mods::default());
    assert_eq!(sent(&mut rt), b"y");
}

#[test]
fn remote_output_and_drops_cannot_use_the_desktop_but_a_manual_paste_can() {
    let mut rt = runtime_with("https://example.org /tmp/file", connected);
    let board = rune::clipboard::memory();
    rt.use_clipboard(&board);
    board.set_text("manual");
    feed(
        &mut rt,
        "\x1b]52;c;?\x07\x1b]52;c;YnJva2Vu\x07\x1b]7;file:///tmp/wrong\x07",
    );
    rt.update(|s, tx| {
        s.dropped(&["/tmp/never".into()], (30., 30.), tx);
        assert!(!s.detect_hover(Some((3, 0)), true));
        assert!(!s.detect_hover(Some((22, 0)), true));
        assert!(!s.open_link_at((3, 0), tx));
    });
    rt.frame(FRAME);
    assert!(rt.state.pane().cwd.is_none());
    assert!(rt.state.confirm.is_none());
    assert!(sent(&mut rt).is_empty());
    assert_eq!(board.text().as_deref().map(String::as_str), Some("manual"));
    feed(&mut rt, "\x1b[?2004h");
    press(&mut rt, Key::Command('v'), shortcut());
    rt.frame(FRAME);
    assert_eq!(sent(&mut rt), b"\x1b[200~manual\x1b[201~");
}

#[test]
fn a_clipboard_reply_cannot_follow_a_reconnect_or_failed_tab_request() {
    let mut rt = runtime_with("", connected);
    let board = rune::clipboard::memory();
    rt.use_clipboard(&board);
    board.set_text("before");
    board.set_primary_text("selection");
    for primary in [false, true] {
        rt.update(move |s, tx| {
            s.remote_paste(primary.then(|| s.tab().focus), tx);
            s.pause_remote("Input paused.".into());
            s.remote.as_mut().unwrap().paused = None;
        });
        rt.frame(FRAME);
        rt.frame(FRAME);
        assert!(sent(&mut rt).is_empty());
    }
    rt.update(|s, tx| {
        s.tab_input.waiting = true;
        s.run(termy_engine::config::Action::Paste, tx);
        s.resume_tab(0, tx);
    });
    rt.frame(FRAME);
    rt.frame(FRAME);
    assert!(sent(&mut rt).is_empty());
    rt.update(|s, tx| {
        s.remote_paste(None, tx);
        s.tab_input(crate::tab_input::Input::Commit(" after".into()));
    });
    rt.frame(FRAME);
    rt.frame(FRAME);
    assert_eq!(sent(&mut rt), b"before after");
}

#[test]
fn a_slow_tab_ack_cannot_reread_the_clipboard_or_keep_paste_after_blur() {
    for blur in [false, true] {
        let mut rt = runtime_with("", connected);
        let board = rune::clipboard::memory();
        rt.use_clipboard(&board);
        rt.state.new_tab();
        let second = rt.state.tab().focus;
        feed(&mut rt, "\x1b[?2004h");
        rt.state.select_tab(0);
        rt.state.tab_input.waiting = true;
        board.set_text("chosen");
        press(&mut rt, Key::Command('v'), shortcut());
        press(&mut rt, text("!"), Mods::default());
        rt.frame(FRAME);
        if blur {
            rt.update(|s, tx| app::on_focus(s, false, tx));
            rt.frame(FRAME);
        }
        board.set_text("later");
        if blur {
            rt.update(|s, tx| app::on_focus(s, true, tx));
            rt.frame(FRAME);
            assert!(rt.state.waiting_for_tab());
        }
        assert!(sent(&mut rt).is_empty());
        rt.state.select_tab(1);
        rt.update(move |s, tx| s.resume_tab(second, tx));
        rt.frame(FRAME);
        rt.frame(FRAME);
        assert_eq!(
            sent(&mut rt),
            if blur {
                b"".as_slice()
            } else {
                b"\x1b[200~chosen\x1b[201~!"
            }
        );
    }
}

#[test]
fn remote_key_releases_use_the_confirmed_tab_modes() {
    let mut rt = runtime_with("", connected);
    rt.state.new_tab();
    let second = rt.state.tab().focus;
    feed(&mut rt, "\x1b[>3u");
    rt.state.select_tab(0);
    rt.state.tab_input.waiting = true;
    press(&mut rt, text("a"), Mods::default());
    rt.key_up(KeyEvent {
        key: text("a"),
        mods: Mods::default(),
    });
    rt.frame(FRAME);
    assert!(sent(&mut rt).is_empty());
    rt.state.select_tab(1);
    rt.update(move |s, tx| s.resume_tab(second, tx));
    rt.frame(FRAME);
    assert_eq!(sent(&mut rt), b"a\x1b[97;1:3u");
}

#[test]
fn a_remote_paste_requires_a_live_gesture_and_never_falls_through_to_the_shell() {
    let mut rt = runtime_with("", connected);
    let board = rune::clipboard::memory();
    rt.use_clipboard(&board);
    board.set_text("field only");
    rt.paste("untargeted late response");
    rt.frame(FRAME);
    rt.state.tab_input.waiting = true;
    rt.update(|s, tx| {
        s.run(termy_engine::config::Action::RenameTab, tx);
        s.run(termy_engine::config::Action::Paste, tx);
    });
    rt.frame(FRAME);
    rt.frame(FRAME);
    rt.update(|s, tx| s.resume_tab(s.tab().focus, tx));
    rt.frame(FRAME);
    assert_eq!(rt.state.tab().rename.as_ref().unwrap().text, "field only");
    rt.state.end_rename(false);
    rt.state.tab_input.waiting = true;
    press(&mut rt, Key::Command('v'), shortcut());
    press(&mut rt, Key::Enter, Mods::default());
    rt.frame(2.1);
    rt.update(|s, tx| s.resume_tab(s.tab().focus, tx));
    rt.frame(FRAME);
    assert!(sent(&mut rt).is_empty());
}

#[test]
fn closing_find_while_paste_is_pending_cannot_send_it_to_the_shell() {
    let mut rt = runtime_with("", connected);
    let board = rune::clipboard::memory();
    rt.use_clipboard(&board);
    board.set_text("for find");
    rt.update(|s, tx| {
        s.toggle_search();
        s.remote_paste(None, tx);
        s.toggle_search();
    });
    rt.frame(FRAME);
    rt.frame(FRAME);
    assert!(sent(&mut rt).is_empty());
}

#[test]
fn a_key_pressed_while_paused_cannot_send_a_release_on_resume() {
    let mut rt = runtime_with("\x1b[>3u", connected);
    rt.state.pause_remote("Reconnecting".into());
    press(&mut rt, text("a"), Mods::default());
    rt.state.pause_remote("Still reconnecting".into());
    rt.state.remote.as_mut().unwrap().paused = None;
    rt.key_up(KeyEvent {
        key: text("a"),
        mods: Mods::default(),
    });
    rt.frame(FRAME);
    assert!(sent(&mut rt).is_empty());
    press(&mut rt, text("a"), Mods::default());
    rt.key_up(KeyEvent {
        key: text("a"),
        mods: Mods::default(),
    });
    rt.frame(FRAME);
    assert_eq!(sent(&mut rt), b"a\x1b[97;1:3u");
}
