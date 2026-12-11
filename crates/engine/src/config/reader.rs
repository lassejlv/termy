//! Reading a parsed TOML file into a [`Config`]: every known key is checked and
//! applied, and anything unknown or invalid becomes a [`ConfigWarning`].

use super::toml::{Item, Table, Value};
use super::{
    ACTIONS, Action, Chord, Config, ConfigWarning, MAX_SCROLLBACK, OptionAsAlt, Pos, TabBar, Theme,
    parse_color,
};
use crate::{CursorShape, Rgb};

/// The config `root` describes, on top of the defaults, and what was wrong with it.
pub(super) fn read(root: &Table) -> (Config, Vec<ConfigWarning>) {
    let mut reader = Reader {
        config: Config::default(),
        warnings: Vec::new(),
    };
    reader.root(root);
    (reader.config, reader.warnings)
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
                "clipboard" => Reader::clipboard,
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
            "builtin_symbols" => set(
                &mut font.builtin_symbols,
                boolean(path, v),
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
            "translucent" => set(
                &mut self.config.window.translucent,
                boolean(path, v),
                &mut self.warnings,
            ),
            "tab_bar" => {
                let bar = string(path, v).and_then(|s| match s {
                    "auto" => Ok(TabBar::Auto),
                    "always" => Ok(TabBar::Always),
                    "never" => Ok(TabBar::Never),
                    _ => Err(invalid(path, v, "\"auto\", \"always\" or \"never\"")),
                });
                set(&mut self.config.window.tab_bar, bar, &mut self.warnings)
            }
            "inactive_pane_dim" => set(
                &mut self.config.window.inactive_pane_dim,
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

    fn clipboard(&mut self, field: &str, path: &str, v: &Item) -> bool {
        let clipboard = &mut self.config.clipboard;
        match field {
            "read" => {
                let read = string(path, v).and_then(|s| match s {
                    "ask" => Ok(crate::ClipboardRead::Ask),
                    "allow" => Ok(crate::ClipboardRead::Allow),
                    "deny" => Ok(crate::ClipboardRead::Deny),
                    _ => Err(invalid(path, v, "\"ask\", \"allow\" or \"deny\"")),
                });
                set(&mut clipboard.read, read, &mut self.warnings);
            }
            "write" => {
                let write = string(path, v).and_then(|s| match s {
                    "allow" => Ok(true),
                    "deny" => Ok(false),
                    _ => Err(invalid(path, v, "\"allow\" or \"deny\"")),
                });
                set(&mut clipboard.write, write, &mut self.warnings);
            }
            _ => return false,
        }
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
            "integration" => {
                let mode = string(path, v).and_then(|s| match s {
                    "auto" => Ok(true),
                    "none" => Ok(false),
                    _ => Err(invalid(path, v, "\"auto\" or \"none\"")),
                });
                set(&mut self.config.shell.integration, mode, &mut self.warnings);
            }
            "integration_cwd" => {
                let features = &mut self.config.shell.integration_features;
                set(&mut features.cwd, boolean(path, v), &mut self.warnings);
            }
            "integration_title" => {
                let features = &mut self.config.shell.integration_features;
                set(&mut features.title, boolean(path, v), &mut self.warnings);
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
                    invalid(path, item, "a built-in theme (see config.example.toml)")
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
        if string("theme.name", v).is_ok_and(|n| super::themes::normalize(n) == "shell-decide") {
            let (light, dark) = super::themes::shell_decide();
            self.config.theme = dark;
            self.config.light_theme = Some(light);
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
            "foreground" | "fg" => |t| &mut t.foreground,
            "background" | "bg" => |t| &mut t.background,
            "cursor" => |t| &mut t.cursor,
            "selection" => |t| &mut t.selection,
            name if ansi_index(name).is_some() => {
                let i = ansi_index(name).expect("checked");
                let color = color(path, v);
                match color {
                    Ok(color) => themes.for_each(|t| t.palette[i] = color),
                    Err(w) => self.warnings.push(w),
                }
                return true;
            }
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

/// The palette slot a color key names: `black` .. `bright_white`, `color0` .. `color15`, and
/// `brightblack`-style spellings (Termy's old `[colors]` keys).
pub(super) fn ansi_index(key: &str) -> Option<usize> {
    const NAMES: [&str; 8] = [
        "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
    ];
    if let Some(n) = key.strip_prefix("color") {
        return n
            .parse()
            .ok()
            .filter(|&i: &usize| i < 16 && i.to_string() == n);
    }
    let (bright, base) = match key
        .strip_prefix("bright_")
        .or_else(|| key.strip_prefix("bright"))
    {
        Some(base) => (8, base),
        None => (0, key),
    };
    NAMES.iter().position(|n| *n == base).map(|i| i + bright)
}
