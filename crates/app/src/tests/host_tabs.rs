use super::*;

#[test]
fn the_tab_bar_and_new_tab_button_follow_the_tab_count_and_visibility_setting() {
    for (toml, single, multiple) in [
        ("", false, true),
        ("[window]\ntab_bar = \"auto\"", false, true),
        ("[window]\ntab_bar = \"always\"", true, true),
        ("[window]\ntab_bar = \"never\"", false, false),
    ] {
        let (config, warnings) = Config::from_toml_str(toml).unwrap();
        assert!(warnings.is_empty());
        let mut rt = runtime_with("", move |s| s.config = config);
        assert_eq!(rt.find("tab-0").is_some(), single, "{toml}");
        assert_eq!(rt.find("new-tab").is_some(), single, "{toml}");
        press(&mut rt, Key::Command('t'), shortcut());
        assert_eq!(rt.state.tabs.len(), 2, "{toml}");
        assert_eq!(rt.find("tab-1").is_some(), multiple, "{toml}");
        assert_eq!(rt.find("new-tab").is_some(), multiple, "{toml}");
        press(&mut rt, Key::Command('w'), shortcut());
        assert_eq!(rt.state.tabs.len(), 1, "{toml}");
        assert_eq!(rt.find("tab-0").is_some(), single, "{toml}");
        assert_eq!(rt.find("new-tab").is_some(), single, "{toml}");
    }
}

#[test]
fn tab_switches_delay_keys_and_encode_paste_with_the_destination_modes() {
    let mut rt = runtime("");
    let original = rt.state.tab().focus;
    rt.state.new_tab();
    let destination = rt.state.tab().focus;
    feed(&mut rt, "\x1b[?2004h");
    rt.state.select_tab(0);
    rt.state.tab_input.waiting = true;
    press(&mut rt, text("x"), Mods::default());
    rt.paste("one\ntwo");
    rt.frame(FRAME);
    assert!(sent(&mut rt).is_empty());
    rt.state.select_tab(1);
    rt.update(move |s, tx| s.resume_tab(destination, tx));
    rt.frame(FRAME);
    assert_eq!(sent(&mut rt), b"x\x1b[200~one\rtwo\x1b[201~");

    rt.state.tab_input.waiting = true;
    rt.paste("wrong tab");
    press(&mut rt, Key::Command('w'), shortcut());
    rt.update(move |s, tx| s.resume_tab(original, tx));
    rt.frame(FRAME);
    assert_eq!(rt.state.tabs.len(), 2);
    assert!(sent(&mut rt).is_empty());
}

#[test]
fn a_close_typed_during_an_open_applies_to_the_new_tab() {
    let mut rt = runtime("keep me");
    let original = rt.state.tab().focus;
    rt.state.tab_input.waiting = true;
    press(&mut rt, Key::Command('w'), shortcut());
    assert!(rt.take_shell_request().is_none());
    rt.state.new_tab();
    let created = rt.state.tab().focus;
    rt.update(move |s, tx| s.resume_tab(created, tx));
    rt.frame(FRAME);
    assert_eq!(rt.state.tabs.len(), 1);
    assert_eq!(rt.state.tab().focus, original);
    assert!(with_terminal(&mut rt, |t| t.text()).contains("keep me"));
}

#[test]
fn a_paste_shortcut_keeps_its_place_before_the_next_tab_switch() {
    let mut rt = runtime("");
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    clipboard.set_text("for the second tab");
    rt.state.new_tab();
    let second = rt.state.tab().focus;
    rt.state.select_tab(0);
    rt.state.tab_input.waiting = true;
    press(&mut rt, Key::Command('v'), shortcut());
    press(&mut rt, Key::Tab, ctrl());
    rt.state.select_tab(1);
    rt.update(move |s, tx| s.resume_tab(second, tx));
    rt.frame(FRAME);
    rt.frame(FRAME);
    assert_eq!(rt.state.active, 0);
    assert!(sent(&mut rt).is_empty());
    rt.state.select_tab(1);
    assert_eq!(sent(&mut rt), b"for the second tab");
}

#[test]
fn the_command_chords_survive_a_delayed_tab_switch() {
    let (config, warnings) = Config::from_toml_str(
        "[keybindings]\n\"cmd+t\" = \"new_tab\"\n\"cmd+1\" = \"select_tab_1\"\n\"cmd+w\" = \"close_pane\"",
    ).unwrap();
    assert!(warnings.is_empty());
    let mut rt = runtime_with("first", move |s| s.config = config);
    let cmd = Mods {
        cmd: true,
        logo: true,
        ..Default::default()
    };
    let first = rt.state.tab().focus;
    press(&mut rt, Key::Command('t'), cmd);
    assert_eq!(rt.state.tabs.len(), 2);
    let second = rt.state.tab().focus;
    rt.state.tab_input.waiting = true;
    press(&mut rt, Key::Command('1'), cmd);
    assert_eq!(rt.state.tab().focus, second);
    rt.update(move |s, tx| s.resume_tab(second, tx));
    rt.frame(FRAME);
    assert_eq!(rt.state.tab().focus, first);
    press(&mut rt, Key::Command('w'), cmd);
    assert_eq!(rt.state.tab().focus, second);
    assert!(sent(&mut rt).is_empty());
}
