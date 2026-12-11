//! The cell grid's geometry, measured from the configured font: a cell is one advance of the
//! font wide and its natural line height (times `font.line_height`) tall.

use std::sync::Mutex;

use rune::text::{LineHeightMode, RichLayoutOptions};
use rune::{Family, TextStyle};
use termy_engine::Config;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    /// The text style of every cell: family, size and a line height of one cell.
    pub style: TextStyle,
    /// The family of the window's own text (tabs, prompts, notices): `[font] ui_family`, then
    /// the cell font.
    pub ui: TextStyle,
    /// The style of Nerd Font icons (the Private Use Area): the cell style with the bundled
    /// symbol font after the cell's own families, when `font.builtin_symbols` is on.
    pub icons: TextStyle,
    pub cell_w: f32,
    pub cell_h: f32,
    /// Space between the window's edges and the grid, in points.
    pub pad: [f32; 2],
    /// Decoration geometry from the top of a cell: the underline's, strikethrough's and
    /// overline's top edges, and the thickness of all three.
    pub underline: f32,
    pub strike: f32,
    pub overline: f32,
    pub stroke: f32,
}

impl Metrics {
    pub fn measure(config: &Config) -> Metrics {
        Metrics::measure_at(config, config.font.size)
    }

    /// [`Metrics::measure`] with the font at `size` points instead of the configured size.
    pub fn measure_at(config: &Config, size: f32) -> Metrics {
        let font = &config.font;
        let base = TextStyle {
            features: NO_LIGATURES,
            ..TextStyle::new(size, 400.0).family(Family::Named(family_list(&font.family, false)))
        };
        // One advance of a monospace font: the narrow cells of a row are one shaped line, so the
        // cell must be exactly as wide as the font advances.
        const PROBE: &str = "0000000000000000";
        let cell_w = rune::text::advance(PROBE, base) / PROBE.len() as f32;
        let natural = rune::text::measure_with(
            "0",
            &[],
            base,
            None,
            RichLayoutOptions::default().line_height_mode(LineHeightMode::FontMetrics),
        )
        .1;
        let cell_h = (natural * font.line_height).round().max(1.0);
        let style = TextStyle {
            line_height: cell_h,
            ..base
        };
        let stroke = (size / 14.0).round().max(1.0);
        let (cap, baseline) = rune::text::ink("H", style)
            .map_or((cell_h * 0.1, cell_h * 0.78), |i| {
                (i.bounds[1], i.bounds[1] + i.bounds[3])
            });
        let x_mid = rune::text::ink("x", style).map_or(baseline - cell_h * 0.25, |i| {
            i.bounds[1] + i.bounds[3] / 2.0
        });
        Metrics {
            style,
            ui: TextStyle::new(size, 400.0)
                .family(Family::Named(ui_family_list(&font.ui_family, &font.family))),
            icons: TextStyle {
                family: Family::Named(family_list(&font.family, font.builtin_symbols)),
                ..style
            },
            cell_w: if cell_w.is_finite() && cell_w > 0.0 {
                cell_w
            } else {
                size * 0.6
            },
            cell_h,
            pad: [
                f32::from(config.window.padding.x),
                f32::from(config.window.padding.y),
            ],
            underline: (baseline + stroke).min(cell_h - stroke),
            strike: (x_mid - stroke / 2.0).max(0.0),
            overline: (cap - 2.0 * stroke).max(0.0),
            stroke,
        }
    }

    /// The style of a row's shared line of narrow glyphs: the cell style without glyph
    /// composition. `ccmp` acts on combining marks, which never reach the line (a cell with
    /// marks is pinned as a cluster), and JetBrains Mono's contextual `ccmp` rules keep Rune
    /// from laying ASCII rows out by table.
    pub fn line_style(&self) -> TextStyle {
        TextStyle {
            features: LINE_FEATURES,
            ..self.style
        }
    }

    /// Columns and rows that fit a `w` x `h` point surface inside the padding.
    pub fn grid_size(&self, w: f32, h: f32) -> (u16, u16) {
        let fit = |len: f32, pad: f32, cell: f32| {
            ((len - 2.0 * pad) / cell)
                .floor()
                .clamp(1.0, f32::from(u16::MAX)) as u16
        };
        (
            fit(w, self.pad[0], self.cell_w),
            fit(h, self.pad[1], self.cell_h),
        )
    }

    /// The window size, in points, of a `cols` x `rows` grid.
    pub fn window_size(&self, cols: u16, rows: u16) -> (f32, f32) {
        (
            (f32::from(cols) * self.cell_w + 2.0 * self.pad[0]).ceil(),
            (f32::from(rows) * self.cell_h + 2.0 * self.pad[1]).ceil(),
        )
    }

    /// The cell under a point of the terminal surface, clamped to the grid.
    pub fn cell_at(&self, x: f32, y: f32, cols: u16, rows: u16) -> (u16, u16) {
        let at = |v: f32, pad: f32, cell: f32, n: u16| {
            ((v - pad) / cell)
                .floor()
                .clamp(0.0, f32::from(n.max(1) - 1)) as u16
        };
        (
            at(x, self.pad[0], self.cell_w, cols),
            at(y, self.pad[1], self.cell_h, rows),
        )
    }
}

/// A terminal draws one glyph per cell: no ligatures or contextual alternates (programming
/// fonts such as JetBrains Mono and Fira Code turn `->` and `!=` into arrows and signs with
/// them).
const NO_LIGATURES: &str = "\"liga\" 0, \"clig\" 0, \"calt\" 0, \"dlig\" 0";
const LINE_FEATURES: &str = "\"liga\" 0, \"clig\" 0, \"calt\" 0, \"dlig\" 0, \"ccmp\" 0";

/// The family of the symbol font the app bundles (`app::SYMBOLS`).
pub const SYMBOLS_FAMILY: &str = "Symbols Nerd Font Mono";

/// The configured family, then the platform's monospace font, then with `symbols` the bundled
/// symbol font, as a CSS list. Interned: Rune's `Family::Named` holds a `&'static str` and
/// the family is fixed for the process.
fn family_list(family: &str, symbols: bool) -> &'static str {
    let clean = clean(family);
    let mut list = if clean.is_empty() {
        "ui-monospace".to_owned()
    } else {
        format!("\"{clean}\", ui-monospace")
    };
    if symbols {
        list.push_str(&format!(", \"{SYMBOLS_FAMILY}\""));
    }
    intern(list)
}

/// The UI family, then the cell font's list. A dotted name (macOS's `.SystemUIFont`, the
/// previous Termy's default) is the system's UI font.
fn ui_family_list(ui: &str, family: &str) -> &'static str {
    let ui = match clean(ui) {
        name if name.starts_with('.') => "system-ui".to_owned(),
        name if name.is_empty() => return family_list(family, false),
        name => format!("\"{name}\""),
    };
    intern(format!("{ui}, {}", family_list(family, false)))
}

/// A family name without the characters that would break a CSS list.
fn clean(family: &str) -> String {
    family
        .chars()
        .filter(|c| !matches!(c, '"' | ',' | '\\'))
        .collect::<String>()
        .trim()
        .to_owned()
}

fn intern(list: String) -> &'static str {
    static LISTS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    let mut lists = LISTS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(found) = lists.iter().find(|l| **l == list) {
        return found;
    }
    let leaked: &'static str = Box::leak(list.into_boxed_str());
    lists.push(leaked);
    leaked
}
