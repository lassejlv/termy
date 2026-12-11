//! `switch_theme`: a searchable list of the built-in themes, the one in use first, as old
//! Termy's theme palette was. Moving through the list previews each theme on every pane;
//! Enter writes it to the config file as `[theme] name` (the colour overrides under it are
//! commented out so the theme shows, and the file watch applies it); Escape puts the theme
//! back.

use rune::{El, Icon, Key, KeyEvent, TextStyle, Tx, col, el, row, spacer, text};
use termy_engine::config::{Theme, theme_names};

use crate::app::Term;
use crate::backdrop::Blur;
use crate::colors::color;

static FIND: Icon = Icon::svg("search", include_str!("../assets/icons/search.svg"));

/// Rows the list shows at once.
const ROWS: usize = 8;
/// The panel's width, its search bar's and rows' heights, in points.
const WIDTH: f32 = 520.0;
const BAR: f32 = 50.0;
const ROW: f32 = 40.0;
const FOOTER: f32 = 34.0;

pub struct Picker {
    query: String,
    /// Every theme: id and display name, the one in use first, then by name.
    all: Vec<(&'static str, &'static str)>,
    /// The themes that match the query, as places in `all`.
    shown: Vec<usize>,
    /// The highlighted row, a place in `shown`.
    at: usize,
    /// The theme in use when the picker opened, if a built-in one; and the themes to put back.
    current: Option<&'static str>,
    before: (Theme, Option<Theme>),
}

impl Picker {
    fn new(theme: &Theme, light: Option<Theme>) -> Picker {
        let mut all: Vec<_> = theme_names().collect();
        all.sort_by_cached_key(|(_, name)| name.to_lowercase());
        all.dedup_by_key(|(id, _)| *id);
        let current = all
            .iter()
            .position(|(id, _)| Theme::named(id).as_ref() == Some(theme))
            .map(|at| all.remove(at));
        if let Some(c) = current {
            all.insert(0, c);
        }
        let mut picker = Picker {
            query: String::new(),
            all,
            shown: Vec::new(),
            at: 0,
            current: current.map(|(id, _)| id),
            before: (*theme, light),
        };
        picker.filter();
        picker
    }

    /// Keeps the themes whose name or id holds the query (any case), those that start with it
    /// first.
    fn filter(&mut self) {
        let q = self.query.to_lowercase();
        let (mut first, mut rest) = (Vec::new(), Vec::new());
        for (i, (id, name)) in self.all.iter().enumerate() {
            let name = name.to_lowercase();
            if name.starts_with(&q) || id.starts_with(&q) {
                first.push(i);
            } else if name.contains(&q) || id.contains(&q) {
                rest.push(i);
            }
        }
        first.extend(rest);
        self.shown = first;
        self.at = 0;
    }

    fn selected(&self) -> Option<&'static str> {
        self.shown.get(self.at).map(|&i| self.all[i].0)
    }

    /// The first row on screen, so the highlighted one shows.
    fn first(&self) -> usize {
        (self.at + 1)
            .saturating_sub(ROWS)
            .min(self.shown.len().saturating_sub(ROWS))
    }
}

impl Term {
    pub fn switch_theme(&mut self) {
        if self.extras.picker.is_some() {
            return self.close_picker(false);
        }
        self.extras.picker = Some(Picker::new(&self.config.theme, self.config.light_theme));
    }

    /// Adds `typed` (its first line) to the picker's query and previews the first match.
    pub fn picker_type(&mut self, typed: &str) {
        if let Some(picker) = self.extras.picker.as_mut() {
            picker.query.push_str(typed.lines().next().unwrap_or(""));
            picker.filter();
            self.preview();
        }
    }

    fn preview(&mut self) {
        let Some(id) = self.extras.picker.as_ref().and_then(Picker::selected) else {
            return;
        };
        if let Some(theme) = Theme::named(id) {
            self.config.theme = theme;
            self.config.light_theme = None;
            self.apply_theme();
            self.refresh_visible(true);
        }
    }

    /// Closes the picker: `apply` writes the highlighted theme to the config file, else the
    /// theme from before comes back.
    fn close_picker(&mut self, apply: bool) {
        let Some(picker) = self.extras.picker.take() else {
            return;
        };
        let chosen = picker.selected().filter(|_| apply);
        if let Some(id) = chosen {
            if let Err(err) = write_theme(id) {
                eprintln!("termy: could not save the theme: {err}");
            }
            return;
        }
        (self.config.theme, self.config.light_theme) = picker.before;
        self.apply_theme();
        self.refresh_visible(true);
    }
}

/// Keys while the picker is open: typing filters, arrows move, Enter applies, Escape cancels.
pub fn on_key(s: &mut Term, ev: &KeyEvent, tx: &mut Tx) {
    tx.instant();
    let m = &ev.mods;
    let plain = !m.ctrl && !m.alt && !m.logo;
    let Some(picker) = s.extras.picker.as_mut() else {
        return;
    };
    let last = picker.shown.len().saturating_sub(1);
    let moved = match &ev.key {
        Key::Escape => return s.close_picker(false),
        Key::Enter => return s.close_picker(true),
        Key::Up => {
            picker.at = picker.at.checked_sub(1).unwrap_or(last);
            true
        }
        Key::Down => {
            picker.at = if picker.at >= last { 0 } else { picker.at + 1 };
            true
        }
        Key::PageUp => {
            picker.at = picker.at.saturating_sub(ROWS);
            true
        }
        Key::PageDown => {
            picker.at = (picker.at + ROWS).min(last);
            true
        }
        Key::Backspace => {
            picker.query.pop();
            picker.filter();
            true
        }
        Key::Text(t) if plain => return s.picker_type(t),
        _ => false,
    };
    if moved {
        s.preview();
    }
}

/// Writes `[theme] name = id` to the config file, creating it if needed.
fn write_theme(id: &str) -> std::io::Result<()> {
    let path = termy_engine::Config::default_path()
        .ok_or_else(|| std::io::Error::other("no config path: HOME is not set"))?;
    crate::editor::ensure(&path)?;
    let src = std::fs::read_to_string(&path)?;
    crate::platform::write_atomic(&path, &set_theme(&src, id))
}

/// Keys under `[theme]` that override a theme's colours.
const OVERRIDES: &[&str] = &[
    "foreground",
    "fg",
    "background",
    "bg",
    "cursor",
    "selection",
    "palette",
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

/// `src` with `[theme] name = "id"`: the name replaced or added (with the section when there
/// is none), and the colour overrides in the section commented out, so the theme shows as it
/// is. Everything else stays as written.
pub fn set_theme(src: &str, id: &str) -> String {
    let name = format!("name = \"{id}\"");
    let mut out: Vec<String> = Vec::new();
    let mut in_theme = false;
    let mut named = false;
    let mut depth = 0i32;
    let mut header_at = None;
    for line in src.lines() {
        let code = line.split('#').next().unwrap_or("").trim();
        if depth > 0 {
            depth += brackets(code);
            out.push(format!("# {line}"));
            continue;
        }
        if code.starts_with('[') && !code.starts_with("[[") && code.ends_with(']') {
            if in_theme && !named {
                insert_name(&mut out, header_at, &name);
                named = true;
            }
            in_theme = code[1..code.len() - 1].trim() == "theme";
            if in_theme {
                header_at = Some(out.len());
            }
            out.push(line.to_owned());
            continue;
        }
        let key = code
            .split('=')
            .next()
            .unwrap_or("")
            .trim()
            .trim_matches('"');
        if in_theme && key == "name" {
            out.push(name.clone());
            named = true;
        } else if in_theme
            && (OVERRIDES.contains(&key) || key.starts_with("color"))
            && code.contains('=')
        {
            depth = brackets(code);
            out.push(format!("# {line}"));
        } else {
            out.push(line.to_owned());
        }
    }
    if in_theme && !named {
        insert_name(&mut out, header_at, &name);
        named = true;
    }
    if !named {
        if out.last().is_some_and(|l| !l.trim().is_empty()) {
            out.push(String::new());
        }
        out.push("[theme]".into());
        out.push(name);
    }
    let mut text = out.join("\n");
    text.push('\n');
    text
}

fn insert_name(out: &mut Vec<String>, header: Option<usize>, name: &str) {
    if let Some(at) = header {
        out.insert(at + 1, name.to_owned());
    }
}

/// Opening minus closing brackets outside strings.
fn brackets(code: &str) -> i32 {
    let mut quoted = None;
    let mut depth = 0;
    for c in code.chars() {
        match (quoted, c) {
            (Some(q), c) if c == q => quoted = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quoted = Some(c),
            (None, '[') => depth += 1,
            (None, ']') => depth -= 1,
            _ => {}
        }
    }
    depth
}

/// The picker: a search bar, up to eight themes each with a swatch of its colours, and the
/// keys that work, in a compact panel near the top of the window.
pub fn view(s: &Term, picker: &Picker, top: f32, blur: Blur) -> El {
    let theme = s.theme();
    let fg = color(theme.foreground);
    let muted = fg.alpha(crate::view::quiet(s));
    let ui = s.metrics.ui;
    let query = if picker.query.is_empty() {
        text("Search themes")
            .font(TextStyle {
                size: 17.0,
                line_height: BAR,
                ..ui
            })
            .color(muted)
    } else {
        text(picker.query.as_str())
            .font(TextStyle {
                size: 17.0,
                line_height: BAR,
                ..ui
            })
            .color(fg)
            .truncate()
    };
    let bar = row()
        .key("themes-bar")
        .h(BAR)
        .px(16.0)
        .gap(10.0)
        .center_y()
        .child(rune::icon(&FIND, 16.0).color(muted))
        .child({
            let caret = el().key("themes-caret").size(1.5, 20.0).fill(fg);
            let field = row().grow(1.0).min_w(0.0).center_y();
            if picker.query.is_empty() {
                field.child(caret).child(query)
            } else {
                field.child(query).child(caret)
            }
        });
    let mut list = col().key("themes-list").px(6.0).py(4.0);
    let first = picker.first();
    for (row_at, &i) in picker.shown.iter().enumerate().skip(first).take(ROWS) {
        let (id, name) = picker.all[i];
        list = list.child(theme_row(
            s,
            id,
            name,
            row_at == picker.at,
            picker.current == Some(id),
        ));
    }
    if picker.shown.is_empty() {
        list = list.child(
            row().h(ROW).px(10.0).center_y().child(
                text("No themes match")
                    .font(TextStyle {
                        size: 13.0,
                        line_height: ROW,
                        ..ui
                    })
                    .color(muted),
            ),
        );
    }
    let keycap = |k: &'static str| {
        el().h(20.0)
            .px(6.0)
            .radius(5.0)
            .center()
            .fill(fg.alpha(0.08))
            .child(
                text(k)
                    .font(TextStyle {
                        size: 11.0,
                        line_height: 20.0,
                        ..ui
                    })
                    .color(muted),
            )
    };
    let hint = |k: &'static str, what: &'static str| {
        row().gap(6.0).center_y().child(keycap(k)).child(
            text(what)
                .font(TextStyle {
                    size: 12.0,
                    line_height: FOOTER,
                    ..ui
                })
                .color(muted),
        )
    };
    let footer = row()
        .key("themes-footer")
        .h(FOOTER)
        .px(14.0)
        .gap(16.0)
        .center_y()
        .fill(fg.alpha(0.03))
        .child(hint("↑↓", "Preview"))
        .child(hint("↩", "Apply"))
        .child(hint("esc", "Cancel"));
    let panel = col()
        .key("themes")
        .w(if s.area[2] > 0.0 {
            WIDTH.min(s.area[2] - 32.0).max(200.0)
        } else {
            WIDTH
        })
        .radius(14.0)
        .clip_rounded(14.0)
        .label("Themes")
        .child(bar)
        .child(el().h(1.0).w_full().fill(fg.alpha(0.06)))
        .child(list)
        .child(spacer().h(0.0))
        .child(footer);
    row()
        .key("themes-layer")
        .absolute(0.0, top + (s.area[3] * 0.12).clamp(48.0, 96.0))
        .w_full()
        .child(spacer())
        .child(crate::overlay::raised(s, panel, blur))
        .child(spacer())
}

/// One theme: a swatch (its background with its text and four accent colours), its name, and
/// "Current" for the theme in use.
fn theme_row(s: &Term, id: &'static str, name: &'static str, on: bool, current: bool) -> El {
    let fg = color(s.theme().foreground);
    let ui = s.metrics.ui;
    let mut swatch = row()
        .size(24.0, 24.0)
        .radius(6.0)
        .padding(4.0)
        .gap(2.0)
        .center_y();
    if let Some(t) = Theme::named(id) {
        swatch = swatch
            .fill(color(t.background))
            .shadow(0.0, 1.0, rune::Color::BLACK.alpha(0.25));
        for c in [t.foreground, t.palette[1], t.palette[2], t.palette[4]] {
            swatch = swatch.child(el().size(2.5, 12.0).radius(1.0).fill(color(c)));
        }
    }
    let mut item = row()
        .key(format!("theme-{id}"))
        .h(ROW)
        .px(10.0)
        .gap(12.0)
        .radius(8.0)
        .center_y()
        .fill(fg.alpha(if on { 0.08 } else { 0.0 }))
        .label(name)
        .child(swatch)
        .child(
            text(name)
                .font(TextStyle {
                    size: 13.0,
                    line_height: ROW,
                    weight: 500.0,
                    ..ui
                })
                .color(fg)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        );
    if current {
        item = item.child(
            text("Current")
                .font(TextStyle {
                    size: 12.0,
                    line_height: ROW,
                    ..ui
                })
                .color(fg.alpha(crate::view::quiet(s))),
        );
    }
    item
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_is_replaced_and_overrides_commented_out() {
        let src = "[font]\nsize = 14\n\n[theme]\nname = \"termy\"  # mine\nforeground = \"#ffffff\"\npalette = [\n  \"#000000\", # black\n  \"#111111\",\n]\ncolor1 = \"#ff0000\"\n\n[tabs]\nposition = \"top\"\n";
        let want = "[font]\nsize = 14\n\n[theme]\nname = \"dracula\"\n# foreground = \"#ffffff\"\n# palette = [\n#   \"#000000\", # black\n#   \"#111111\",\n# ]\n# color1 = \"#ff0000\"\n\n[tabs]\nposition = \"top\"\n";
        assert_eq!(set_theme(src, "dracula"), want);
    }

    #[test]
    fn a_missing_name_or_section_is_added() {
        assert_eq!(
            set_theme("[theme]\ncursor = \"#fff\"\n[tabs]\n", "nord"),
            "[theme]\nname = \"nord\"\n# cursor = \"#fff\"\n[tabs]\n"
        );
        assert_eq!(
            set_theme("[font]\nsize = 12\n", "nord"),
            "[font]\nsize = 12\n\n[theme]\nname = \"nord\"\n"
        );
        assert_eq!(set_theme("", "nord"), "[theme]\nname = \"nord\"\n");
        assert_eq!(
            set_theme("[theme]\nname = { light = \"a\", dark = \"b\" }\n", "nord"),
            "[theme]\nname = \"nord\"\n"
        );
    }

    #[test]
    fn switching_from_a_theme_pair_clears_color_overrides() {
        let src = "[theme]\nname = { light = \"termy-light\", dark = \"termy\" }\nforeground = \"#ffffff\"\n";
        let out = set_theme(src, "dracula");
        let (config, warnings) = termy_engine::Config::from_toml_str(&out).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(config.theme, Theme::named("dracula").unwrap());
        assert!(config.light_theme.is_none());
    }

    #[test]
    fn the_picker_puts_the_theme_in_use_first_and_filters() {
        let dracula = Theme::named("dracula").unwrap();
        let mut p = Picker::new(&dracula, None);
        assert_eq!(p.current, Some("dracula"));
        assert_eq!(p.selected(), Some("dracula"));
        assert!(p.all.len() > 800);
        p.query = "solarized".into();
        p.filter();
        assert!(p.shown.len() >= 2);
        assert!(
            p.shown
                .iter()
                .all(|&i| p.all[i].1.to_lowercase().contains("solarized")
                    || p.all[i].0.contains("solarized"))
        );
        p.query = "zzzz-no-such".into();
        p.filter();
        assert_eq!(p.selected(), None);
        p.at = 20;
        p.shown = (0..30).collect();
        assert_eq!(p.first(), 13, "the highlighted row is the last on screen");
    }
}
