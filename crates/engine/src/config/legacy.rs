//! Migration from Termy's previous config: `config.txt` beside `config.toml`, flat
//! `key = value` lines with `[colors]`, repeatable `keybind = trigger=action` and
//! `task.<name>.<field>` keys. [`migrate`] turns one into an equivalent `config.toml`: every old
//! key maps to its new place, keys whose features don't exist yet are kept as comments, and
//! anything it cannot carry over is listed in the file's header.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use super::{PaneFocusEffect, themes};

/// `config.txt` where Termy's previous version kept it: `%APPDATA%\termy` on Windows, else
/// `$XDG_CONFIG_HOME/termy` or `~/.config/termy`.
pub fn legacy_path() -> Option<PathBuf> {
    let var = |name| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if cfg!(windows)
        && let Some(dir) = var("APPDATA").or_else(|| var("USERPROFILE").map(|p| p.join(".config")))
    {
        return Some(dir.join("termy").join("config.txt"));
    }
    let dir = var("XDG_CONFIG_HOME").or_else(|| var("HOME").map(|h| h.join(".config")))?;
    Some(dir.join("termy").join("config.txt"))
}

/// Writes `config.toml` at `new` from the old config at `old`, unless `new` exists. Returns
/// whether it wrote one.
pub fn migrate_file(old: &Path, new: &Path) -> std::io::Result<bool> {
    if new.exists() || !old.is_file() {
        return Ok(false);
    }
    let text = std::fs::read_to_string(old)?;
    let toml = migrate(&text, &old.display().to_string());
    if let Some(dir) = new.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(new, toml)?;
    Ok(true)
}

/// Where a value goes: a section, the new key and how to write the value.
#[derive(Clone, Copy)]
enum Kind {
    Bool,
    Number,
    String,
    /// A string that `none`, `unset`, `default` or `auto` leaves out.
    OptionalString,
    /// A string the old config knew more spellings of: `(old, new)` pairs, the rest as is.
    Enum(&'static [(&'static str, &'static str)]),
}

/// Old keys that map one to one: old key, section, new key, kind, supported.
const SIMPLE: &[(&str, &str, &str, Kind, bool)] = &[
    ("app_icon", "general", "app_icon", Kind::String, false),
    ("auto_update", "general", "auto_update", Kind::Bool, false),
    (
        "multiplexer_enabled",
        "general",
        "multiplexer_enabled",
        Kind::Bool,
        false,
    ),
    ("tmux_enabled", "general", "tmux_enabled", Kind::Bool, false),
    (
        "tmux_persistence",
        "general",
        "tmux_persistence",
        Kind::Bool,
        false,
    ),
    (
        "tmux_exclusive",
        "general",
        "tmux_exclusive",
        Kind::Bool,
        false,
    ),
    (
        "native_tab_persistence",
        "general",
        "native_tab_persistence",
        Kind::Bool,
        false,
    ),
    (
        "native_layout_autosave",
        "general",
        "native_layout_autosave",
        Kind::Bool,
        false,
    ),
    (
        "native_buffer_persistence",
        "general",
        "native_buffer_persistence",
        Kind::Bool,
        false,
    ),
    (
        "onboarding_complete",
        "general",
        "onboarding_complete",
        Kind::Bool,
        false,
    ),
    ("tmux_binary", "general", "tmux_binary", Kind::String, false),
    (
        "tmux_command_prefix",
        "general",
        "tmux_command_prefix",
        Kind::OptionalString,
        false,
    ),
    (
        "tmux_show_active_pane_border",
        "general",
        "tmux_show_active_pane_border",
        Kind::Bool,
        false,
    ),
    (
        "command_palette_show_keybinds",
        "general",
        "command_palette_show_keybinds",
        Kind::Bool,
        false,
    ),
    (
        "inspector_height",
        "general",
        "inspector_height",
        Kind::Number,
        false,
    ),
    (
        "show_debug_overlay",
        "general",
        "show_debug_overlay",
        Kind::Bool,
        true,
    ),
    ("warn_on_quit", "general", "warn_on_quit", Kind::Bool, true),
    (
        "warn_on_quit_with_running_process",
        "general",
        "warn_on_quit_with_running_process",
        Kind::Bool,
        true,
    ),
    ("font_family", "font", "family", Kind::String, true),
    ("ui_font_family", "font", "ui_family", Kind::String, true),
    ("font_size", "font", "size", Kind::Number, true),
    ("line_height", "font", "line_height", Kind::Number, true),
    (
        "chrome_contrast",
        "window",
        "chrome_contrast",
        Kind::Bool,
        true,
    ),
    (
        "show_termy_in_titlebar",
        "window",
        "show_termy_in_titlebar",
        Kind::Bool,
        true,
    ),
    ("window_width", "window", "width", Kind::Number, true),
    ("window_height", "window", "height", Kind::Number, true),
    (
        "background_opacity",
        "window",
        "opacity",
        Kind::Number,
        true,
    ),
    (
        "background_opacity_cells",
        "window",
        "opacity_cells",
        Kind::Bool,
        true,
    ),
    ("background_blur", "window", "blur", Kind::Bool, true),
    (
        "scrollbar_visibility",
        "window",
        "scrollbar_visibility",
        Kind::Enum(&[]),
        true,
    ),
    (
        "scrollbar_style",
        "window",
        "scrollbar_style",
        Kind::Enum(&[]),
        true,
    ),
    (
        "progress_indicator_enabled",
        "window",
        "progress_indicator",
        Kind::Bool,
        true,
    ),
    ("cursor_style", "cursor", "style", Kind::Enum(CURSOR), true),
    ("cursor_blink", "cursor", "blink", Kind::Bool, true),
    (
        "scrollback_history",
        "scrollback",
        "lines",
        Kind::Number,
        true,
    ),
    ("scrollback", "scrollback", "lines", Kind::Number, true),
    (
        "copy_on_select",
        "selection",
        "copy_on_select",
        Kind::Bool,
        true,
    ),
    (
        "copy_on_select_toast",
        "selection",
        "copy_on_select_toast",
        Kind::Bool,
        true,
    ),
    (
        "mouse_scroll_multiplier",
        "mouse",
        "scroll_multiplier",
        Kind::Number,
        true,
    ),
    ("shell", "shell", "program", Kind::OptionalString, true),
    (
        "working_dir",
        "shell",
        "working_dir",
        Kind::OptionalString,
        true,
    ),
    (
        "working_dir_fallback",
        "shell",
        "working_dir_fallback",
        Kind::Enum(&[]),
        true,
    ),
    (
        "default_working_dir",
        "shell",
        "working_dir_fallback",
        Kind::Enum(&[]),
        true,
    ),
    (
        "windows_shell",
        "shell",
        "windows_shell",
        Kind::Enum(&[]),
        true,
    ),
    ("term", "shell", "term", Kind::String, true),
    ("colorterm", "shell", "colorterm", Kind::String, true),
    (
        "term_program",
        "shell",
        "term_program",
        Kind::Enum(&[]),
        true,
    ),
    (
        "clipboard_read",
        "clipboard",
        "read",
        Kind::Enum(&[("true", "allow"), ("false", "deny")]),
        true,
    ),
    (
        "tab_title_mode",
        "tabs",
        "tab_title_mode",
        Kind::Enum(&[]),
        true,
    ),
    (
        "tab_title_fallback",
        "tabs",
        "tab_title_fallback",
        Kind::String,
        true,
    ),
    (
        "tab_title_explicit_prefix",
        "tabs",
        "tab_title_explicit_prefix",
        Kind::String,
        true,
    ),
    (
        "tab_title_shell_integration",
        "tabs",
        "tab_title_shell_integration",
        Kind::Bool,
        true,
    ),
    (
        "tab_title_prompt_format",
        "tabs",
        "tab_title_prompt_format",
        Kind::String,
        true,
    ),
    (
        "tab_title_command_format",
        "tabs",
        "tab_title_command_format",
        Kind::String,
        true,
    ),
    (
        "tab_close_visibility",
        "tabs",
        "tab_close_visibility",
        Kind::Enum(&[]),
        true,
    ),
    (
        "tab_width_mode",
        "tabs",
        "tab_width_mode",
        Kind::Enum(&[]),
        true,
    ),
    (
        "tab_bar_position",
        "tabs",
        "tab_bar_position",
        Kind::Enum(&[]),
        true,
    ),
    ("tab_style", "tabs", "tab_style", Kind::Enum(&[]), true),
    (
        "tab_switch_modifier_hints",
        "tabs",
        "tab_switch_modifier_hints",
        Kind::Bool,
        true,
    ),
    (
        "sidebar_enabled",
        "tabs",
        "sidebar_enabled",
        Kind::Bool,
        true,
    ),
    ("sidebar_width", "tabs", "sidebar_width", Kind::Number, true),
];

const CURSOR: &[(&str, &str)] = &[
    ("line", "bar"),
    ("beam", "bar"),
    ("ibeam", "bar"),
    ("box", "block"),
];

/// Keys the old config ignored itself.
const REMOVED: &[&str] = &[
    "browser_tabs_enabled",
    "notifications_enabled",
    "notification_min_duration",
    "notify_only_unfocused",
];

/// Old action names (dashes or underscores) and the new ones.
const ACTIONS: &[(&str, &str)] = &[
    ("new_tab", "new_tab"),
    ("new_window", "new_window"),
    ("close_tab", "close_tab"),
    ("close_pane_or_tab", "close_pane"),
    ("close_pane", "close_pane"),
    ("move_tab_left", "move_tab_left"),
    ("move_tab_right", "move_tab_right"),
    ("switch_tab_left", "prev_tab"),
    ("switch_tab_right", "next_tab"),
    ("cycle_tabs", "next_tab"),
    ("split_pane_vertical", "split_right"),
    ("split_pane_horizontal", "split_down"),
    ("focus_pane_left", "focus_pane_left"),
    ("focus_pane_right", "focus_pane_right"),
    ("focus_pane_up", "focus_pane_up"),
    ("focus_pane_down", "focus_pane_down"),
    ("focus_pane_next", "focus_pane_next"),
    ("focus_pane_previous", "focus_pane_previous"),
    ("focus_pane_1", "focus_pane_1"),
    ("focus_pane_2", "focus_pane_2"),
    ("focus_pane_3", "focus_pane_3"),
    ("focus_pane_4", "focus_pane_4"),
    ("focus_pane_5", "focus_pane_5"),
    ("focus_pane_6", "focus_pane_6"),
    ("focus_pane_7", "focus_pane_7"),
    ("focus_pane_8", "focus_pane_8"),
    ("focus_pane_9", "focus_pane_9"),
    ("resize_pane_left", "resize_pane_left"),
    ("resize_pane_right", "resize_pane_right"),
    ("resize_pane_up", "resize_pane_up"),
    ("resize_pane_down", "resize_pane_down"),
    ("toggle_pane_zoom", "zoom_pane"),
    ("zoom_in", "font_size_up"),
    ("zoom_out", "font_size_down"),
    ("zoom_reset", "font_size_reset"),
    ("open_search", "search"),
    ("open_config", "open_config"),
    ("open_settings", "open_config"),
    ("copy", "copy"),
    ("paste", "paste"),
    ("clear_screen", "clear_screen"),
    ("select_all", "select_all"),
    ("search_next", "search_next"),
    ("search_previous", "search_previous"),
    (
        "toggle_search_case_sensitive",
        "toggle_search_case_sensitive",
    ),
    ("toggle_search_regex", "toggle_search_regex"),
    ("close_search", "close_search"),
    ("rename_tab", "rename_tab"),
    ("toggle_tab_bar_visibility", "toggle_tab_bar_visibility"),
    ("quit", "quit"),
    ("minimize_window", "minimize_window"),
    ("restart_app", "restart_app"),
    ("switch_theme", "switch_theme"),
    ("prettify_config", "prettify_config"),
    ("app_info", "app_info"),
    ("check_for_updates", "check_for_updates"),
    ("view_release_notes", "view_release_notes"),
    ("browse_release_notes", "browse_release_notes"),
];

/// The new config being written: sections in order, each with its lines.
struct Out {
    sections: Vec<(&'static str, Vec<String>)>,
    notes: Vec<String>,
}

impl Out {
    fn line(&mut self, section: &'static str, line: String) {
        match self.sections.iter_mut().find(|(s, _)| *s == section) {
            Some((_, lines)) => lines.push(line),
            None => self.sections.push((section, vec![line])),
        }
    }

    fn set(&mut self, section: &'static str, key: &str, value: String, supported: bool) {
        if supported {
            self.line(section, format!("{key} = {value}"));
        } else {
            self.line(section, format!("# not supported yet: {key} = {value}"));
        }
    }
}

/// The `config.toml` equivalent of an old `config.txt` (`source` names it in the header).
pub fn migrate(old: &str, source: &str) -> String {
    let mut out = Out {
        sections: Vec::new(),
        notes: Vec::new(),
    };
    for name in [
        "general",
        "theme",
        "font",
        "window",
        "cursor",
        "keyboard",
        "scrollback",
        "selection",
        "mouse",
        "shell",
        "clipboard",
        "tabs",
        "keybindings",
    ] {
        out.sections.push((name, Vec::new()));
    }
    let mut theme = (None::<String>, false, None::<String>, None::<String>);
    let mut padding = (None, None);
    let mut pane_focus = (None::<String>, None::<f64>);
    let mut keybinds: Vec<(String, String)> = Vec::new();
    let mut tasks: Vec<(String, String, String)> = Vec::new();
    let mut in_colors = false;
    let mut in_other_section = false;

    for (n, raw) in old.trim_start_matches('\u{feff}').lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let section = line[1..line.len() - 1].trim().to_ascii_lowercase();
            in_colors = section == "colors";
            in_other_section = !in_colors;
            continue;
        }
        if in_other_section {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            out.notes
                .push(format!("line {}: not `key = value`: {line}", n + 1));
            continue;
        };
        let key = key.trim().to_ascii_lowercase().replace('-', "_");
        let value = unquote(value);

        if in_colors {
            const NAMES: [&str; 16] = [
                "black",
                "red",
                "green",
                "yellow",
                "blue",
                "magenta",
                "cyan",
                "white",
                "bright_black",
                "bright_red",
                "bright_green",
                "bright_yellow",
                "bright_blue",
                "bright_magenta",
                "bright_cyan",
                "bright_white",
            ];
            match super::reader::ansi_index(&key)
                .map(|i| NAMES[i])
                .or(match key.as_str() {
                    "foreground" | "fg" => Some("foreground"),
                    "background" | "bg" => Some("background"),
                    "cursor" => Some("cursor"),
                    _ => None,
                }) {
                Some(color) => {
                    let color = color.to_owned();
                    out.line(
                        "theme",
                        format!("{color} = {}", toml_string(&value.to_ascii_lowercase())),
                    );
                }
                None => out
                    .notes
                    .push(format!("line {}: unknown color `{key}`", n + 1)),
            }
            continue;
        }
        if let Some(rest) = key.strip_prefix("task.") {
            match rest.rsplit_once('.') {
                Some((name, field)) => tasks.push((name.to_owned(), field.to_owned(), value)),
                None => out
                    .notes
                    .push(format!("line {}: unknown key `{key}`", n + 1)),
            }
            continue;
        }
        match key.as_str() {
            "theme" => theme.0 = Some(value),
            "theme_mode" => {
                theme.1 = matches!(
                    value.to_ascii_lowercase().as_str(),
                    "system" | "auto" | "sync"
                )
            }
            "theme_light" => theme.2 = Some(value),
            "theme_dark" => theme.3 = Some(value),
            "padding_x" => padding.0 = number(&value),
            "padding_y" => padding.1 = number(&value),
            "pane_focus_effect" => pane_focus.0 = Some(value.to_ascii_lowercase()),
            "pane_focus_strength" => pane_focus.1 = number(&value),
            "keybind" => keybinds.push((value, format!("line {}", n + 1))),
            "simple_mode" => {
                if boolean(&value) == Some(false) {
                    out.notes.push(
                        "simple_mode = false: the settings window and command palette are gone; Cmd/Ctrl+, opens this file".into(),
                    );
                }
            }
            "auto_hide_tabbar" => match boolean(&value) {
                Some(hide) => out.set(
                    "window",
                    "tab_bar",
                    toml_string(if hide { "auto" } else { "always" }),
                    true,
                ),
                None => out.notes.push(format!(
                    "line {}: `auto_hide_tabbar` is not true or false",
                    n + 1
                )),
            },
            "macos_option_as_alt" => match boolean(&value) {
                Some(alt) => out.set(
                    "keyboard",
                    "option_as_alt",
                    toml_string(if alt { "both" } else { "none" }),
                    true,
                ),
                None => out.notes.push(format!(
                    "line {}: `macos_option_as_alt` is not true or false",
                    n + 1
                )),
            },
            "shell_integration_enabled" => match boolean(&value) {
                Some(on) => out.set(
                    "shell",
                    "integration",
                    toml_string(if on { "auto" } else { "none" }),
                    true,
                ),
                None => out.notes.push(format!(
                    "line {}: `shell_integration_enabled` is not true or false",
                    n + 1
                )),
            },
            "tab_title_priority" => {
                let known = |s: &String| super::TabTitleSource::NAMES.iter().any(|(n, _)| n == s);
                let sources: Vec<String> = value
                    .split(',')
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(known)
                    .fold(Vec::new(), |mut seen, s| {
                        if !seen.contains(&s) {
                            seen.push(s);
                        }
                        seen
                    })
                    .iter()
                    .map(|s| toml_string(s))
                    .collect();
                out.set(
                    "tabs",
                    "tab_title_priority",
                    format!("[{}]", sources.join(", ")),
                    true,
                );
            }
            "inactive_tab_scrollback" => {
                let value = if value.eq_ignore_ascii_case("none") {
                    Some(toml_string("none"))
                } else {
                    number(&value).map(|v| format!("{}", v as i64))
                };
                match value {
                    Some(v) => out.set("scrollback", "inactive_tab_lines", v, true),
                    None => out.notes.push(format!(
                        "line {}: `inactive_tab_scrollback` is not a number",
                        n + 1
                    )),
                }
            }
            _ if REMOVED.contains(&key.as_str()) => {}
            _ => match SIMPLE.iter().find(|(old, ..)| *old == key) {
                Some(&(_, section, new, kind, supported)) => match convert(&value, kind) {
                    Some(Some(v)) => out.set(section, new, v, supported),
                    Some(None) => {}
                    None => out.notes.push(format!(
                        "line {}: `{key} = {value}` has an invalid value",
                        n + 1
                    )),
                },
                None => out
                    .notes
                    .push(format!("line {}: unknown key `{key}`", n + 1)),
            },
        }
    }

    write_theme(&mut out, theme);
    if padding != (None, None) {
        let axis = |v: Option<f64>, default| v.map_or(default, |v| v.round().max(0.0) as i64);
        let (x, y) = (axis(padding.0, 12), axis(padding.1, 8));
        out.set("window", "padding", format!("{{ x = {x}, y = {y} }}"), true);
    }
    if let Some(effect) = pane_focus
        .0
        .as_deref()
        .and_then(|e| PaneFocusEffect::NAMES.iter().find(|(n, _)| *n == e))
    {
        out.set(
            "window",
            "pane_focus_effect",
            format!("\"{}\"", effect.1.name()),
            true,
        );
    }
    if let Some(strength) = pane_focus.1 {
        out.set(
            "window",
            "pane_focus_strength",
            format_number(strength.clamp(0.0, 2.0)),
            true,
        );
    }
    write_keybindings(&mut out, &keybinds);
    write_tasks(&mut out, tasks);
    render(&out, source)
}

fn write_theme(
    out: &mut Out,
    (theme, system, light, dark): (Option<String>, bool, Option<String>, Option<String>),
) {
    let id = |name: Option<String>, default: &str| {
        name.map_or_else(|| default.to_owned(), |n| themes::normalize(&n))
    };
    let value = if system {
        format!(
            "{{ light = {}, dark = {} }}",
            toml_string(&id(light, "termy-light")),
            toml_string(&id(dark, "termy"))
        )
    } else if let Some(theme) = theme {
        let id = id(Some(theme), "termy");
        let id = if matches!(id.as_str(), "shell" | "let-shell-decide") {
            "shell-decide".into()
        } else {
            id
        };
        toml_string(&id)
    } else {
        return;
    };
    let lines = &mut out
        .sections
        .iter_mut()
        .find(|(s, _)| *s == "theme")
        .expect("listed")
        .1;
    lines.insert(0, format!("name = {value}"));
}

fn write_keybindings(out: &mut Out, binds: &[(String, String)]) {
    let mut chords: Vec<(String, String)> = Vec::new();
    let mut cleared = false;
    for (value, at) in binds {
        let value = value.trim();
        if value.eq_ignore_ascii_case("clear") {
            chords.clear();
            cleared = true;
            continue;
        }
        let Some((trigger, action)) = split_keybind(value) else {
            out.notes
                .push(format!("{at}: keybind `{value}` is not `trigger=action`"));
            continue;
        };
        let Some(chord) = chord(trigger) else {
            out.notes.push(format!("{at}: keybind trigger `{trigger}` has no equivalent (key sequences and fn are not supported)"));
            continue;
        };
        let action = action.trim().to_ascii_lowercase().replace('-', "_");
        let new = if action == "unbind" {
            Some("none")
        } else {
            ACTIONS
                .iter()
                .find(|(old, _)| *old == action)
                .map(|(_, new)| *new)
        };
        let Some(new) = new else {
            out.notes.push(format!(
                "{at}: keybind action `{action}` ({trigger}) does not exist yet"
            ));
            continue;
        };
        chords.retain(|(c, _)| *c != chord);
        chords.push((chord, new.to_owned()));
    }
    if cleared {
        out.line("keybindings", "clear = true".into());
    }
    for (chord, action) in chords {
        out.line(
            "keybindings",
            format!("{} = {}", toml_string(&chord), toml_string(&action)),
        );
    }
}

/// `trigger=action`, where a trigger ending in `-` before `=` means the `=` key (`cmd-==zoom_in`).
fn split_keybind(value: &str) -> Option<(&str, &str)> {
    let (trigger, action) = value.rsplit_once('=')?;
    let (trigger, action) = (trigger.trim(), action.trim());
    (!trigger.is_empty() && !action.is_empty()).then_some((trigger, action))
}

/// An old trigger (`secondary-shift-d`, `cmd-=`, `ctrl--`) as a new chord (`super+shift+d`).
/// `secondary` is Cmd on macOS and Ctrl elsewhere, as it was.
fn chord(trigger: &str) -> Option<String> {
    let trigger = trigger.trim().to_ascii_lowercase();
    if trigger.split_whitespace().count() != 1 {
        return None;
    }
    let mut rest = trigger.as_str();
    let mut mods: Vec<&str> = Vec::new();
    loop {
        let prefixes: &[(&str, &str)] = &[
            (
                "secondary-",
                if cfg!(target_os = "macos") {
                    "super"
                } else {
                    "ctrl"
                },
            ),
            ("control-", "ctrl"),
            ("ctrl-", "ctrl"),
            ("option-", "alt"),
            ("alt-", "alt"),
            ("shift-", "shift"),
            ("command-", "super"),
            ("super-", "super"),
            ("meta-", "super"),
            ("cmd-", "super"),
            ("function-", "fn"),
            ("fn-", "fn"),
        ];
        match prefixes
            .iter()
            .find(|(p, _)| rest.strip_prefix(p).is_some_and(|r| !r.is_empty()))
        {
            Some((p, m)) => {
                rest = &rest[p.len()..];
                if !mods.contains(m) {
                    mods.push(m);
                }
            }
            None => break,
        }
    }
    if mods.contains(&"fn") || rest.is_empty() {
        return None;
    }
    let key = match rest {
        "+" => "plus",
        "pageup" => "page_up",
        "pagedown" => "page_down",
        "return" => "enter",
        key => key,
    };
    let order = ["super", "ctrl", "alt", "shift"];
    let mut chord: Vec<&str> = order.iter().copied().filter(|m| mods.contains(m)).collect();
    chord.push(key);
    let chord = chord.join("+");
    super::Chord::parse(&chord).map(|_| chord)
}

fn write_tasks(out: &mut Out, tasks: Vec<(String, String, String)>) {
    for (name, field, value) in tasks {
        out.notes.push(format!(
            "task `{name}`: tasks are not supported yet ({field} = {value})"
        ));
    }
}

fn render(out: &Out, source: &str) -> String {
    let mut text = String::new();
    let _ = writeln!(
        text,
        "# Termy config, migrated from {source}, which is unchanged."
    );
    text.push_str("# Every key is documented in config.example.toml in Termy's repository.\n");
    text.push_str("# Lines starting `# not supported yet:` are settings whose features Termy doesn't have yet.\n");
    if !out.notes.is_empty() {
        text.push_str("#\n# Not carried over:\n");
        for note in &out.notes {
            let _ = writeln!(text, "# - {note}");
        }
    }
    for (section, lines) in &out.sections {
        if lines.is_empty() {
            continue;
        }
        let _ = write!(text, "\n[{section}]\n");
        for line in lines {
            text.push_str(line);
            text.push('\n');
        }
    }
    text
}

/// The value as written in TOML, `Some(None)` to leave it out, `None` when it is invalid.
fn convert(value: &str, kind: Kind) -> Option<Option<String>> {
    Some(Some(match kind {
        Kind::Bool => boolean(value)?.to_string(),
        Kind::Number => format_number(number(value)?),
        Kind::String => {
            if value.is_empty() {
                return None;
            }
            toml_string(value)
        }
        Kind::OptionalString => {
            if value.is_empty()
                || matches!(
                    value.to_ascii_lowercase().as_str(),
                    "none" | "unset" | "default" | "auto"
                )
            {
                return Some(None);
            }
            toml_string(value)
        }
        Kind::Enum(renames) => {
            let lower = value.trim().to_ascii_lowercase();
            let renamed = renames
                .iter()
                .find(|(old, _)| *old == lower)
                .map_or(lower.as_str(), |(_, new)| new);
            toml_string(renamed)
        }
    }))
}

fn unquote(value: &str) -> String {
    let v = value.trim();
    let quoted = v.len() >= 2
        && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\'')));
    if quoted {
        v[1..v.len() - 1].trim().to_owned()
    } else {
        v.to_owned()
    }
}

fn boolean(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn number(value: &str) -> Option<f64> {
    value.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

fn format_number(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

fn toml_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
#[path = "legacy_tests.rs"]
mod tests;
