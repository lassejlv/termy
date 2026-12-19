//! The config sections the app (rather than the engine) acts on, carried over from Termy's
//! previous config: `[general]`, `[tabs]`, `[mouse]` (and the new `[links]`) and the window, font, selection, scrollback
//! and shell keys that came with it. Every enum lists its config spellings in `NAMES`, old
//! aliases included; the first spelling of each value is the one written back.

/// Defines a config enum, its spellings and its default.
macro_rules! config_enum {
    ($(#[$doc:meta])* $name:ident { $($(#[$vdoc:meta])* $variant:ident = [$($spelling:literal),+]),+ $(,)? } default $default:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $name {
            $($(#[$vdoc])* $variant,)+
        }

        impl $name {
            pub const NAMES: &[(&str, $name)] = &[$($(($spelling, $name::$variant),)+)+];

            /// The canonical config spelling.
            pub fn name(self) -> &'static str {
                Self::NAMES.iter().find(|(_, v)| *v == self).map_or("", |(n, _)| n)
            }
        }

        impl Default for $name {
            fn default() -> Self {
                $name::$default
            }
        }
    };
}

/// `[general]`: app behavior.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GeneralConfig {
    /// Ask before quitting, always.
    pub warn_on_quit: bool,
    /// Ask before quitting while a tab runs a program other than its shell.
    pub warn_on_quit_with_running_process: bool,
    /// FPS, CPU and memory in a corner of the window.
    pub show_debug_overlay: bool,
    /// Look for newer releases, and download and install them or only tell.
    pub auto_update: AutoUpdate,
    /// Recover the last desktop layout with fresh shells after a host restart.
    pub restore_workspace: bool,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        GeneralConfig {
            warn_on_quit: false,
            warn_on_quit_with_running_process: true,
            show_debug_overlay: false,
            auto_update: AutoUpdate::Install,
            restore_workspace: false,
        }
    }
}

/// `[tabs]`: the tab bar and tab titles.
#[derive(Clone, Debug, PartialEq)]
pub struct TabsConfig {
    /// Where a tab's title comes from, first match wins; empty: the mode's own order.
    pub tab_title_priority: Vec<TabTitleSource>,
    pub tab_title_mode: TabTitleMode,
    /// The title when no source has one.
    pub tab_title_fallback: String,
    /// OSC 0/2 titles starting with this set the tab title explicitly.
    pub tab_title_explicit_prefix: String,
    /// Shell integration may set the title from the prompt and the running command.
    pub tab_title_shell_integration: bool,
    /// The title at the prompt; `{cwd}` is the working directory.
    pub tab_title_prompt_format: String,
    /// The title while a command runs; `{command}` is the command.
    pub tab_title_command_format: String,
    pub tab_close_visibility: TabCloseVisibility,
    pub tab_width_mode: TabWidthMode,
    pub tab_bar_position: TabBarPosition,
    pub tab_style: TabStyle,
    /// Number badges on the first nine tabs while the tab-switch modifier is held.
    pub tab_switch_modifier_hints: bool,
    /// The workspace sidebar to the left of the tabs.
    pub sidebar_enabled: bool,
    /// Its width in logical pixels, 120–420.
    pub sidebar_width: f32,
}

impl Default for TabsConfig {
    fn default() -> Self {
        TabsConfig {
            tab_title_priority: Vec::new(),
            tab_title_mode: TabTitleMode::Smart,
            tab_title_fallback: "Terminal".into(),
            tab_title_explicit_prefix: "termy:tab:".into(),
            tab_title_shell_integration: true,
            tab_title_prompt_format: "{cwd}".into(),
            tab_title_command_format: "{command}".into(),
            tab_close_visibility: TabCloseVisibility::Hover,
            tab_width_mode: TabWidthMode::Uniform,
            tab_bar_position: TabBarPosition::Top,
            tab_style: TabStyle::Native,
            tab_switch_modifier_hints: true,
            sidebar_enabled: false,
            sidebar_width: 200.0,
        }
    }
}

impl TabsConfig {
    /// `tab_title_priority`, or the order `tab_title_mode` implies.
    pub fn title_sources(&self) -> Vec<TabTitleSource> {
        use TabTitleSource::*;
        if !self.tab_title_priority.is_empty() {
            return self.tab_title_priority.clone();
        }
        match self.tab_title_mode {
            TabTitleMode::Smart => vec![Manual, Explicit, Shell, Fallback],
            TabTitleMode::Shell => vec![Manual, Shell, Fallback],
            TabTitleMode::Explicit => vec![Manual, Explicit, Fallback],
            TabTitleMode::Static => vec![Manual, Fallback],
        }
    }
}

config_enum! {
    /// `[general] auto_update`: `true`, `"notify"` or `false` (`true` and `false` are TOML
    /// booleans; the strings are accepted too).
    AutoUpdate {
        /// Check at launch and every few hours, download a newer release in the background and
        /// offer to restart into it, where Termy can update itself (a macOS app, an AppImage).
        Install = ["true", "install"],
        /// Check the same way, but only tell about a newer release.
        Notify = ["notify"],
        /// Never check on its own; `check_for_updates` still does.
        Off = ["false", "off"],
    } default Install
}

config_enum! {
    /// A source of tab titles.
    TabTitleSource {
        /// Renamed by the user.
        Manual = ["manual"],
        /// OSC 0/2 with `tab_title_explicit_prefix`.
        Explicit = ["explicit"],
        /// The shell or program's own title.
        Shell = ["shell", "app", "terminal"],
        /// `tab_title_fallback`.
        Fallback = ["fallback", "default"],
    } default Shell
}

config_enum! {
    TabTitleMode {
        Smart = ["smart"],
        Shell = ["shell"],
        Explicit = ["explicit"],
        Static = ["static"],
    } default Smart
}

config_enum! {
    /// When tabs show their close button.
    TabCloseVisibility {
        ActiveHover = ["active_hover", "activehover", "active+hover"],
        Hover = ["hover"],
        Always = ["always"],
    } default Hover
}

config_enum! {
    TabWidthMode {
        Stable = ["stable"],
        ActiveGrow = ["active_grow", "activegrow", "active-grow"],
        Uniform = ["uniform", "fixed", "equal"],
        ActiveGrowSticky = ["active_grow_sticky", "activegrowsticky", "active-grow-sticky"],
    } default Uniform
}

config_enum! {
    TabBarPosition {
        Top = ["top"],
        /// A sidebar on the right.
        Right = ["right"],
    } default Top
}

config_enum! {
    /// Native: macOS window tabs (the WinUI tab strip on Windows); custom: Termy's own strip.
    TabStyle {
        Native = ["native"],
        Custom = ["custom"],
    } default Native
}

config_enum! {
    /// How the panes without focus step back: their text fades towards the background, their
    /// own backgrounds a little, and with `cinematic` their colour drains; the focused pane gets
    /// a faint ring.
    PaneFocusEffect {
        Off = ["off", "none"],
        SoftSpotlight = ["soft_spotlight", "softspotlight", "soft-spotlight", "spotlight"],
        Cinematic = ["cinematic"],
        Minimal = ["minimal"],
    } default SoftSpotlight
}

config_enum! {
    ScrollbarVisibility {
        Off = ["off"],
        Always = ["always"],
        OnScroll = ["on_scroll", "onscroll"],
    } default OnScroll
}

config_enum! {
    ScrollbarStyle {
        Neutral = ["neutral"],
        MutedTheme = ["muted_theme", "mutedtheme"],
        Theme = ["theme"],
    } default Neutral
}

config_enum! {
    /// The directory a session starts in when `working_dir` is unset and no window gave one.
    WorkingDirFallback {
        Home = ["home", "user"],
        /// Termy's own working directory.
        Process = ["process", "cwd"],
    } default Process
}

/// Termy has always started in the home directory on macOS and Windows, and where it was
/// started from on Linux.
pub const DEFAULT_WORKING_DIR_FALLBACK: WorkingDirFallback =
    if cfg!(any(target_os = "macos", windows)) {
        WorkingDirFallback::Home
    } else {
        WorkingDirFallback::Process
    };

config_enum! {
    /// The shell new sessions run on Windows when `program` is unset.
    WindowsShell {
        /// `%COMSPEC%`.
        Auto = ["auto", "automatic"],
        Cmd = ["cmd", "command_prompt", "commandprompt"],
        PowerShell = ["powershell", "power_shell", "windows_powershell", "ps"],
        PowerShellCore = [
            "pwsh", "powershell_core", "powershellcore", "powershell_7", "powershell-7",
            "powershell7", "power_shell_7", "power_shell_core"
        ],
        GitBash = ["git_bash", "gitbash", "git-bash", "bash"],
    } default Auto
}

impl WindowsShell {
    /// The program this preset runs; `None` for `Auto`.
    pub fn program(self) -> Option<&'static str> {
        match self {
            WindowsShell::Auto => None,
            WindowsShell::Cmd => Some("cmd.exe"),
            WindowsShell::PowerShell => Some("powershell.exe"),
            WindowsShell::PowerShellCore => Some("pwsh.exe"),
            WindowsShell::GitBash => Some(r"C:\Program Files\Git\bin\bash.exe"),
        }
    }
}

config_enum! {
    /// `TERM_PROGRAM`: `ghostty` turns on features programs reserve for Ghostty (Claude Code's
    /// progress bar); `termy` names Termy (neofetch and the like).
    TermProgram {
        Termy = ["termy"],
        Ghostty = ["ghostty"],
    } default Ghostty
}

/// `[mouse]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MouseConfig {
    /// Lines per wheel notch, 0.1–1000.
    pub scroll_multiplier: f32,
}

impl Default for MouseConfig {
    fn default() -> Self {
        MouseConfig {
            scroll_multiplier: 3.0,
        }
    }
}

/// Keys from Termy's previous config that parse but do nothing yet, by section. Setting one
/// warns once.
pub const NOT_SUPPORTED: &[(&str, &str)] = &[
    ("general", "multiplexer_enabled"),
    ("general", "tmux_enabled"),
    ("general", "tmux_persistence"),
    ("general", "tmux_exclusive"),
    ("general", "tmux_binary"),
    ("general", "tmux_command_prefix"),
    ("general", "tmux_show_active_pane_border"),
    ("general", "native_tab_persistence"),
    ("general", "native_layout_autosave"),
    ("general", "native_buffer_persistence"),
    ("general", "onboarding_complete"),
    ("general", "command_palette_show_keybinds"),
    ("general", "inspector_height"),
    ("general", "app_icon"),
];

/// `[links]`: URLs and file paths found in plain text, underlined while the open modifier is
/// held and opened by clicking them with it.
#[derive(Clone, Debug, PartialEq)]
pub struct LinksConfig {
    pub detect_urls: bool,
    /// Only paths that exist are underlined.
    pub detect_paths: bool,
    /// Also opens OSC 8 hyperlinks.
    pub open_modifier: OpenModifier,
    pub file_opener: FileOpener,
    /// The editor command for `file_opener = "editor"`, `{path}`, `{line}` and `{col}`
    /// replaced in individual arguments (`code -g {path}:{line}:{col}`). Quotes group
    /// arguments; no shell expansion. Empty: `$VISUAL` or `$EDITOR` in a new tab.
    pub editor: String,
}

impl Default for LinksConfig {
    fn default() -> Self {
        LinksConfig {
            detect_urls: true,
            detect_paths: true,
            open_modifier: DEFAULT_OPEN_MODIFIER,
            file_opener: FileOpener::Default,
            editor: String::new(),
        }
    }
}

config_enum! {
    /// The modifier that underlines links and opens them on click.
    OpenModifier {
        /// ⌘ on macOS, the Super (Windows) key elsewhere.
        Cmd = ["cmd", "command", "super"],
        Ctrl = ["ctrl", "control"],
        Alt = ["alt", "option"],
    } default Ctrl
}

pub const DEFAULT_OPEN_MODIFIER: OpenModifier = if cfg!(target_os = "macos") {
    OpenModifier::Cmd
} else {
    OpenModifier::Ctrl
};

config_enum! {
    /// What opens a file path: the system's app for it, or `[links] editor` at the line.
    FileOpener {
        Default = ["default", "system"],
        Editor = ["editor"],
    } default Default
}
