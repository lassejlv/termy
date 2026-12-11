//! Keybindings, the font size, and config changes applied to a running window.

use termy_engine::config::Theme;
use termy_engine::{CursorShape, Rgb};

use super::*;

fn ctrl_shift() -> Mods {
    Mods {
        shift: true,
        ..open_mods()
    }
}

fn background(rt: &mut Runtime<Term>) -> Rgb {
    with_terminal(rt, |t| t.palette().background)
}

#[test]
fn font_size_chords_change_the_grid_and_keep_the_window() {
    let mut rt = runtime("$ ");
    let (cols, rows) = rt.state.pane().size;
    let window = rt.state.area;
    press(&mut rt, Key::Command('='), open_mods());
    assert_eq!(rt.state.font_size(), 15.0);
    let (wider, taller) = rt.state.pane().size;
    assert!(wider < cols && taller <= rows, "{:?}", rt.state.pane().size);
    assert_eq!(
        with_terminal(&mut rt, |t| (t.cols(), t.rows())),
        rt.state.pane().size
    );
    // Ctrl+Shift+= types `+`, which `ctrl+plus` binds.
    press(&mut rt, Key::Command('+'), ctrl_shift());
    assert_eq!(rt.state.font_size(), 16.0);
    for _ in 0..3 {
        press(&mut rt, Key::Command('-'), open_mods());
    }
    assert_eq!(rt.state.font_size(), 13.0);
    assert!(rt.state.pane().size.0 > cols);
    press(&mut rt, Key::Command('0'), open_mods());
    assert_eq!(rt.state.font_size(), 14.0);
    assert_eq!(rt.state.pane().size, (cols, rows));
    assert_eq!(rt.state.area, window, "the window keeps its size");
    assert!(
        sent(&mut rt).is_empty(),
        "bound chords don't reach the shell"
    );
}

#[test]
fn an_unbound_chord_reaches_the_shell_and_a_rebound_one_runs_its_action() {
    let mut rt = runtime("$ ");
    let (mut config, _) = Config::from_toml_str(
        "[keybindings]\n\"ctrl+=\" = \"none\"\n\"alt+c\" = \"clear_scrollback\"\n",
    )
    .unwrap();
    config.font.size = rt.state.config.font.size;
    rt.state.apply_config(config, 2.0);
    press(&mut rt, Key::Command('='), ctrl());
    assert_eq!(rt.state.font_size(), 14.0);
    assert!(
        !sent(&mut rt).is_empty(),
        "the chord is the application's again"
    );
    feed(&mut rt, &"line\r\n".repeat(40));
    assert!(with_terminal(&mut rt, |t| t.history_len()) > 0);
    press(
        &mut rt,
        text("c"),
        Mods {
            alt: true,
            ..Mods::default()
        },
    );
    assert_eq!(with_terminal(&mut rt, |t| t.history_len()), 0);
    assert!(sent(&mut rt).is_empty());
}

#[test]
fn history_chords_scroll_the_main_screen_and_pass_through_on_the_alternate_one() {
    let mut rt = runtime(&"line\r\n".repeat(100));
    let top = shortcut();
    press(&mut rt, Key::Home, top);
    let history = with_terminal(&mut rt, |t| t.history_len());
    assert_eq!(with_terminal(&mut rt, |t| t.display_offset()), history);
    press(&mut rt, Key::End, top);
    assert_eq!(with_terminal(&mut rt, |t| t.display_offset()), 0);
    assert!(sent(&mut rt).is_empty());
    feed(&mut rt, "\x1b[?1049h");
    press(&mut rt, Key::Home, top);
    assert_eq!(with_terminal(&mut rt, |t| t.display_offset()), 0);
    assert!(
        !sent(&mut rt).is_empty(),
        "the full-screen application gets the key"
    );
}

#[test]
fn a_new_config_applies_its_theme_font_cursor_and_padding_live() {
    let mut rt = runtime("$ ");
    let nord = Theme::named("nord").unwrap();
    let (config, warnings) = Config::from_toml_str(
        "[theme]\nname = \"nord\"\n[font]\nsize = 20\n[cursor]\nstyle = \"bar\"\n[window]\npadding = { x = 30, y = 30 }\n",
    )
    .unwrap();
    assert!(warnings.is_empty());
    let (cols, _) = rt.state.pane().size;
    rt.update(move |s, tx| s.apply_config(config, tx.scale()));
    rt.frame(FRAME);
    assert_eq!(background(&mut rt), nord.background);
    assert_eq!(rt.state.pane().screen.window_bg, nord.background);
    assert_eq!(rt.state.font_size(), 20.0);
    assert!(rt.state.pane().size.0 < cols);
    assert_eq!(rt.state.metrics.pad, [30.0, 30.0]);
    assert_eq!(
        with_terminal(&mut rt, |t| t.cursor().shape),
        CursorShape::Bar
    );
}

#[test]
fn a_broken_config_file_keeps_the_config_and_raises_an_alert() {
    let dir = std::env::temp_dir().join(format!("termy-reload-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.toml");
    let mut rt = runtime("$ ");
    std::fs::write(&path, "[theme]\nname = \"gruvbox-dark\"\n").unwrap();
    let p = path.clone();
    rt.update(move |s, tx| s.reload_from(&p, tx));
    rt.frame(FRAME);
    let gruvbox = Theme::named("gruvbox-dark").unwrap();
    assert_eq!(background(&mut rt), gruvbox.background);
    assert!(rt.state.notice.is_none());
    std::fs::write(&path, "[theme\nname = \"nord\"\n").unwrap();
    let p = path.clone();
    rt.update(move |s, tx| s.reload_from(&p, tx));
    rt.frame(FRAME);
    assert_eq!(
        background(&mut rt),
        gruvbox.background,
        "the old config stays"
    );
    let dialog = rt.state.extras.asking.as_ref().expect("a native alert");
    assert!(dialog.detail.contains("config.toml:"), "{}", dialog.detail);
    assert!(
        rt.state.notice.is_none(),
        "nothing drawn in the window for it"
    );
    answer(&mut rt, Some(1));
    // A key the config doesn't know is a warning: a notice that takes no input and times out.
    std::fs::write(&path, "[theme]\nname = \"gruvbox-dark\"\nfrobnicate = 1\n").unwrap();
    rt.update(move |s, tx| s.reload_from(&path, tx));
    rt.frame(FRAME);
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some("notice"))
    );
    drag(&mut rt, (0, 0), (1, 0));
    assert!(rt.state.selection().is_some(), "the notice takes no input");
    rt.frame(crate::reload::NOTICE + 0.1);
    rt.frame(FRAME);
    assert!(rt.state.notice.is_none(), "the notice times out");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_light_and_dark_theme_follow_the_system_appearance() {
    let mut rt = runtime("$ ");
    let (config, _) = Config::from_toml_str(
        "[theme]\nname = { light = \"solarized-light\", dark = \"one-dark\" }\n",
    )
    .unwrap();
    rt.update(move |s, tx| s.apply_config(config, tx.scale()));
    rt.frame(FRAME);
    let light = Theme::named("solarized-light").unwrap();
    let dark = Theme::named("one-dark").unwrap();
    rt.set_system_dark(false);
    rt.frame(FRAME);
    rt.frame(FRAME);
    assert_eq!(background(&mut rt), light.background);
    rt.set_system_dark(true);
    rt.frame(FRAME);
    rt.frame(FRAME);
    assert_eq!(background(&mut rt), dark.background);
}

#[test]
fn blinking_text_hides_and_shows_while_the_window_is_focused() {
    let mut rt = runtime("\x1b[5mblink\x1b[0m steady");
    let glyphs = |rt: &Runtime<Term>| rt.instances.len();
    let shown = glyphs(&rt);
    let mut seen_off = false;
    for _ in 0..120 {
        rt.frame(FRAME);
        if rt.state.text_blink_off {
            seen_off = true;
            assert!(glyphs(&rt) < shown, "the blinking word's glyphs are hidden");
            break;
        }
    }
    assert!(seen_off, "blinking text reaches its hidden phase");
    rt.window_focus(false);
    rt.frame(FRAME);
    rt.frame(FRAME);
    assert!(
        !rt.state.text_blink_off,
        "an unfocused window shows blinking text"
    );
    assert_eq!(glyphs(&rt), shown, "unfocused, as first drawn");
}

/// Three commands the way a shell with OSC 133 integration prints them.
fn marked_commands() -> String {
    let mut out = String::new();
    for cmd in 1..=3 {
        out.push_str(&format!(
            "\x1b]133;A\x07$ \x1b]133;B\x07cmd{cmd}\r\n\x1b]133;C\x07"
        ));
        for line in 0..30 {
            out.push_str(&format!("out{cmd} {line}\r\n"));
        }
        out.push_str("\x1b]133;D;0\x07");
    }
    out.push_str("\x1b]133;A\x07$ \x1b]133;B\x07");
    out
}

fn top_row(rt: &mut Runtime<Term>) -> String {
    with_terminal(rt, |t| {
        let mut s = String::new();
        for cell in t.viewport_row(0).cells() {
            if let Some(c) = cell.char() {
                s.push(c);
            }
        }
        s.trim_end().to_owned()
    })
}

#[test]
fn prompt_chords_jump_between_marked_prompts() {
    let mut rt = runtime(&marked_commands());
    let prev = shortcut();
    let (up, down) = if cfg!(target_os = "macos") {
        (Key::Up, Key::Down)
    } else {
        (Key::Command('z'), Key::Command('x'))
    };
    press(&mut rt, up.clone(), prev);
    assert_eq!(top_row(&mut rt), "$ cmd3");
    press(&mut rt, up, prev);
    assert_eq!(top_row(&mut rt), "$ cmd2");
    press(&mut rt, down.clone(), prev);
    assert_eq!(top_row(&mut rt), "$ cmd3");
    press(&mut rt, down, prev);
    assert_eq!(
        with_terminal(&mut rt, |t| t.display_offset()),
        0,
        "past the last, the bottom"
    );
    assert!(sent(&mut rt).is_empty());
}

#[test]
fn the_last_commands_output_is_selected() {
    let mut rt = runtime(&marked_commands());
    press(
        &mut rt,
        Key::Command(if cfg!(target_os = "macos") { 'a' } else { 'g' }),
        ctrl_shift(),
    );
    let text = rt.state.selected_text();
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.first(), Some(&"out3 0"));
    assert_eq!(lines.last(), Some(&"out3 29"));
    assert_eq!(lines.len(), 30);
}

#[test]
fn notifications_mark_their_tab_and_never_show_in_the_window() {
    let mut rt = runtime("$ ");
    rt.update(|s, _| s.focused = true);
    feed(&mut rt, "\x1b]777;notify;Build;finished in 3s\x07");
    assert!(rt.state.notice.is_none());
    assert!(
        !rt.state.tab().attention,
        "the tab being looked at isn't marked"
    );
    rt.update(|s, _| s.focused = false);
    feed(&mut rt, "\x1b]9;Claude is waiting for your input\x07");
    assert!(rt.state.notice.is_none() && rt.find("notice").is_none());
    assert!(rt.state.tab().attention, "in the background it is");
    rt.update(|s, tx| crate::app::on_focus(s, true, tx));
    assert!(!rt.state.tab().attention, "seen once the window is focused");
}

#[test]
fn xtwinops_reports_the_cell_size_in_pixels() {
    let mut rt = runtime("$ ");
    let m = rt.state.metrics;
    let reply = with_terminal(&mut rt, |t| {
        t.feed(b"\x1b[16t");
        t.take_output().unwrap_or_default()
    });
    let expected = format!(
        "\x1b[6;{};{}t",
        (m.cell_h * 2.0).round(),
        (m.cell_w * 2.0).round()
    );
    assert_eq!(String::from_utf8_lossy(&reply), expected);
}

#[test]
fn double_width_and_height_rows_draw_scaled_over_a_blank_grid_row() {
    let mut rt = runtime("\x1b#6wide\r\n\x1b#3TALL\r\n\x1b#4TALL\r\nplain");
    for key in ["double-0", "double-1", "double-2"] {
        assert!(rt.find(key).is_some(), "{key}");
    }
    assert!(rt.find("double-3").is_none());
    assert_eq!(rt.state.pane().screen.doubles().len(), 3);
    // Cells of a double row are two columns wide: dragging over screen columns 0-7 selects
    // the four cells under them.
    drag(&mut rt, (0, 0), (7, 0));
    assert_eq!(rt.state.selected_text(), "wide");
    feed(&mut rt, "\x1b[H\x1b#5");
    assert!(rt.find("double-0").is_none(), "back to a single row");
}

#[test]
fn a_program_resize_moves_the_window_when_it_fits_and_is_undone_when_not() {
    let mut rt = runtime("$ ");
    let window = rt.state.pane().size;
    // Headless, no display is known: the request is undone.
    feed(&mut rt, "\x1b[?40h\x1b[8;12;50t");
    rt.frame(FRAME);
    assert_eq!(rt.state.pane().size, window);
    assert_eq!(
        with_terminal(&mut rt, |t| (t.cols(), t.rows())),
        window,
        "undone"
    );
    // A display it fits on: the window follows, and the grid with it.
    let display = rune::Display {
        id: None,
        name: None,
        position: (0, 0),
        size: (3840, 2160),
        scale: 2.0,
        primary: true,
    };
    with_terminal(&mut rt, |t| t.resize(50, 12));
    let one = [display.clone()];
    rt.update(move |s, tx| s.program_resize(50, 12, &one, tx));
    rt.frame(FRAME);
    assert_eq!(
        with_terminal(&mut rt, |t| (t.cols(), t.rows())),
        (50, 12),
        "kept while the window is asked to resize"
    );
    // The host resizes the window as asked (a headless Runtime only records the request).
    let size = rt.state.metrics.window_size(50, 12);
    rt.set_viewport((size.0, size.1 + rt.state.area_top), 2.0);
    rt.frame(FRAME);
    rt.frame(FRAME);
    assert_eq!(
        rt.state.pane().size,
        (50, 12),
        "the grid fills the resized window"
    );
    // Too big for it: undone.
    with_terminal(&mut rt, |t| t.resize(1000, 1000));
    rt.update(move |s, tx| s.program_resize(1000, 1000, &[display], tx));
    rt.frame(FRAME);
    assert_eq!(with_terminal(&mut rt, |t| (t.cols(), t.rows())), (50, 12));
}

#[test]
fn programs_hear_when_the_theme_turns_light() {
    let mut rt = runtime("\x1b[?2031h");
    let (config, _) =
        Config::from_toml_str("[theme]\nname = \"catppuccin-latte\"\n").expect("a config");
    rt.update(move |s, tx| s.apply_config(config, tx.scale()));
    rt.frame(FRAME);
    let sent = sent(&mut rt);
    assert!(sent.ends_with(b"\x1b[?997;2n"), "{sent:?}");
}

#[test]
fn every_bundled_theme_can_be_selected_by_id_and_applies_to_live_panes() {
    use termy_engine::config::{Theme, theme_names};
    let mut rt = runtime("hello");
    let mut count = 0;
    for (id, _) in theme_names() {
        let (next, warnings) = Config::from_toml_str(&format!("[theme]\nname = \"{id}\"")).unwrap();
        assert!(warnings.is_empty(), "{id}: {warnings:?}");
        let expected = Theme::named(id).expect(id);
        rt.state.apply_config(next, 2.0);
        assert_eq!(rt.state.theme(), &expected, "{id}");
        assert_eq!(
            rt.state.pane().screen.window_bg,
            expected.background,
            "{id}"
        );
        count += 1;
    }
    assert!(count >= 818);
}
