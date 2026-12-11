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
    assert_eq!(config.theme.background, hex(0x1a1b26));
}

#[test]
fn reads_every_field() {
    let (config, warnings) = load(
        r##"
[font]
family = "Iosevka Term"
size = 13.5
line_height = 1

[window]
padding = { x = 4, y = 0 }
opacity = 0.9

[cursor]
style = "bar"
blink = false

[keyboard]
option_as_alt = "left"

[scrollback]
lines = 5000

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
            line_height: 1.0
        }
    );
    assert_eq!(
        config.window,
        WindowConfig {
            padding: Padding { x: 4, y: 0 },
            opacity: 0.9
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
fn padding_accepts_a_table_section_and_dotted_keys() {
    let (config, warnings) = load("[window.padding]\nx = 1\ny = 2\n");
    assert!(warnings.is_empty());
    assert_eq!(config.window.padding, Padding { x: 1, y: 2 });
    let (config, _) = load("window.padding.x = 7\nfont.size = 20");
    assert_eq!(config.window.padding, Padding { x: 7, y: 10 });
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
fn example_config_matches_defaults() {
    let (config, warnings) = load(include_str!("../../../../config.example.toml"));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(config, Config::default());
}
