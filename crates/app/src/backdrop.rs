//! The window's backdrop (`[window] translucent`, `opacity`): the platform's blur of the
//! desktop behind the window under a frost of the theme's background, else the solid
//! background, and the light or dark appearance the system material takes from the theme.
//!
//! macOS puts its vibrancy (`El::system_material`) under the whole window; Windows 11 asks
//! for Acrylic and Linux for the Wayland compositor's blur (`WindowBackdrop`), which Rune
//! grants only where the system has it, so X11 and older Windows stay solid.

use rune::{ColorScheme, Cx, WindowBackdrop};
use termy_engine::config::{Theme, WindowConfig};
use termy_engine::{Config, Rgb};

use crate::app::Term;

/// How much of the theme's background covers a blur the system tints (macOS, Windows).
const FROST: f32 = 0.30;
/// How much covers Wayland's blur, which comes untinted.
const FROST_UNTINTED: f32 = 0.50;

/// What blurs the desktop behind the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Blur {
    None,
    /// A system material with its own light or dark tint.
    Tinted,
    /// The compositor's blur alone.
    Untinted,
}

/// The whole-window backdrop to ask `os` (`std::env::consts::OS`) for: macOS draws its own
/// under the view instead.
pub fn requested(window: &WindowConfig, os: &str) -> WindowBackdrop {
    match os {
        _ if !translucent(window) => WindowBackdrop::None,
        "macos" => WindowBackdrop::None,
        "windows" => WindowBackdrop::Acrylic,
        _ => WindowBackdrop::Blur,
    }
}

/// Whether the window starts transparent: see-through by `opacity`, or over macOS vibrancy.
/// Rune makes it transparent itself where Windows or Wayland grant the requested backdrop.
pub fn transparent(window: &WindowConfig, os: &str) -> bool {
    window.opacity < 1.0 || (translucent(window) && os == "macos")
}

/// The blur behind the window this frame.
pub fn blur(window: &WindowConfig, cx: &Cx<Term>) -> Blur {
    if !translucent(window) || rune::is_headless() || cx.system_reduced_transparency() {
        return Blur::None;
    }
    if cfg!(target_os = "macos") {
        return Blur::Tinted;
    }
    match cx.window_backdrop() {
        WindowBackdrop::Blur => Blur::Untinted,
        b if b.is_active() => Blur::Tinted,
        _ => Blur::None,
    }
}

/// `translucent`, or the previous Termy's `blur` (`background_blur`), which asks for the same.
fn translucent(window: &WindowConfig) -> bool {
    window.translucent || window.blur
}

/// The alpha of the window's background over `blur`: the frost, or `opacity` when it is
/// below 1; with nothing blurring, `opacity`.
pub fn alpha(blur: Blur, opacity: f32) -> f32 {
    let opacity = opacity.clamp(0.0, 1.0);
    match blur {
        Blur::None => opacity,
        _ if opacity < 1.0 => opacity,
        Blur::Tinted => FROST,
        Blur::Untinted => FROST_UNTINTED,
    }
}

/// The appearance the window's material and frame take: the system's when the theme follows
/// it, else the theme background's.
pub fn scheme(config: &Config) -> ColorScheme {
    match config.light_theme {
        Some(_) => ColorScheme::System,
        None if dark(&config.theme) => ColorScheme::Dark,
        None => ColorScheme::Light,
    }
}

/// The theme's background is dark (relative luminance under a half).
pub fn dark(theme: &Theme) -> bool {
    let Rgb { r, g, b } = theme.background;
    0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b) < 127.5
}

impl Term {
    /// Brings the window's backdrop, transparency and appearance in line with the config.
    pub fn apply_backdrop(&self) {
        let Some(window) = &self.window else {
            return;
        };
        let os = std::env::consts::OS;
        window.set_color_scheme(scheme(&self.config));
        window.set_window_backdrop(requested(&self.config.window, os));
        if transparent(&self.config.window, os) {
            window.set_transparent(true);
        } else if requested(&self.config.window, os) == WindowBackdrop::None {
            window.set_transparent(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(translucent: bool, opacity: f32) -> WindowConfig {
        WindowConfig {
            translucent,
            opacity,
            ..Config::default().window
        }
    }

    #[test]
    fn each_platform_asks_for_its_own_blur() {
        let on = window(true, 1.0);
        assert_eq!(requested(&on, "macos"), WindowBackdrop::None);
        assert_eq!(requested(&on, "windows"), WindowBackdrop::Acrylic);
        assert_eq!(requested(&on, "linux"), WindowBackdrop::Blur);
        assert_eq!(
            requested(&window(false, 1.0), "windows"),
            WindowBackdrop::None
        );
        assert!(transparent(&on, "macos"));
        assert!(!transparent(&on, "linux"));
        assert!(!transparent(&window(false, 1.0), "macos"));
        assert!(transparent(&window(false, 0.8), "linux"));
    }

    #[test]
    fn the_window_is_opaque_unless_configured() {
        let defaults = Config::default().window;
        for os in ["macos", "windows", "linux"] {
            assert_eq!(requested(&defaults, os), WindowBackdrop::None, "{os}");
            assert!(!transparent(&defaults, os), "{os}");
        }
        let blur = WindowConfig {
            blur: true,
            ..defaults
        };
        assert!(
            transparent(&blur, "macos"),
            "the previous Termy's blur asks for it"
        );
    }

    #[test]
    fn the_frost_follows_the_blur_and_opacity() {
        assert_eq!(alpha(Blur::Tinted, 1.0), 0.30);
        assert_eq!(alpha(Blur::Untinted, 1.0), 0.50);
        assert_eq!(alpha(Blur::Tinted, 0.8), 0.8);
        assert_eq!(alpha(Blur::None, 1.0), 1.0);
        assert_eq!(alpha(Blur::None, 0.7), 0.7);
        assert_eq!(alpha(Blur::None, 3.0), 1.0);
    }

    #[test]
    fn the_appearance_follows_the_theme() {
        let mut config = Config::default();
        assert_eq!(scheme(&config), ColorScheme::Dark);
        config.theme.background = Rgb::new(0xfa, 0xf4, 0xed);
        assert_eq!(scheme(&config), ColorScheme::Light);
        config.light_theme = Some(config.theme);
        assert_eq!(scheme(&config), ColorScheme::System);
    }
}
