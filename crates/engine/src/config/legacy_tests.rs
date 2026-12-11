use super::*;
use crate::config::{
    Config, OptionAsAlt, PaneFocusEffect, TabBar, TabBarPosition, TabTitleSource, TabWidthMode,
    Theme, WindowsShell, WorkingDirFallback,
};
use crate::{ClipboardRead, CursorShape};

const DEFAULT: &str = include_str!("legacy_samples/default_config.txt");
const CUSTOM: &str = include_str!("legacy_samples/custom_config.txt");

fn load(toml: &str) -> Config {
    let (config, warnings) = Config::from_toml_str(toml).expect("migrated config parses");
    assert!(warnings.is_empty(), "{warnings:?}\n{toml}");
    config
}

#[test]
fn native_layout_restore_requires_opt_in() {
    assert!(!Config::default().general.native_tab_persistence);
    let migrated = migrate("native_tab_persistence = true", "config.txt");
    assert!(load(&migrated).general.native_tab_persistence);
}

#[test]
fn the_old_default_config_migrates_to_the_golden_file() {
    let toml = migrate(DEFAULT, "config.txt");
    assert_eq!(toml, include_str!("legacy_samples/default_config.toml"));
    let config = load(&toml);
    assert_eq!(Some(config.theme), Theme::named("termy"));
    assert_eq!(config.light_theme, None);
    assert_eq!((config.font.size, config.font.line_height), (14.0, 1.4));
    assert_eq!((config.window.padding.x, config.window.padding.y), (12, 8));
    assert_eq!(config.scrollback.lines, 1000);
    assert!(!toml.contains("term_program"));
    assert_eq!(config.window.tab_bar, TabBar::Auto);
    assert_eq!(config.clipboard.read, ClipboardRead::Ask);
}

#[test]
fn a_customised_config_migrates_to_the_golden_file() {
    let toml = migrate(CUSTOM, "~/.config/termy/config.txt");
    assert_eq!(toml, include_str!("legacy_samples/custom_config.toml"));
    let c = load(&toml);
    let (dark, light) = (
        Theme::named("dracula-plus").unwrap(),
        Theme::named("catppuccin-latte").unwrap(),
    );
    assert_eq!(
        (c.theme.cursor, c.theme.palette[2]),
        (dark.cursor, dark.palette[2])
    );
    let migrated_light = c.light_theme.unwrap();
    assert_eq!(
        (migrated_light.cursor, migrated_light.palette[2]),
        (light.cursor, light.palette[2])
    );
    assert_eq!(c.font.family, "JetBrains Mono");
    assert_eq!(c.font.ui_family, "Inter");
    assert_eq!((c.font.size, c.font.line_height), (15.5, 1.6));
    assert_eq!((c.cursor.shape, c.cursor.blink), (CursorShape::Bar, false));
    assert_eq!((c.window.opacity, c.window.blur), (0.85, true));
    assert_eq!((c.window.padding.x, c.window.padding.y), (20, 6));
    assert_eq!(c.window.pane_focus_effect, PaneFocusEffect::Off);
    assert_eq!(c.window.tab_bar, TabBar::Always);
    assert_eq!(c.keyboard.option_as_alt, OptionAsAlt::Both);
    assert_eq!(c.tabs.tab_bar_position, TabBarPosition::Right);
    assert_eq!(c.tabs.tab_width_mode, TabWidthMode::ActiveGrow);
    assert_eq!(
        c.tabs.tab_title_priority,
        [TabTitleSource::Shell, TabTitleSource::Manual]
    );
    assert_eq!(c.tabs.tab_title_fallback, "Shell");
    assert_eq!(c.clipboard.read, ClipboardRead::Allow);
    assert_eq!(c.shell.program.as_deref(), Some("/bin/zsh"));
    assert_eq!(c.shell.working_dir.as_deref(), Some("~/code"));
    assert_eq!(c.shell.working_dir_fallback, WorkingDirFallback::Process);
    assert_eq!(c.shell.windows_shell, WindowsShell::PowerShellCore);
    assert!(!toml.contains("term_program"));
    assert_eq!(c.shell.colorterm, None);
    assert!(!c.shell.integration);
    assert_eq!(c.scrollback.lines, 5000);
    assert_eq!(c.scrollback.inactive_tab_lines, None);
    assert_eq!(c.mouse.scroll_multiplier, 1.5);
    assert!(c.selection.copy_on_select);
    assert_eq!(c.theme.foreground, crate::Rgb::new(0xe0, 0xe0, 0xe0));
    assert_eq!(c.theme.background, crate::Rgb::new(0x10, 0x10, 0x10));
    assert_eq!(c.theme.palette[1], crate::Rgb::new(0xff, 0, 0));
    assert_eq!(c.theme.palette[12], crate::Rgb::new(0, 0, 0xff));
    assert_eq!(
        c.light_theme.unwrap().palette[12],
        crate::Rgb::new(0, 0, 0xff)
    );
}

/// Every key of the old schema is recognised: none is reported unknown.
#[test]
fn every_old_key_maps_somewhere() {
    const OLD_KEYS: &[(&str, &str)] = &[
        ("theme", "nord"),
        ("theme_mode", "system"),
        ("theme_light", "termy-light"),
        ("theme_dark", "termy"),
        ("app_icon", "old"),
        ("chrome_contrast", "true"),
        ("auto_update", "false"),
        ("multiplexer_enabled", "true"),
        ("tmux_enabled", "true"),
        ("tmux_persistence", "false"),
        ("tmux_exclusive", "true"),
        ("native_tab_persistence", "true"),
        ("native_layout_autosave", "true"),
        ("native_buffer_persistence", "true"),
        ("show_debug_overlay", "true"),
        ("simple_mode", "true"),
        ("onboarding_complete", "false"),
        ("tmux_binary", "/usr/bin/tmux"),
        ("tmux_command_prefix", "ssh host"),
        ("tmux_show_active_pane_border", "true"),
        ("working_dir", "/tmp"),
        ("working_dir_fallback", "home"),
        ("default_working_dir", "home"),
        ("warn_on_quit", "true"),
        ("warn_on_quit_with_running_process", "false"),
        ("tab_title_priority", "manual, shell"),
        ("tab_title_mode", "static"),
        ("tab_title_fallback", "T"),
        ("tab_title_explicit_prefix", "x:"),
        ("tab_title_shell_integration", "false"),
        ("tab_title_prompt_format", "{cwd} $"),
        ("tab_title_command_format", "> {command}"),
        ("tab_close_visibility", "always"),
        ("tab_width_mode", "stable"),
        ("tab_bar_position", "top"),
        ("tab_style", "custom"),
        ("tab_switch_modifier_hints", "false"),
        ("auto_hide_tabbar", "true"),
        ("sidebar_enabled", "true"),
        ("sidebar_width", "300"),
        ("show_termy_in_titlebar", "false"),
        ("windows_shell", "cmd"),
        ("shell", "/bin/fish"),
        ("term", "xterm-termy"),
        ("colorterm", "24bit"),
        ("term_program", "termy"),
        ("macos_option_as_alt", "false"),
        ("window_width", "1000"),
        ("window_height", "700"),
        ("inspector_height", "300"),
        ("font_family", "Menlo"),
        ("ui_font_family", "Menlo"),
        ("font_size", "12"),
        ("line_height", "1.2"),
        ("cursor_style", "block"),
        ("cursor_blink", "false"),
        ("background_opacity", "0.5"),
        ("background_opacity_cells", "true"),
        ("background_blur", "true"),
        ("padding_x", "4"),
        ("padding_y", "4"),
        ("mouse_scroll_multiplier", "2"),
        ("scrollbar_visibility", "always"),
        ("scrollbar_style", "theme"),
        ("scrollback_history", "2000"),
        ("scrollback", "2000"),
        ("inactive_tab_scrollback", "100"),
        ("pane_focus_effect", "cinematic"),
        ("pane_focus_strength", "1.2"),
        ("copy_on_select", "true"),
        ("copy_on_select_toast", "false"),
        ("clipboard_read", "deny"),
        ("command_palette_show_keybinds", "false"),
        ("shell_integration_enabled", "true"),
        ("progress_indicator_enabled", "false"),
        ("keybind", "ctrl-shift-x=copy"),
    ];
    for (key, value) in OLD_KEYS {
        let toml = migrate(&format!("{key} = {value}\n"), "config.txt");
        assert!(!toml.contains("Not carried over"), "{key}:\n{toml}");
        let (_, warnings) = Config::from_toml_str(&toml).expect("parses");
        assert!(warnings.is_empty(), "{key}: {warnings:?}\n{toml}");
    }
    let colors = "[colors]\nforeground = #000000\nbackground = #000000\ncursor = #000000\n";
    let mut colors = colors.to_owned();
    for name in [
        "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
    ] {
        colors.push_str(&format!("{name} = #010203\nbright_{name} = #010203\n"));
    }
    let toml = migrate(&colors, "config.txt");
    let config = load(&toml);
    assert!(
        config
            .theme
            .palette
            .iter()
            .all(|c| *c == crate::Rgb::new(1, 2, 3)),
        "{toml}"
    );
}

#[test]
fn old_triggers_become_chords() {
    let secondary = if cfg!(target_os = "macos") {
        "super"
    } else {
        "ctrl"
    };
    assert_eq!(
        chord("secondary-shift-d").unwrap(),
        format!("{secondary}+shift+d")
    );
    assert_eq!(chord("cmd-=").unwrap(), "super+=");
    assert_eq!(chord("ctrl--").unwrap(), "ctrl+-");
    assert_eq!(chord("Command-Shift-T").unwrap(), "super+shift+t");
    assert_eq!(
        chord("Shift-Alt-Control-PageUp").unwrap(),
        "ctrl+alt+shift+page_up"
    );
    assert_eq!(chord("meta-+").unwrap(), "super+plus");
    assert_eq!(chord("f5").unwrap(), "f5");
    assert_eq!(chord("ctrl-k ctrl-c"), None);
    assert_eq!(chord("fn-f1"), None);
    assert_eq!(chord("ctrl-nosuchkey"), None);
}

#[test]
fn old_tab_and_split_names_resolve_in_both_config_formats() {
    for (old, new) in [
        ("switch_to_tab_1", "select_tab_1"),
        ("switch_to_tab_9", "select_tab_9"),
        ("cycle_tabs", "next_tab"),
        ("split_pane_vertical", "split_right"),
        ("split_pane_horizontal", "split_down"),
        ("toggle_pane_zoom", "zoom_pane"),
    ] {
        let action = crate::config::Action::from_name(old).unwrap();
        assert_eq!(action.name(), new);
        let config = migrate(&format!("keybind = ctrl-shift-y={old}\n"), "config.txt");
        assert!(
            config.contains(&format!("\"ctrl+shift+y\" = \"{new}\"")),
            "{config}"
        );
    }
    assert_eq!(crate::config::Action::from_name("switch_to_tab_10"), None);
}

#[test]
fn old_pane_tab_and_find_actions_keep_their_binds() {
    for action in [
        "focus_pane_next",
        "focus_pane_previous",
        "focus_pane_3",
        "rename_tab",
        "toggle_tab_bar_visibility",
        "select_all",
        "search_next",
        "toggle_search_regex",
        "close_search",
    ] {
        let toml = migrate(&format!("keybind = ctrl-shift-y={action}\n"), "config.txt");
        assert!(
            toml.contains(&format!("\"ctrl+shift+y\" = \"{action}\"")),
            "{action}:\n{toml}"
        );
        let (_, warnings) = Config::from_toml_str(&toml).expect("parses");
        assert!(warnings.is_empty(), "{action}: {warnings:?}");
    }
}

#[test]
fn migrate_file_writes_once_and_keeps_the_old_file() {
    let dir = std::env::temp_dir().join(format!("termy-migrate-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (old, new) = (dir.join("config.txt"), dir.join("sub/config.toml"));
    assert!(!migrate_file(&old, &new).unwrap(), "no old file");
    std::fs::write(&old, "font_size = 18\n").unwrap();
    assert!(migrate_file(&old, &new).unwrap());
    assert_eq!(std::fs::read_to_string(&old).unwrap(), "font_size = 18\n");
    let (config, warnings) = Config::from_path(&new).unwrap();
    assert!(warnings.is_empty());
    assert_eq!(config.font.size, 18.0);
    std::fs::write(&new, "# mine\n").unwrap();
    assert!(
        !migrate_file(&old, &new).unwrap(),
        "an existing config.toml is never replaced"
    );
    assert_eq!(std::fs::read_to_string(&new).unwrap(), "# mine\n");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "writes the golden files: cargo test -p termy-engine -- --ignored write_golden_files"]
fn write_golden_files() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/config/legacy_samples");
    std::fs::write(
        dir.join("default_config.toml"),
        migrate(DEFAULT, "config.txt"),
    )
    .unwrap();
    let custom = migrate(CUSTOM, "~/.config/termy/config.txt");
    std::fs::write(dir.join("custom_config.toml"), custom).unwrap();
}
