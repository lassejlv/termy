//! User configuration, loaded from a TOML file. Unknown keys and invalid values produce
//! warnings and keep their defaults; only syntax errors fail a parse.

mod keybindings;
mod legacy;
mod pretty;
mod reader;
mod sections;
mod themes;
mod toml;
mod watch;

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use crate::{CursorShape, Palette, Rgb, TerminalOptions};
pub use keybindings::{ACTIONS, Action, Chord, ChordKey, ChordMods, Keybindings, Side};
pub use pretty::prettify;
pub use sections::{
    AutoUpdate, FileOpener, GeneralConfig, LinksConfig, MouseConfig, NOT_SUPPORTED, OpenModifier,
    PaneFocusEffect, ScrollbarStyle, ScrollbarVisibility, TabBarPosition, TabCloseVisibility,
    TabStyle, TabTitleMode, TabTitleSource, TabWidthMode, TabsConfig, TermProgram, WindowsShell,
    WorkingDirFallback,
};
pub use themes::{THEMES, theme_names};
pub use toml::{ParseError, Pos};
pub use watch::{Watch, watch};

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub general: GeneralConfig,
    pub font: FontConfig,
    pub window: WindowConfig,
    pub cursor: CursorConfig,
    pub keyboard: KeyboardConfig,
    pub scrollback: ScrollbackConfig,
    pub images: ImagesConfig,
    pub terminal: TerminalConfig,
    pub selection: SelectionConfig,
    pub shell: ShellConfig,
    /// `[clipboard]`: OSC 52 `read = "ask" | "allow" | "deny"`, `write = "allow" | "deny"`.
    pub clipboard: crate::ClipboardPolicy,
    /// `[security]`: which risky escape sequences programs may use.
    pub security: crate::SecurityPolicy,
    /// The theme, or the dark one when `[theme] name` gives a light and a dark theme.
    pub theme: Theme,
    /// The theme for a light system appearance, when `[theme] name` gives one.
    pub light_theme: Option<Theme>,
    pub keybindings: Keybindings,
    pub tabs: TabsConfig,
    pub mouse: MouseConfig,
    pub links: LinksConfig,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FontConfig {
    pub family: String,
    /// Points, 1–200.
    pub size: f32,
    /// Multiple of the font's natural line height, 0.5–3.
    pub line_height: f32,
    /// Draw Nerd Font icons (Private Use Area) with the app's bundled symbol font when no
    /// installed font has them.
    pub builtin_symbols: bool,
    /// The font of the tab bar and other window chrome (not the terminal cells).
    pub ui_family: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowConfig {
    pub padding: Padding,
    /// 0 (transparent) – 1 (opaque).
    pub opacity: f32,
    /// The platform blurs the desktop behind the window, under a frost of the background
    /// (`blur` asks for the same). Off by default: the window is opaque unless configured.
    pub translucent: bool,
    pub tab_bar: TabBar,
    /// How the panes without focus step back from the focused one (Termy's previous four
    /// styles), and how strongly: 0 – 2.
    pub pane_focus_effect: PaneFocusEffect,
    pub pane_focus_strength: f32,
    /// The first window's size in logical pixels, before a size was remembered.
    pub width: f32,
    pub height: f32,
    /// `opacity` applies to cells with their own background color too.
    pub opacity_cells: bool,
    /// Blur what shows through a translucent window (vibrancy on macOS).
    pub blur: bool,
    /// More contrast on the window chrome (tab bar, notices).
    pub chrome_contrast: bool,
    pub show_termy_in_titlebar: bool,
    /// Progress bars (OSC 9;4) in the tab and the Dock.
    pub progress_indicator: bool,
    pub scrollbar_visibility: ScrollbarVisibility,
    pub scrollbar_style: ScrollbarStyle,
}

/// When the window shows its tab bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabBar {
    /// With two tabs or more.
    Auto,
    Always,
    Never,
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
    /// The smaller history of a tab that is not shown; `None` keeps `lines`.
    pub inactive_tab_lines: Option<usize>,
}

pub const MAX_SCROLLBACK: usize = 100_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImagesConfig {
    /// Most bytes a terminal's inline images may hold
    /// ([`crate::TerminalOptions::image_memory_limit`]); the file gives MiB, 0 turns images off.
    pub memory_limit: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalConfig {
    /// `bidi = "implicit"`: right-to-left text is laid out for display
    /// ([`crate::Terminal::visual_row`]); `"off"` shows every row as stored.
    pub bidi: bool,
    /// `utf8`: UTF-8 input (default); off, 8-bit C1 controls and Latin-1, as xterm without
    /// UTF-8 ([`crate::Terminal::set_utf8`]).
    pub utf8: bool,
}

/// Largest `[images] memory_limit`, in MiB.
pub const MAX_IMAGE_MEMORY_MIB: usize = 16_384;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectionConfig {
    /// Characters besides whitespace that end a word for double-click selection
    /// ([`crate::Terminal::set_word_separators`]).
    pub word_separators: String,
    /// Copy a selection to the clipboard as soon as it is made.
    pub copy_on_select: bool,
    /// Show a notice when that happens.
    pub copy_on_select_toast: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellConfig {
    /// `None` runs the user's login shell.
    pub program: Option<String>,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    /// `integration = "auto"`: load [`crate::shell_integration`] into bash, zsh and fish.
    pub integration: bool,
    /// `integration_cwd`, `integration_title`.
    pub integration_features: crate::shell_integration::Features,
    /// The directory new sessions start in (`~` expands); `None`: `working_dir_fallback`.
    pub working_dir: Option<String>,
    pub working_dir_fallback: WorkingDirFallback,
    /// Windows: the shell to run when `program` is unset.
    pub windows_shell: WindowsShell,
    /// `TERM` for programs.
    pub term: String,
    /// `COLORTERM` for programs; `None` leaves it empty.
    pub colorterm: Option<String>,
    pub term_program: TermProgram,
}

impl Default for ShellConfig {
    fn default() -> Self {
        ShellConfig {
            program: None,
            args: Vec::new(),
            env: Vec::new(),
            integration: true,
            integration_features: crate::shell_integration::Features::default(),
            working_dir: None,
            working_dir_fallback: sections::DEFAULT_WORKING_DIR_FALLBACK,
            windows_shell: WindowsShell::default(),
            term: "xterm-256color".into(),
            colorterm: Some("truecolor".into()),
            term_program: TermProgram::default(),
        }
    }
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

/// A monospace font every install of the platform has.
pub const DEFAULT_FONT_FAMILY: &str = if cfg!(target_os = "macos") {
    "Menlo"
} else if cfg!(windows) {
    "Consolas"
} else {
    "monospace"
};

/// The window chrome's font: the system UI font on macOS, the terminal font elsewhere.
pub const DEFAULT_UI_FONT_FAMILY: &str = if cfg!(target_os = "macos") {
    ".SystemUIFont"
} else {
    DEFAULT_FONT_FAMILY
};

impl Default for Config {
    fn default() -> Self {
        Config {
            general: GeneralConfig::default(),
            font: FontConfig {
                family: DEFAULT_FONT_FAMILY.into(),
                size: 14.0,
                line_height: 1.4,
                builtin_symbols: true,
                ui_family: DEFAULT_UI_FONT_FAMILY.into(),
            },
            window: WindowConfig {
                padding: Padding { x: 12, y: 8 },
                opacity: 1.0,
                translucent: false,
                tab_bar: TabBar::Auto,
                pane_focus_effect: PaneFocusEffect::SoftSpotlight,
                pane_focus_strength: 0.6,
                width: 1280.0,
                height: 820.0,
                opacity_cells: false,
                blur: false,
                chrome_contrast: false,
                show_termy_in_titlebar: true,
                progress_indicator: true,
                scrollbar_visibility: ScrollbarVisibility::default(),
                scrollbar_style: ScrollbarStyle::default(),
            },
            cursor: CursorConfig {
                shape: CursorShape::Block,
                blink: true,
            },
            keyboard: KeyboardConfig::default(),
            scrollback: ScrollbackConfig {
                lines: 10_000,
                inactive_tab_lines: Some(250),
            },
            images: ImagesConfig {
                memory_limit: crate::DEFAULT_IMAGE_MEMORY,
            },
            terminal: TerminalConfig {
                bidi: true,
                utf8: true,
            },
            selection: SelectionConfig {
                word_separators: crate::DEFAULT_WORD_SEPARATORS.to_owned(),
                copy_on_select: false,
                copy_on_select_toast: true,
            },
            shell: ShellConfig::default(),
            clipboard: crate::ClipboardPolicy {
                read: crate::ClipboardRead::Ask,
                write: true,
            },
            security: crate::SecurityPolicy::default(),
            theme: Theme::default(),
            light_theme: None,
            keybindings: Keybindings::default(),
            tabs: TabsConfig::default(),
            mouse: MouseConfig::default(),
            links: LinksConfig::default(),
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
            selection_background: Some(self.selection),
            ..Palette::default()
        };
        palette.colors[..16].copy_from_slice(&self.palette);
        palette
    }
}

/// Termy's own dark theme.
impl Default for Theme {
    fn default() -> Self {
        Theme::named("termy").expect("built in")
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
            clipboard: self.clipboard,
            security: self.security,
            image_memory_limit: self.images.memory_limit,
            bidi: self.terminal.bidi,
            utf8: self.terminal.utf8,
            ..TerminalOptions::default()
        }
    }

    /// Loads [`Config::default_path`]. A missing file gives the defaults; an unreadable or
    /// invalid one gives the defaults plus a warning. When the file is missing but Termy's
    /// previous `config.txt` exists, it is first migrated into a new `config.toml` (the old
    /// file stays as it was), with a notice among the warnings.
    pub fn load() -> (Config, Vec<ConfigWarning>) {
        let Some(path) = Config::default_path() else {
            return (Config::default(), Vec::new());
        };
        let mut notices = Vec::new();
        if let Some(old) = legacy::legacy_path() {
            match legacy::migrate_file(&old, &path) {
                Ok(true) => notices.push(ConfigWarning {
                    pos: None,
                    message: format!("migrated {} to {}", old.display(), path.display()),
                }),
                Ok(false) => {}
                Err(e) => notices.push(ConfigWarning {
                    pos: None,
                    message: format!("could not migrate {}: {e}", old.display()),
                }),
            }
        }
        let (config, warnings) = Config::load_from(&path);
        notices.extend(warnings);
        (config, notices)
    }

    fn load_from(path: &Path) -> (Config, Vec<ConfigWarning>) {
        match Config::from_path(path) {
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
        Ok(reader::read(&root))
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

#[cfg(test)]
mod tests;
