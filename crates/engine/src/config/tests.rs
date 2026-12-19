use super::*;

fn load(src: &str) -> (Config, Vec<String>) {
    let (config, warnings) = Config::from_toml_str(src).expect("parses");
    (config, warnings.iter().map(ToString::to_string).collect())
}

#[test]
fn empty_file_gives_defaults() {
    let (config, warnings) = load("");
    assert_eq!(config, Config::default());
    assert!(warnings.is_empty());
    assert_eq!(config.font.size, 14.0);
    assert_eq!(config.scrollback.lines, 10_000);
    assert_eq!(config.theme.background, hex(0x0b1020));
    assert_eq!((config.font.line_height, config.window.padding.y), (1.4, 8));
    assert_eq!(config.shell.term_program, TermProgram::Ghostty);
}

#[test]
fn reads_every_field() {
    let (config, warnings) = load(
        r##"
[font]
family = "Iosevka Term"
size = 13.5
line_height = 1
builtin_symbols = false

[window]
padding = { x = 4, y = 0 }
opacity = 0.9
translucent = false
tab_bar = "always"
pane_focus_effect = "cinematic"
pane_focus_strength = 1.2

[cursor]
style = "bar"
blink = false

[keyboard]
option_as_alt = "left"

[scrollback]
lines = 5000

[selection]
word_separators = ":=,"

[shell]
program = "/bin/zsh"
args = ["-l", "-i"]
env = { EDITOR = "nvim", LANG = "en_DK.UTF-8" }

[theme]
foreground = "#ffffff"
background = "#000000"
cursor = "#FF0000"
selection = "#123456"
palette = [
  "#000000", "#010101", "#020202", "#030303", "#040404", "#050505", "#060606", "#070707",
  "#080808", "#090909", "#0a0a0a", "#0b0b0b", "#0c0c0c", "#0d0d0d", "#0e0e0e", "#0f0f0f",
]
"##,
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(
        config.font,
        FontConfig {
            family: "Iosevka Term".into(),
            size: 13.5,
            line_height: 1.0,
            builtin_symbols: false,
            ..Config::default().font
        }
    );
    assert_eq!(
        config.window,
        WindowConfig {
            padding: Padding { x: 4, y: 0 },
            opacity: 0.9,
            translucent: false,
            tab_bar: TabBar::Always,
            pane_focus_effect: PaneFocusEffect::Cinematic,
            pane_focus_strength: 1.2,
            ..Config::default().window
        }
    );
    assert_eq!(
        config.cursor,
        CursorConfig {
            shape: CursorShape::Bar,
            blink: false
        }
    );
    assert_eq!(config.keyboard.option_as_alt, OptionAsAlt::Left);
    assert_eq!(config.scrollback.lines, 5000);
    assert_eq!(config.selection.word_separators, ":=,");
    assert_eq!(config.shell.program.as_deref(), Some("/bin/zsh"));
    assert_eq!(config.shell.args, ["-l", "-i"]);
    assert_eq!(
        config.shell.env,
        [
            ("EDITOR".to_owned(), "nvim".to_owned()),
            ("LANG".to_owned(), "en_DK.UTF-8".to_owned())
        ]
    );
    assert_eq!(
        config.theme.foreground,
        Rgb {
            r: 255,
            g: 255,
            b: 255
        }
    );
    assert_eq!(config.theme.background, hex(0));
    assert_eq!(config.theme.cursor, hex(0xff0000));
    assert_eq!(config.theme.selection, hex(0x123456));
    for (i, color) in config.theme.palette.iter().enumerate() {
        assert_eq!(
            *color,
            Rgb {
                r: i as u8,
                g: i as u8,
                b: i as u8
            }
        );
    }
}

#[test]
fn workspace_recovery_requires_an_explicit_boolean() {
    for (value, enabled, warnings) in [("true", true, 0), ("false", false, 0), ("'true'", false, 1)]
    {
        let (config, notes) = load(&format!("[general]\nrestore_workspace = {value}"));
        assert_eq!(
            (config.general.restore_workspace, notes.len()),
            (enabled, warnings)
        );
    }
    assert!(!Config::default().general.restore_workspace);
}

#[test]
fn auto_update_installs_notifies_or_stays_off() {
    let mode = |value: &str| {
        let (c, warnings) = load(&format!("[general]\nauto_update = {value}\n"));
        (c.general.auto_update, warnings.len())
    };
    assert_eq!(Config::default().general.auto_update, AutoUpdate::Install);
    assert_eq!(mode("true"), (AutoUpdate::Install, 0));
    assert_eq!(mode("false"), (AutoUpdate::Off, 0));
    assert_eq!(mode("\"notify\""), (AutoUpdate::Notify, 0));
    assert_eq!(mode("\"Notify\""), (AutoUpdate::Notify, 0));
    assert_eq!(mode("\"off\""), (AutoUpdate::Off, 0));
    assert_eq!(mode("\"sometimes\""), (AutoUpdate::Install, 1));
    assert_eq!(mode("3"), (AutoUpdate::Install, 1));
}

#[test]
fn padding_accepts_a_table_section_and_dotted_keys() {
    let (config, warnings) = load("[window.padding]\nx = 1\ny = 2\n");
    assert!(warnings.is_empty());
    assert_eq!(config.window.padding, Padding { x: 1, y: 2 });
    let (config, _) = load("window.padding.x = 7\nfont.size = 20");
    assert_eq!(config.window.padding, Padding { x: 7, y: 8 });
    assert_eq!(config.font.size, 20.0);
}

#[test]
fn cursor_styles() {
    for (name, style) in [
        ("block", CursorShape::Block),
        ("bar", CursorShape::Bar),
        ("underline", CursorShape::Underline),
    ] {
        assert_eq!(
            load(&format!("cursor.style = \"{name}\"")).0.cursor.shape,
            style
        );
    }
}

#[test]
fn bad_values_warn_and_keep_defaults() {
    let cases: &[(&str, &str)] = &[
        (
            "font.family = 3",
            "1:15: `font.family` must be a string, got 3; using default",
        ),
        (
            "font.family = \"\"",
            "1:15: `font.family` must be a non-empty string, got \"\"; using default",
        ),
        (
            "font.size = 0",
            "1:13: `font.size` must be a number from 1 to 200, got 0; using default",
        ),
        (
            "font.size = \"big\"",
            "`font.size` must be a number from 1 to 200, got \"big\"",
        ),
        (
            "font.size = nan",
            "`font.size` must be a number from 1 to 200",
        ),
        (
            "font.line_height = 9.5",
            "`font.line_height` must be a number from 0.5 to 3, got 9.5",
        ),
        (
            "window.opacity = 1.5",
            "`window.opacity` must be a number from 0 to 1",
        ),
        (
            "window.padding = 5",
            "`window.padding` must be a table, got 5",
        ),
        (
            "window.padding = { x = -1 }",
            "`window.padding.x` must be an integer from 0 to 1000, got -1",
        ),
        (
            "window.padding = { y = 2.5 }",
            "`window.padding.y` must be an integer from 0 to 1000, got 2.5",
        ),
        (
            "cursor.style = \"beam\"",
            "`cursor.style` must be \"block\", \"bar\" or \"underline\", got \"beam\"",
        ),
        (
            "cursor.blink = \"yes\"",
            "`cursor.blink` must be true or false, got \"yes\"",
        ),
        (
            "keyboard.option_as_alt = \"meta\"",
            "`keyboard.option_as_alt` must be \"none\", \"left\", \"right\" or \"both\", got \"meta\"",
        ),
        (
            "scrollback.lines = 1_000_000",
            "`scrollback.lines` must be an integer from 0 to 100000",
        ),
        (
            "scrollback.lines = []",
            "`scrollback.lines` must be an integer from 0 to 100000, got an array",
        ),
        (
            "shell.program = false",
            "`shell.program` must be a string, got a boolean",
        ),
        ("shell.args = \"-l\"", "`shell.args` must be an array"),
        (
            "shell.args = [\"-l\", 1]",
            "`shell.args` must be a string, got 1",
        ),
        ("shell.env = [\"A=1\"]", "`shell.env` must be a table"),
        (
            "shell.env = { A = 1 }",
            "`shell.env.A` must be a string, got 1",
        ),
        (
            "theme.foreground = \"red\"",
            "`theme.foreground` must be a \"#rrggbb\" color, got \"red\"",
        ),
        (
            "theme.background = \"#fff\"",
            "`theme.background` must be a \"#rrggbb\" color",
        ),
        (
            "theme.cursor = \"#gggggg\"",
            "`theme.cursor` must be a \"#rrggbb\" color",
        ),
        (
            "theme.selection = 0x123456",
            "`theme.selection` must be a \"#rrggbb\" color, got 1193046",
        ),
        (
            "theme.palette = [\"#000000\"]",
            "1:17: `theme.palette` must have 16 colors, got 1; using defaults",
        ),
        (
            "theme.palette = \"#000000\"",
            "`theme.palette` must be an array",
        ),
        ("font = 1", "1:8: `font` must be a table, got 1"),
    ];
    for (src, want) in cases {
        let (config, warnings) = load(src);
        assert_eq!(warnings.len(), 1, "{src}: {warnings:?}");
        assert!(
            warnings[0].contains(want),
            "{src}: {:?} does not contain {want:?}",
            warnings[0]
        );
        assert_eq!(config, Config::default(), "{src}");
    }
}

#[test]
fn bad_entries_keep_the_rest() {
    let (config, warnings) = load(
        "[font]\nsize = -3\nfamily = \"Mono\"\n[theme]\npalette = [\"#ffffff\", \"bad\", \"#ffffff\", \"#ffffff\", \"#ffffff\", \"#ffffff\", \"#ffffff\", \"#ffffff\", \"#ffffff\", \"#ffffff\", \"#ffffff\", \"#ffffff\", \"#ffffff\", \"#ffffff\", \"#ffffff\", \"#ffffff\"]\n[shell.env]\nA = \"1\"\nB = 2\n",
    );
    assert_eq!(warnings.len(), 3, "{warnings:?}");
    assert_eq!(config.font.size, 14.0);
    assert_eq!(config.font.family, "Mono");
    assert_eq!(config.theme.palette[0], hex(0xffffff));
    assert_eq!(config.theme.palette[1], Theme::default().palette[1]);
    assert_eq!(config.theme.palette[2], hex(0xffffff));
    assert_eq!(config.shell.env, [("A".to_owned(), "1".to_owned())]);
}

#[test]
fn unknown_keys_warn_with_position() {
    let (config, warnings) = load(
        "[font]\nsize = 12\nweight = \"bold\"\n[colors]\nx = 1\n[window.padding]\nz = 3\ntop = 1\n",
    );
    assert_eq!(config.font.size, 12.0);
    assert_eq!(
        warnings,
        [
            "3:1: unknown key `font.weight`",
            "4:2: unknown section `colors`",
            "7:1: unknown key `window.padding.z`",
            "8:1: unknown key `window.padding.top`",
        ]
    );
}

#[test]
fn syntax_errors_fail_with_line_and_column() {
    let err = Config::from_toml_str("[font]\nsize = = 3\n").unwrap_err();
    assert_eq!(
        err.to_string(),
        "invalid config at 2:8: expected a value, found `=`"
    );
    let ConfigError::Parse(e) = err else {
        panic!("not a parse error")
    };
    assert_eq!(e.pos, Pos { line: 2, col: 8 });
}

#[test]
fn from_path_reads_files_and_reports_io_errors() {
    let dir = std::env::temp_dir().join(format!("termy-config-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.toml");
    std::fs::write(&path, "scrollback.lines = 42\n").unwrap();
    let (config, warnings) = Config::from_path(&path).unwrap();
    assert_eq!(config.scrollback.lines, 42);
    assert!(warnings.is_empty());
    let missing = Config::from_path(&dir.join("missing.toml")).unwrap_err();
    assert!(matches!(missing, ConfigError::Io(e) if e.kind() == io::ErrorKind::NotFound));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn parses_colors() {
    assert_eq!(
        parse_color("#c0caf5"),
        Some(Rgb {
            r: 0xc0,
            g: 0xca,
            b: 0xf5
        })
    );
    assert_eq!(parse_color("#C0CAF5"), Some(hex(0xc0caf5)));
    assert_eq!(parse_color("c0caf5"), None);
    assert_eq!(parse_color("#c0caf"), None);
    assert_eq!(parse_color("#+0caf5"), None);
}

#[test]
fn terminal_options_carry_theme_cursor_and_scrollback() {
    let (config, _) = load(
        "scrollback.lines = 77\ncursor.style = \"underline\"\ncursor.blink = false\ntheme.palette = [\"#000001\", \"#000002\", \"#000003\", \"#000004\", \"#000005\", \"#000006\", \"#000007\", \"#000008\", \"#000009\", \"#00000a\", \"#00000b\", \"#00000c\", \"#00000d\", \"#00000e\", \"#00000f\", \"#000010\"]",
    );
    let opts = config.terminal_options(120, 40);
    assert_eq!((opts.cols, opts.rows, opts.scrollback_lines), (120, 40, 77));
    assert_eq!(
        (opts.cursor_shape, opts.cursor_blink),
        (CursorShape::Underline, false)
    );
    assert_eq!(opts.palette.foreground, config.theme.foreground);
    assert_eq!(opts.palette.background, config.theme.background);
    assert_eq!(opts.palette.cursor, Some(config.theme.cursor));
    assert_eq!(opts.palette.colors[0], hex(1));
    assert_eq!(opts.palette.colors[15], hex(0x10));
    assert_eq!(opts.palette.colors[16..], Palette::default().colors[16..]);
}

#[test]
fn default_path_ends_in_termy_config() {
    if let Some(path) = Config::default_path() {
        assert!(path.ends_with("termy/config.toml"), "{}", path.display());
    }
}

#[test]
fn theme_names_select_built_in_themes_and_overrides_apply_on_top() {
    for (name, _) in THEMES {
        let (config, warnings) = load(&format!("[theme]\nname = \"{name}\""));
        assert!(warnings.is_empty(), "{name}: {warnings:?}");
        assert_eq!(Some(config.theme), Theme::named(name));
        assert_eq!(config.light_theme, None);
    }
    // The name applies first, wherever it is written.
    let (config, warnings) = load("[theme]\nbackground = \"#000000\"\nname = \"nord\"\n");
    assert!(warnings.is_empty(), "{warnings:?}");
    let nord = Theme::named("nord").unwrap();
    assert_eq!(config.theme.background, hex(0));
    assert_eq!(config.theme.foreground, nord.foreground);
    assert_eq!(config.theme.palette, nord.palette);
}

#[test]
fn a_light_and_dark_theme_pair_takes_the_same_overrides() {
    let (config, warnings) = load(
        "[theme]\nname = { light = \"catppuccin-latte\", dark = \"catppuccin-mocha\" }\ncursor = \"#ff0000\"\n",
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    let light = config.light_theme.expect("a light theme");
    assert_eq!(
        light.background,
        Theme::named("catppuccin-latte").unwrap().background
    );
    assert_eq!(
        config.theme.background,
        Theme::named("catppuccin-mocha").unwrap().background
    );
    assert_eq!(light.cursor, hex(0xff0000));
    assert_eq!(config.theme.cursor, hex(0xff0000));
    // A pair without a dark theme uses the default for dark.
    let (config, _) = load("[theme]\nname = { light = \"solarized-light\" }\n");
    assert_eq!(config.theme, Theme::default());
    assert_eq!(config.light_theme, Theme::named("solarized-light"));
}

#[test]
fn unknown_theme_names_warn_and_keep_the_default() {
    let (config, warnings) = load("[theme]\nname = \"no-such-theme\"\n");
    assert_eq!(config.theme, Theme::default());
    assert_eq!(warnings.len(), 1);
    assert!(
        warnings[0].starts_with("2:8: `theme.name` must be a built-in theme"),
        "{}",
        warnings[0]
    );
    let (_, warnings) = load("[theme]\nname = { light = \"nord\", dusk = \"nord\" }\n");
    assert_eq!(warnings, ["2:26: unknown key `theme.name.dusk`"]);
}

#[test]
fn chords_parse_modifiers_and_keys() {
    let chord = |mods, key| Some(Chord { mods, key });
    let cs = ChordMods::CTRL | ChordMods::SHIFT;
    assert_eq!(Chord::parse("ctrl+shift+c"), chord(cs, ChordKey::Char('c')));
    assert_eq!(Chord::parse("Ctrl+Shift+C"), chord(cs, ChordKey::Char('c')));
    assert_eq!(
        Chord::parse("cmd+="),
        chord(ChordMods::SUPER, ChordKey::Char('='))
    );
    assert_eq!(
        Chord::parse("ctrl++"),
        chord(ChordMods::CTRL, ChordKey::Char('+'))
    );
    assert_eq!(
        Chord::parse("ctrl+plus"),
        chord(ChordMods::CTRL, ChordKey::Char('+'))
    );
    assert_eq!(
        Chord::parse("ctrl+-"),
        chord(ChordMods::CTRL, ChordKey::Char('-'))
    );
    assert_eq!(
        Chord::parse("option+page_up"),
        chord(ChordMods::ALT, ChordKey::PageUp)
    );
    assert_eq!(
        Chord::parse("super+f12"),
        chord(ChordMods::SUPER, ChordKey::F(12))
    );
    assert_eq!(Chord::parse("f1"), chord(ChordMods::NONE, ChordKey::F(1)));
    for bad in ["", "ctrl+", "hyper+c", "ctrl+f25", "ctrl+pageup", "ctrl+ab"] {
        assert_eq!(Chord::parse(bad), None, "{bad:?}");
    }
}

#[test]
fn keybindings_replace_and_unbind_defaults() {
    let defaults = Keybindings::default();
    assert!(defaults.iter().count() >= 15, "every default chord parses");
    // Actions old Termy left unbound too: they run from a binding the user adds.
    let unbound = [
        Action::MinimizeWindow,
        Action::RestartApp,
        Action::SwitchTheme,
        Action::PrettifyConfig,
        Action::AppInfo,
        Action::CheckForUpdates,
        Action::ViewReleaseNotes,
        Action::BrowseReleaseNotes,
        Action::SetDefaultTerminal,
    ];
    for &(name, action) in ACTIONS {
        assert_eq!(Action::from_name(name), Some(action));
        assert_eq!(action.name(), name);
        assert!(
            unbound.contains(&action) || defaults.chords(action).next().is_some(),
            "{name} has a default chord"
        );
    }
    let (config, warnings) = load(
        "[keybindings]\n\"ctrl+shift+c\" = \"none\"\n\"alt+c\" = \"copy\"\n\"ctrl+shift+v\" = \"search\"\n",
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    let k = &config.keybindings;
    let ctrl_shift = |c| Chord {
        mods: ChordMods::CTRL | ChordMods::SHIFT,
        key: ChordKey::Char(c),
    };
    let alt_c = Chord::parse("alt+c").unwrap();
    assert!(!k.iter().any(|(c, _)| *c == ctrl_shift('c')));
    assert!(k.iter().any(|&(c, a)| c == alt_c && a == Action::Copy));
    assert!(
        k.iter()
            .any(|&(c, a)| c == ctrl_shift('v') && a == Action::Search)
    );
    assert!(
        !k.iter()
            .any(|&(c, a)| c == ctrl_shift('v') && a == Action::Paste)
    );
}

#[test]
fn bad_keybindings_warn() {
    let (config, warnings) =
        load("[keybindings]\n\"hyper+x\" = \"copy\"\n\"ctrl+x\" = \"launch\"\n\"ctrl+y\" = 3\n");
    assert_eq!(config.keybindings, Keybindings::default());
    assert_eq!(warnings.len(), 3);
    assert!(
        warnings[0].starts_with("2:13: `keybindings.hyper+x`: not a key chord"),
        "{}",
        warnings[0]
    );
    assert!(
        warnings[1].starts_with("3:12: `keybindings.ctrl+x` must be \"none\" or one of \"copy\""),
        "{}",
        warnings[1]
    );
    assert!(
        warnings[2].starts_with("4:12: `keybindings.ctrl+y` must be a string"),
        "{}",
        warnings[2]
    );
}

#[test]
fn shell_integration_settings() {
    let (config, warnings) = load("");
    assert!(warnings.is_empty());
    assert!(config.shell.integration);
    assert_eq!(
        config.shell.integration_features,
        crate::shell_integration::Features {
            cwd: true,
            title: true
        }
    );
    let (config, warnings) = load(
        "[shell]\nintegration = \"none\"\nintegration_cwd = false\nintegration_title = false\n",
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(!config.shell.integration);
    assert_eq!(
        config.shell.integration_features,
        crate::shell_integration::Features {
            cwd: false,
            title: false
        }
    );
    let (config, warnings) = load("shell.integration = \"yes\"\nshell.integration_cwd = 1\n");
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(warnings[0].contains("`shell.integration` must be \"auto\" or \"none\""));
    assert!(config.shell.integration);
}

#[test]
fn clipboard_policy() {
    use crate::{ClipboardPolicy, ClipboardRead};
    let (config, _) = load("");
    let ask = ClipboardPolicy {
        read: ClipboardRead::Ask,
        write: true,
    };
    assert_eq!(config.clipboard, ask);
    assert_eq!(config.terminal_options(80, 24).clipboard, ask);
    let (config, warnings) = load("[clipboard]\nread = \"deny\"\nwrite = \"deny\"\n");
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(
        config.clipboard,
        ClipboardPolicy {
            read: ClipboardRead::Deny,
            write: false
        }
    );
    let (config, _) = load("clipboard.read = \"allow\"");
    assert_eq!(config.clipboard.read, ClipboardRead::Allow);
    let (config, warnings) =
        load("clipboard.read = \"yes\"\nclipboard.write = true\nclipboard.x = 1\n");
    assert_eq!(warnings.len(), 3, "{warnings:?}");
    assert_eq!(config.clipboard, ask);
}

#[test]
fn security_policy() {
    use crate::SecurityPolicy;
    let (config, _) = load("");
    let safe = SecurityPolicy {
        allow_title_report: false,
        allow_udk: false,
        allow_font_change: true,
        allow_log_file: false,
    };
    assert_eq!(config.security, safe);
    let (config, warnings) = load(
        "[security]\nallow_title_report = true\nallow_udk = true\nallow_font_change = false\nallow_log_file = true\n",
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    let open = SecurityPolicy {
        allow_title_report: true,
        allow_udk: true,
        allow_font_change: false,
        allow_log_file: true,
    };
    assert_eq!(config.terminal_options(80, 24).security, open);
    let (config, _) = load("[terminal]\nutf8 = false\n");
    assert!(!config.terminal.utf8 && !config.terminal_options(80, 24).utf8);
    assert!(load("").0.terminal.utf8);
    let (config, warnings) = load("security.allow_udk = \"yes\"\nsecurity.x = 1\n");
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert_eq!(config.security, safe);
}

#[test]
fn old_theme_names_keep_their_old_colors() {
    let termy = Theme::named("termy").unwrap();
    assert_eq!(
        (termy.background, termy.foreground),
        (hex(0x0b1020), hex(0xe7ebf5))
    );
    assert_eq!(termy.palette[1], hex(0xf1b8c5));
    assert_eq!(Theme::named("Termy Light"), Theme::named("termylight"));
    assert_eq!(
        Theme::named("termy-light").unwrap().background,
        hex(0xfafaf9)
    );
    // Ids both sets have keep the old colors: the old Tokyo Night's bright red.
    assert_eq!(
        Theme::named("tokyo-night").unwrap().palette[9],
        hex(0xf7768e)
    );
    assert_eq!(Theme::named("one_dark").unwrap().background, hex(0x1e2227));
    // The collection, in any spelling.
    let dracula = Theme::named("Dracula").unwrap();
    assert_eq!(dracula.background, hex(0x282a36));
    assert!(Theme::named("Dracula+").is_some());
    assert_eq!(
        Theme::named("12-bit_Rainbow"),
        Theme::named("12-bit rainbow")
    );
    // Ids only the rewrite added keep its colors.
    let solarized_light = THEMES
        .iter()
        .find(|(n, _)| *n == "solarized-light")
        .unwrap()
        .1;
    assert_eq!(Theme::named("solarized-light"), Some(solarized_light));
    let names: Vec<_> = super::theme_names().collect();
    assert_eq!(
        &names[..2],
        [("termy", "Termy"), ("termy-light", "Termy Light")]
    );
    assert!(names.len() > 820, "{}", names.len());
    assert_eq!(
        names.iter().filter(|(id, _)| *id == "tokyo-night").count(),
        1
    );
    for (id, _) in &names {
        assert!(Theme::named(id).is_some(), "{id}");
    }
}

#[test]
fn shell_decide_follows_the_system_with_termys_themes() {
    let (config, warnings) = load("[theme]\nname = \"shell-decide\"\n");
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(Some(config.theme), Theme::named("termy"));
    assert_eq!(config.light_theme, Theme::named("termy-light"));
}

#[test]
fn old_color_keys_override_palette_slots() {
    let (config, warnings) = load(
        "[theme]\nname = \"termy\"\nfg = \"#010101\"\nbg = \"#020202\"\nred = \"#030303\"\nbright_white = \"#040404\"\nbrightblue = \"#050505\"\ncolor8 = \"#060606\"\n",
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    let t = config.theme;
    assert_eq!((t.foreground, t.background), (hex(0x010101), hex(0x020202)));
    assert_eq!(t.palette[1], hex(0x030303));
    assert_eq!(t.palette[15], hex(0x040404));
    assert_eq!(t.palette[12], hex(0x050505));
    assert_eq!(t.palette[8], hex(0x060606));
    let (_, warnings) = load(
        "[theme]\ncolor16 = \"#000000\"\ncolor01 = \"#000000\"\npurple = \"#000000\"\nred = \"red\"\n",
    );
    assert_eq!(warnings.len(), 4, "{warnings:?}");
}

#[test]
fn every_carried_over_key_reads() {
    let (c, warnings) = load(
        r#"
[general]
warn_on_quit = true
warn_on_quit_with_running_process = false
show_debug_overlay = true
auto_update = false
simple_mode = true

[font]
ui_family = "Inter"

[window]
width = 1000
height = 600.5
opacity_cells = true
blur = true
chrome_contrast = true
show_termy_in_titlebar = false
progress_indicator = false
scrollbar_visibility = "always"
scrollbar_style = "muted_theme"

[scrollback]
inactive_tab_lines = 99

[selection]
copy_on_select = true
copy_on_select_toast = false

[mouse]
scroll_multiplier = 0.5

[terminal]
bidi = "off"

[links]
detect_urls = false
detect_paths = false
open_modifier = "Alt"
file_opener = "editor"
editor = "code -g {path}:{line}:{col}"

[shell]
working_dir = "~/src"
working_dir_fallback = "process"
windows_shell = "pwsh"
term = "xterm-ghostty"
colorterm = "24bit"
term_program = "termy"

[tabs]
tab_title_priority = ["explicit", "fallback", "explicit"]
tab_title_mode = "static"
tab_title_fallback = "T"
tab_title_explicit_prefix = "x:"
tab_title_shell_integration = false
tab_title_prompt_format = "{cwd} $"
tab_title_command_format = "> {command}"
tab_close_visibility = "active_hover"
tab_width_mode = "active_grow_sticky"
tab_bar_position = "right"
tab_style = "custom"
tab_switch_modifier_hints = false
sidebar_enabled = true
sidebar_width = 300
"#,
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(
        c.general,
        GeneralConfig {
            warn_on_quit: true,
            warn_on_quit_with_running_process: false,
            show_debug_overlay: true,
            auto_update: AutoUpdate::Off,
            restore_workspace: false,
        }
    );
    assert_eq!(c.font.ui_family, "Inter");
    let w = &c.window;
    assert_eq!((w.width, w.height), (1000.0, 600.5));
    assert!(w.opacity_cells && w.blur && w.chrome_contrast);
    assert!(!w.show_termy_in_titlebar && !w.progress_indicator);
    assert_eq!(w.scrollbar_visibility, ScrollbarVisibility::Always);
    assert_eq!(w.scrollbar_style, ScrollbarStyle::MutedTheme);
    assert_eq!(c.scrollback.inactive_tab_lines, Some(99));
    assert!(c.selection.copy_on_select && !c.selection.copy_on_select_toast);
    assert_eq!(c.mouse.scroll_multiplier, 0.5);
    assert!(!c.terminal.bidi && !c.terminal_options(80, 24).bidi);
    assert_eq!(
        c.links,
        LinksConfig {
            detect_urls: false,
            detect_paths: false,
            open_modifier: OpenModifier::Alt,
            file_opener: FileOpener::Editor,
            editor: "code -g {path}:{line}:{col}".into(),
        }
    );
    let s = &c.shell;
    assert_eq!(s.working_dir.as_deref(), Some("~/src"));
    assert_eq!(s.working_dir_fallback, WorkingDirFallback::Process);
    assert_eq!(s.windows_shell, WindowsShell::PowerShellCore);
    assert_eq!(s.windows_shell.program(), Some("pwsh.exe"));
    assert_eq!(
        (s.term.as_str(), s.colorterm.as_deref()),
        ("xterm-ghostty", Some("24bit"))
    );
    assert_eq!(s.term_program, TermProgram::Termy);
    let t = &c.tabs;
    assert_eq!(
        t.tab_title_priority,
        [TabTitleSource::Explicit, TabTitleSource::Fallback]
    );
    assert_eq!(
        t.title_sources(),
        [TabTitleSource::Explicit, TabTitleSource::Fallback]
    );
    assert_eq!(t.tab_title_mode, TabTitleMode::Static);
    assert_eq!(
        (
            t.tab_title_fallback.as_str(),
            t.tab_title_explicit_prefix.as_str()
        ),
        ("T", "x:")
    );
    assert!(!t.tab_title_shell_integration && !t.tab_switch_modifier_hints && t.sidebar_enabled);
    assert_eq!(t.tab_title_prompt_format, "{cwd} $");
    assert_eq!(t.tab_title_command_format, "> {command}");
    assert_eq!(t.tab_close_visibility, TabCloseVisibility::ActiveHover);
    assert_eq!(t.tab_width_mode, TabWidthMode::ActiveGrowSticky);
    assert_eq!(t.tab_bar_position, TabBarPosition::Right);
    assert_eq!(t.tab_style, TabStyle::Custom);
    assert_eq!(t.sidebar_width, 300.0);

    let (c, _) = load("scrollback.inactive_tab_lines = \"none\"\nshell.colorterm = \"none\"\n");
    assert_eq!(c.scrollback.inactive_tab_lines, None);
    assert_eq!(c.shell.colorterm, None);
    let (c, _) = load("tabs.tab_title_mode = \"shell\"");
    assert_eq!(
        c.tabs.title_sources(),
        [
            TabTitleSource::Manual,
            TabTitleSource::Shell,
            TabTitleSource::Fallback
        ]
    );
}

#[test]
fn carried_over_keys_warn_on_bad_values_and_unsupported_features() {
    let cases: &[(&str, &str)] = &[
        (
            "window.scrollbar_style = \"loud\"",
            "`window.scrollbar_style` must be \"neutral\", \"muted_theme\" or \"theme\", got \"loud\"",
        ),
        (
            "tabs.tab_style = 3",
            "`tabs.tab_style` must be \"native\" or \"custom\", got 3",
        ),
        (
            "tabs.tab_title_priority = [\"nope\"]",
            "`tabs.tab_title_priority` must be \"manual\", \"explicit\", \"shell\" or \"fallback\"",
        ),
        (
            "tabs.sidebar_width = 50",
            "`tabs.sidebar_width` must be a number from 120 to 420",
        ),
        (
            "mouse.scroll_multiplier = 0",
            "`mouse.scroll_multiplier` must be a number from 0.1 to 1000",
        ),
        (
            "links.open_modifier = \"hyper\"",
            "`links.open_modifier` must be \"cmd\", \"ctrl\" or \"alt\", got \"hyper\"",
        ),
        (
            "links.file_opener = \"vim\"",
            "`links.file_opener` must be \"default\" or \"editor\", got \"vim\"",
        ),
        ("links.editor = 1", "`links.editor` must be a string, got 1"),
        (
            "terminal.bidi = \"rtl\"",
            "`terminal.bidi` must be \"implicit\" or \"off\", got \"rtl\"",
        ),
        (
            "window.width = 10",
            "`window.width` must be a number from 100 to 20000",
        ),
        (
            "shell.term = \"\"",
            "`shell.term` must be a non-empty string",
        ),
        (
            "shell.windows_shell = \"zsh\"",
            "`shell.windows_shell` must be \"auto\", \"cmd\", \"powershell\", \"pwsh\" or \"git_bash\"",
        ),
        (
            "general.tmux_enabled = true",
            "`general.tmux_enabled` is not supported yet; ignored",
        ),
        (
            "general.app_icon = \"default\"",
            "`general.app_icon` is not supported yet; ignored",
        ),
        ("general.simple_mode = false", "only `true` is supported"),
        (
            "[tasks.build]\ncommand = \"make\"",
            "`[tasks]` is not supported yet; ignored",
        ),
        ("general.whatever = 1", "unknown key `general.whatever`"),
    ];
    for (src, want) in cases {
        let (config, warnings) = load(src);
        assert_eq!(warnings.len(), 1, "{src}: {warnings:?}");
        assert!(
            warnings[0].contains(want),
            "{src}: {:?} lacks {want:?}",
            warnings[0]
        );
        assert_eq!(config.tabs, TabsConfig::default(), "{src}");
    }
    for (section, key) in NOT_SUPPORTED {
        let (_, warnings) = load(&format!("{section}.{key} = 1"));
        assert_eq!(warnings.len(), 1, "{section}.{key}");
    }
}

#[test]
fn keybindings_clear_removes_the_defaults() {
    let (c, warnings) = load("[keybindings]\nclear = true\n\"ctrl+shift+x\" = \"copy\"\n");
    assert!(warnings.is_empty(), "{warnings:?}");
    let x = Chord::parse("ctrl+shift+x").unwrap();
    let bound: Vec<_> = c.keybindings.iter().copied().collect();
    assert_eq!(bound, [(x, Action::Copy)]);
}

#[test]
fn images_memory_limit_is_in_mib() {
    let (config, warnings) = load("[images]\nmemory_limit = 64\n");
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(config.terminal_options(80, 24).image_memory_limit, 64 << 20);
    assert_eq!(
        Config::default().images.memory_limit,
        crate::DEFAULT_IMAGE_MEMORY
    );
    let (config, warnings) = load("[images]\nmemory_limit = -1\nsize = 3\n");
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert_eq!(config.images.memory_limit, crate::DEFAULT_IMAGE_MEMORY);
}
