//! User configuration, loaded from a TOML file. Unknown keys and invalid values produce
//! warnings and keep their defaults; only syntax errors fail a parse.

mod keybindings;
mod themes;
mod toml;
mod watch;

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use toml::{Item, Table, Value};

use crate::{CursorShape, Palette, Rgb, TerminalOptions};
pub use keybindings::{ACTIONS, Action, Chord, ChordKey, ChordMods, Keybindings};
pub use themes::THEMES;
pub use toml::{ParseError, Pos};
pub use watch::{Watch, watch};

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub font: FontConfig,
    pub window: WindowConfig,
    pub cursor: CursorConfig,
    pub keyboard: KeyboardConfig,
    pub scrollback: ScrollbackConfig,
    pub selection: SelectionConfig,
    pub shell: ShellConfig,
    /// The theme, or the dark one when `[theme] name` gives a light and a dark theme.
    pub theme: Theme,
    /// The theme for a light system appearance, when `[theme] name` gives one.
    pub light_theme: Option<Theme>,
    pub keybindings: Keybindings,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FontConfig {
    pub family: String,
    /// Points, 1–200.
    pub size: f32,
    /// Multiple of the font's natural line height, 0.5–3.
    pub line_height: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowConfig {
    pub padding: Padding,
    /// 0 (transparent) – 1 (opaque).
    pub opacity: f32,
}

/// Space between the window edge and the cell grid, in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Padding {
    pub x: u16,
    pub y: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CursorConfig {
    pub shape: CursorShape,
    pub blink: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyboardConfig {
    pub option_as_alt: OptionAsAlt,
}

/// macOS: which Option keys act as Alt (Meta) instead of typing the characters the layout
/// gives them. Other platforms ignore it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OptionAsAlt {
    #[default]
    None,
    Left,
    Right,
    Both,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScrollbackConfig {
    /// Lines kept above the screen, at most [`MAX_SCROLLBACK`].
    pub lines: usize,
}

pub const MAX_SCROLLBACK: usize = 100_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectionConfig {
    /// Characters besides whitespace that end a word for double-click selection
    /// ([`crate::Terminal::set_word_separators`]).
    pub word_separators: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShellConfig {
    /// `None` runs the user's login shell.
    pub program: Option<String>,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Theme {
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
    pub selection: Rgb,
    /// ANSI colors 0–15.
    pub palette: [Rgb; 16],
}

const fn hex(rgb: u32) -> Rgb {
    Rgb::new((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

/// Parses `#rrggbb`.
fn parse_color(s: &str) -> Option<Rgb> {
    let digits = s
        .strip_prefix('#')
        .filter(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()))?;
    u32::from_str_radix(digits, 16).ok().map(hex)
}

impl Default for Config {
    fn default() -> Self {
        Config {
            font: FontConfig {
                family: "JetBrains Mono".into(),
                size: 14.0,
                line_height: 1.2,
            },
            window: WindowConfig {
                padding: Padding { x: 12, y: 10 },
                opacity: 1.0,
            },
            cursor: CursorConfig {
                shape: CursorShape::Block,
                blink: true,
            },
            keyboard: KeyboardConfig::default(),
            scrollback: ScrollbackConfig { lines: 10_000 },
            selection: SelectionConfig {
                word_separators: crate::DEFAULT_WORD_SEPARATORS.to_owned(),
            },
            shell: ShellConfig::default(),
            theme: Theme::default(),
            light_theme: None,
            keybindings: Keybindings::default(),
        }
    }
}

impl Theme {
    /// The terminal's colors under this theme.
    pub fn terminal_palette(&self) -> Palette {
        let mut palette = Palette {
            foreground: self.foreground,
            background: self.background,
            cursor: Some(self.cursor),
            ..Palette::default()
        };
        palette.colors[..16].copy_from_slice(&self.palette);
        palette
    }
}

/// Tokyo Night, the first of [`THEMES`].
impl Default for Theme {
    fn default() -> Self {
        THEMES[0].1
    }
}

/// A problem that did not stop the config from loading. `pos` is `None` for file-level issues.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigWarning {
    pub pos: Option<Pos>,
    pub message: String,
}

impl fmt::Display for ConfigWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.pos {
            Some(pos) => write!(f, "{pos}: {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

#[derive(Debug)]
pub enum ConfigError {
    Io(io::Error),
    Parse(ParseError),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::Io(e) => write!(f, "cannot read config: {e}"),
            ConfigError::Parse(e) => write!(f, "invalid config at {e}"),
        }
    }
}

impl std::error::Error for ConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ConfigError::Io(e) => Some(e),
            ConfigError::Parse(e) => Some(e),
        }
    }
}

impl Config {
    /// Terminal settings (scrollback, cursor, colors) for a `cols` x `rows` grid.
    pub fn terminal_options(&self, cols: u16, rows: u16) -> TerminalOptions {
        let palette = self.theme.terminal_palette();
        TerminalOptions {
            cols,
            rows,
            scrollback_lines: self.scrollback.lines,
            cursor_shape: self.cursor.shape,
            cursor_blink: self.cursor.blink,
            palette,
            word_separators: self.selection.word_separators.clone(),
        }
    }

    /// Loads [`Config::default_path`]. A missing file gives the defaults; an unreadable or
    /// invalid one gives the defaults plus a warning.
    pub fn load() -> (Config, Vec<ConfigWarning>) {
        let Some(path) = Config::default_path() else {
            return (Config::default(), Vec::new());
        };
        match Config::from_path(&path) {
            Ok(loaded) => loaded,
            Err(ConfigError::Io(e)) if e.kind() == io::ErrorKind::NotFound => {
                (Config::default(), Vec::new())
            }
            Err(e) => {
                let message = format!("{}: {e}; using defaults", path.display());
                (
                    Config::default(),
                    vec![ConfigWarning { pos: None, message }],
                )
            }
        }
    }

    pub fn from_path(path: &Path) -> Result<(Config, Vec<ConfigWarning>), ConfigError> {
        let src = std::fs::read_to_string(path).map_err(ConfigError::Io)?;
        Config::from_toml_str(&src)
    }

    pub fn from_toml_str(src: &str) -> Result<(Config, Vec<ConfigWarning>), ConfigError> {
        let root = toml::parse(src).map_err(ConfigError::Parse)?;
        let mut reader = Reader {
            config: Config::default(),
            warnings: Vec::new(),
        };
        reader.root(&root);
        Ok((reader.config, reader.warnings))
    }

    /// `$XDG_CONFIG_HOME/termy/config.toml`, else `~/.config/termy/config.toml`. On macOS,
    /// `~/Library/Application Support/termy/config.toml` is used when only it exists.
    pub fn default_path() -> Option<PathBuf> {
        let env = |name| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        };
        let home = env("HOME");
        let xdg = env("XDG_CONFIG_HOME").or_else(|| home.as_ref().map(|h| h.join(".config")));
        let primary = xdg.map(|dir| dir.join("termy/config.toml"));
        if cfg!(target_os = "macos") && !primary.as_ref().is_some_and(|p| p.exists()) {
            let mac = home.map(|h| h.join("Library/Application Support/termy/config.toml"));
            if let Some(mac) = mac.filter(|p| p.exists()) {
                return Some(mac);
            }
        }
        primary
    }
}

struct Reader {
    config: Config,
    warnings: Vec<ConfigWarning>,
}

impl Reader {
    fn warn(&mut self, pos: Pos, message: String) {
        self.warnings.push(ConfigWarning {
            pos: Some(pos),
            message,
        });
    }

    fn root(&mut self, root: &Table) {
        type Section = fn(&mut Reader, &str, &str, &Item) -> bool;
        for (key, key_pos, item) in &root.entries {
            let section: Section = match key.as_str() {
                "font" => Reader::font,
                "window" => Reader::window,
                "cursor" => Reader::cursor,
                "keyboard" => Reader::keyboard,
                "scrollback" => Reader::scrollback,
                "selection" => Reader::selection,
                "shell" => Reader::shell,
                "theme" => {
                    if let Some(table) = self.table(key, item) {
                        self.theme_table(table);
                    }
                    continue;
                }
                "keybindings" => Reader::keybindings,
                _ => {
                    self.warn(*key_pos, format!("unknown section `{key}`"));
                    continue;
                }
            };
            let Some(table) = self.table(key, item) else {
                continue;
            };
            for (field, field_pos, value) in &table.entries {
                if !section(self, field, &format!("{key}.{field}"), value) {
                    self.warn(*field_pos, format!("unknown key `{key}.{field}`"));
                }
            }
        }
    }

    fn font(&mut self, field: &str, path: &str, v: &Item) -> bool {
        let font = &mut self.config.font;
        match field {
            "family" => set(
                &mut font.family,
                non_empty_string(path, v),
                &mut self.warnings,
            ),
            "size" => set(
                &mut font.size,
                float(path, v, 1.0, 200.0),
                &mut self.warnings,
            ),
            "line_height" => set(
                &mut font.line_height,
                float(path, v, 0.5, 3.0),
                &mut self.warnings,
            ),
            _ => return false,
        }
        true
    }

    fn window(&mut self, field: &str, path: &str, v: &Item) -> bool {
        match field {
            "padding" => {
                let Some(table) = self.table(path, v) else {
                    return true;
                };
                for (axis, pos, value) in &table.entries {
                    let path = format!("{path}.{axis}");
                    let padding = &mut self.config.window.padding;
                    let target = match axis.as_str() {
                        "x" => &mut padding.x,
                        "y" => &mut padding.y,
                        _ => {
                            self.warn(*pos, format!("unknown key `{path}`"));
                            continue;
                        }
                    };
                    set(
                        target,
                        int(&path, value, 0, 1000).map(|n| n as u16),
                        &mut self.warnings,
                    );
                }
            }
            "opacity" => set(
                &mut self.config.window.opacity,
                float(path, v, 0.0, 1.0),
                &mut self.warnings,
            ),
            _ => return false,
        }
        true
    }

    fn cursor(&mut self, field: &str, path: &str, v: &Item) -> bool {
        let cursor = &mut self.config.cursor;
        match field {
            "style" => {
                let style = string(path, v).and_then(|s| match s {
                    "block" => Ok(CursorShape::Block),
                    "bar" => Ok(CursorShape::Bar),
                    "underline" => Ok(CursorShape::Underline),
                    _ => Err(invalid(path, v, "\"block\", \"bar\" or \"underline\"")),
                });
                set(&mut cursor.shape, style, &mut self.warnings);
            }
            "blink" => set(&mut cursor.blink, boolean(path, v), &mut self.warnings),
            _ => return false,
        }
        true
    }

    fn keyboard(&mut self, field: &str, path: &str, v: &Item) -> bool {
        if field != "option_as_alt" {
            return false;
        }
        let mode = string(path, v).and_then(|s| match s {
            "none" => Ok(OptionAsAlt::None),
            "left" => Ok(OptionAsAlt::Left),
            "right" => Ok(OptionAsAlt::Right),
            "both" => Ok(OptionAsAlt::Both),
            _ => Err(invalid(
                path,
                v,
                "\"none\", \"left\", \"right\" or \"both\"",
            )),
        });
        set(
            &mut self.config.keyboard.option_as_alt,
            mode,
            &mut self.warnings,
        );
        true
    }

    fn scrollback(&mut self, field: &str, path: &str, v: &Item) -> bool {
        if field != "lines" {
            return false;
        }
        let lines = int(path, v, 0, MAX_SCROLLBACK as i64).map(|n| n as usize);
        set(&mut self.config.scrollback.lines, lines, &mut self.warnings);
        true
    }

    fn selection(&mut self, field: &str, path: &str, v: &Item) -> bool {
        if field != "word_separators" {
            return false;
        }
        let separators = string(path, v).map(str::to_owned);
        set(
            &mut self.config.selection.word_separators,
            separators,
            &mut self.warnings,
        );
        true
    }

    fn shell(&mut self, field: &str, path: &str, v: &Item) -> bool {
        match field {
            "program" => {
                let program = non_empty_string(path, v).map(Some);
                set(&mut self.config.shell.program, program, &mut self.warnings);
            }
            "args" => {
                let args = array(path, v).and_then(|items| {
                    items
                        .iter()
                        .map(|item| string(path, item).map(str::to_owned))
                        .collect::<Result<Vec<_>, _>>()
                });
                set(&mut self.config.shell.args, args, &mut self.warnings);
            }
            "env" => {
                let Some(table) = self.table(path, v) else {
                    return true;
                };
                let mut env = Vec::new();
                for (name, _, value) in &table.entries {
                    match string(&format!("{path}.{name}"), value) {
                        Ok(value) => env.push((name.clone(), value.to_owned())),
                        Err(w) => self.warnings.push(w),
                    }
                }
                self.config.shell.env = env;
            }
            _ => return false,
        }
        true
    }

    /// `[theme]`: `name` first, whatever its place, then the colors it overrides.
    fn theme_table(&mut self, table: &Table) {
        if let Some(name) = table.get("name") {
            self.theme_name(name);
        }
        for (field, field_pos, value) in &table.entries {
            if field != "name" && !self.theme(field, &format!("theme.{field}"), value) {
                self.warn(*field_pos, format!("unknown key `theme.{field}`"));
            }
        }
    }

    /// `name = "nord"`, or `name = { light = "...", dark = "..." }` to follow the system.
    fn theme_name(&mut self, v: &Item) {
        let named = |path: &str, item: &Item| {
            string(path, item).and_then(|name| {
                Theme::named(name).ok_or_else(|| {
                    let names: Vec<_> = THEMES.iter().map(|(n, _)| format!("\"{n}\"")).collect();
                    invalid(path, item, &format!("one of {}", names.join(", ")))
                })
            })
        };
        if let Value::Table(pair) = &v.value {
            let (mut light, mut dark) = (None, None);
            for (key, pos, item) in &pair.entries {
                let path = format!("theme.name.{key}");
                let slot = match key.as_str() {
                    "light" => &mut light,
                    "dark" => &mut dark,
                    _ => {
                        self.warn(*pos, format!("unknown key `{path}`"));
                        continue;
                    }
                };
                match named(&path, item) {
                    Ok(theme) => *slot = Some(theme),
                    Err(w) => self.warnings.push(w),
                }
            }
            self.config.theme = dark.unwrap_or_default();
            self.config.light_theme = light;
            return;
        }
        set(
            &mut self.config.theme,
            named("theme.name", v),
            &mut self.warnings,
        );
    }

    /// One color override, applied to the light and the dark theme alike.
    fn theme(&mut self, field: &str, path: &str, v: &Item) -> bool {
        let config = &mut self.config;
        let themes = std::iter::once(&mut config.theme).chain(config.light_theme.as_mut());
        let slot: fn(&mut Theme) -> &mut Rgb = match field {
            "foreground" => |t| &mut t.foreground,
            "background" => |t| &mut t.background,
            "cursor" => |t| &mut t.cursor,
            "selection" => |t| &mut t.selection,
            "palette" => {
                let items = match array(path, v) {
                    Ok(items) if items.len() == 16 => items,
                    Ok(items) => {
                        let message = format!(
                            "`{path}` must have 16 colors, got {}; using defaults",
                            items.len()
                        );
                        self.warn(v.pos, message);
                        return true;
                    }
                    Err(w) => {
                        self.warnings.push(w);
                        return true;
                    }
                };
                let colors: Vec<_> = items.iter().map(|item| color(path, item)).collect();
                for theme in themes {
                    for (slot, c) in theme.palette.iter_mut().zip(&colors) {
                        if let Ok(c) = c {
                            *slot = *c;
                        }
                    }
                }
                self.warnings
                    .extend(colors.into_iter().filter_map(Result::err));
                return true;
            }
            _ => return false,
        };
        match color(path, v) {
            Ok(c) => themes.for_each(|t| *slot(t) = c),
            Err(w) => self.warnings.push(w),
        }
        true
    }

    /// `"chord" = "action"`, or `"none"` to unbind the chord.
    fn keybindings(&mut self, field: &str, path: &str, v: &Item) -> bool {
        let Some(chord) = Chord::parse(field) else {
            let message = format!(
                "`{path}`: not a key chord; write modifiers (ctrl, shift, alt, super) and a key joined by `+`, e.g. \"ctrl+shift+c\""
            );
            self.warn(v.pos, message);
            return true;
        };
        let action = string(path, v).and_then(|name| match name {
            "none" => Ok(None),
            _ => Action::from_name(name).map(Some).ok_or_else(|| {
                let names: Vec<_> = ACTIONS.iter().map(|(n, _)| format!("\"{n}\"")).collect();
                invalid(path, v, &format!("\"none\" or one of {}", names.join(", ")))
            }),
        });
        match action {
            Ok(action) => self.config.keybindings.bind(chord, action),
            Err(w) => self.warnings.push(w),
        }
        true
    }

    /// `item` as a table, or a warning.
    fn table<'t>(&mut self, path: &str, item: &'t Item) -> Option<&'t Table> {
        match &item.value {
            Value::Table(t) => Some(t),
            _ => {
                self.warnings.push(invalid(path, item, "a table"));
                None
            }
        }
    }
}

fn set<T>(target: &mut T, value: Result<T, ConfigWarning>, warnings: &mut Vec<ConfigWarning>) {
    match value {
        Ok(value) => *target = value,
        Err(w) => warnings.push(w),
    }
}

fn invalid(path: &str, item: &Item, expected: &str) -> ConfigWarning {
    let got = match &item.value {
        Value::String(s) => format!("\"{s}\""),
        Value::Integer(n) => n.to_string(),
        Value::Float(f) => f.to_string(),
        other => other.type_name().to_owned(),
    };
    let message = format!("`{path}` must be {expected}, got {got}; using default");
    ConfigWarning {
        pos: Some(item.pos),
        message,
    }
}

fn string<'v>(path: &str, item: &'v Item) -> Result<&'v str, ConfigWarning> {
    match &item.value {
        Value::String(s) => Ok(s),
        _ => Err(invalid(path, item, "a string")),
    }
}

fn non_empty_string(path: &str, item: &Item) -> Result<String, ConfigWarning> {
    match string(path, item)? {
        "" => Err(invalid(path, item, "a non-empty string")),
        s => Ok(s.to_owned()),
    }
}

fn boolean(path: &str, item: &Item) -> Result<bool, ConfigWarning> {
    match item.value {
        Value::Boolean(b) => Ok(b),
        _ => Err(invalid(path, item, "true or false")),
    }
}

fn int(path: &str, item: &Item, min: i64, max: i64) -> Result<i64, ConfigWarning> {
    match item.value {
        Value::Integer(n) if (min..=max).contains(&n) => Ok(n),
        _ => Err(invalid(
            path,
            item,
            &format!("an integer from {min} to {max}"),
        )),
    }
}

/// A number in `min..=max`; integers are accepted.
fn float(path: &str, item: &Item, min: f32, max: f32) -> Result<f32, ConfigWarning> {
    let n = match item.value {
        Value::Float(f) => f as f32,
        Value::Integer(n) => n as f32,
        _ => f32::NAN,
    };
    if (min..=max).contains(&n) {
        Ok(n)
    } else {
        Err(invalid(
            path,
            item,
            &format!("a number from {min} to {max}"),
        ))
    }
}

fn array<'v>(path: &str, item: &'v Item) -> Result<&'v [Item], ConfigWarning> {
    match &item.value {
        Value::Array(items) => Ok(items),
        _ => Err(invalid(path, item, "an array")),
    }
}

fn color(path: &str, item: &Item) -> Result<Rgb, ConfigWarning> {
    string(path, item)
        .ok()
        .and_then(parse_color)
        .ok_or_else(|| invalid(path, item, "a \"#rrggbb\" color"))
}

#[cfg(test)]
mod tests;
