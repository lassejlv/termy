//! The band across the top of the window: where the tab row sits among the window's own
//! controls. On macOS the band is the titlebar (the traffic lights sit at its leading end, over
//! the full-size content view); on Windows, and on Linux where the compositor draws no frame,
//! Rune draws the caption buttons at its trailing end; under a server-drawn frame it is a plain
//! row below the system titlebar. The panes start below it, so nothing of the terminal is ever
//! drawn under the window's controls.

use termy_engine::config::TabBar;

/// Height of the band in points: the macOS titlebar with room for a tab label beside the
/// traffic lights.
pub const BAND: f32 = 36.0;
/// Where the traffic lights go in the band (the close button's top left): centred down the
/// band, AppKit's 16 pt in from the edge.
pub const LIGHTS: (f32, f32) = (16.0, (BAND - 14.0) / 2.0);
/// Space between the window's controls (or its edge) and the tabs.
pub const GAP: f32 = 8.0;

/// Whether the window is laid out as on macOS: on a Mac, or headless with `TERMY_CHROME=mac`.
pub fn mac() -> bool {
    static MAC: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *MAC.get_or_init(|| {
        cfg!(target_os = "macos") || std::env::var("TERMY_CHROME").is_ok_and(|v| v == "mac")
    })
}

/// What the window's frame does with the top of the window, as Rune reports it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Frame {
    /// The window draws its titlebar in the view (macOS, Windows, Linux without server
    /// decorations), with its controls over it.
    pub own_titlebar: bool,
    /// What the window's controls take at the leading and trailing ends of the titlebar.
    pub leading: f32,
    pub trailing: f32,
    /// What the revealed macOS full-screen menu bar and titlebar cover at the top.
    pub top: f32,
    pub full_screen: bool,
}

/// Where the band goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Band {
    /// Top of the band: below a revealed full-screen menu bar.
    pub top: f32,
    /// 0 when the window shows no band.
    pub height: f32,
    /// The tabs go between `left` and the window's width less `right`.
    pub left: f32,
    pub right: f32,
    /// Whether the band shows tabs; without, it carries the window's title.
    pub tabs: bool,
}

impl Band {
    /// Where the panes start.
    pub fn bottom(&self) -> f32 {
        self.top + self.height
    }
}

/// Whether the band shows the tabs with `tabs` open under `mode`.
pub fn shows_tabs(mode: TabBar, tabs: usize) -> bool {
    match mode {
        TabBar::Always => true,
        TabBar::Never => false,
        TabBar::Auto => tabs > 1,
    }
}

/// The band for `tabs` open tabs under `mode` in `frame`. `"auto"` shows the tabs with two or
/// more, `"always"` with one too, `"never"` not at all. Where the window draws its own
/// titlebar the band is always there for the window's controls: without tabs it carries the
/// window's title. In full screen, and under a server-drawn frame, it is a tab bar alone.
pub fn band(mode: TabBar, tabs: usize, frame: Frame) -> Band {
    let titlebar = frame.own_titlebar && !frame.full_screen;
    let shows_tabs = shows_tabs(mode, tabs);
    Band {
        top: frame.top,
        height: if titlebar || shows_tabs { BAND } else { 0.0 },
        left: frame.leading + GAP,
        right: frame.trailing + GAP,
        tabs: shows_tabs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// macOS, windowed: the traffic lights take 76 pt at the leading end.
    const MAC: Frame = Frame {
        own_titlebar: true,
        leading: 76.0,
        trailing: 0.0,
        top: 0.0,
        full_screen: false,
    };

    #[test]
    fn a_macos_titlebar_with_one_tab_is_a_plain_titlebar_and_tabs_come_with_the_second() {
        let b = band(TabBar::Auto, 1, MAC);
        assert_eq!((b.top, b.height, b.tabs), (0.0, BAND, false));
        assert_eq!(
            b.bottom(),
            BAND,
            "the panes still start below the traffic lights"
        );
        let b = band(TabBar::Auto, 2, MAC);
        assert_eq!((b.height, b.tabs), (BAND, true));
        assert!(b.left >= MAC.leading + GAP);
        assert!(band(TabBar::Always, 1, MAC).tabs);
    }

    #[test]
    fn the_traffic_lights_sit_inside_the_band() {
        let (x, y) = LIGHTS;
        assert!(x > 0.0 && y >= 0.0 && y + 14.0 <= BAND);
        let trailing = x + 2.0 * 23.0 + 14.0;
        assert!(
            band(
                TabBar::Auto,
                3,
                Frame {
                    leading: trailing,
                    ..MAC
                }
            )
            .left
                > trailing
        );
    }

    #[test]
    fn never_keeps_the_titlebar_for_the_traffic_lights_but_drops_the_tabs() {
        let b = band(TabBar::Never, 4, MAC);
        assert_eq!((b.height, b.tabs), (BAND, false));
        assert_eq!(b.bottom(), BAND);
    }

    #[test]
    fn full_screen_hides_a_single_tab_and_clears_a_revealed_menu_bar() {
        let full = Frame {
            leading: 0.0,
            full_screen: true,
            top: 24.0,
            ..MAC
        };
        let one = band(TabBar::Auto, 1, full);
        assert_eq!((one.height, one.bottom()), (0.0, 24.0));
        let two = band(TabBar::Auto, 2, full);
        assert_eq!((two.top, two.height, two.left), (24.0, BAND, GAP));
        assert_eq!(band(TabBar::Never, 2, full).bottom(), 24.0);
    }

    #[test]
    fn a_server_drawn_frame_shows_the_bar_with_two_tabs_or_when_asked() {
        let native = Frame::default();
        assert_eq!(band(TabBar::Auto, 1, native).height, 0.0);
        assert_eq!(band(TabBar::Auto, 2, native).height, BAND);
        assert_eq!(band(TabBar::Always, 1, native).height, BAND);
        assert_eq!(band(TabBar::Never, 5, native).height, 0.0);
    }

    #[test]
    fn caption_buttons_at_the_trailing_end_keep_the_tabs_clear() {
        let csd = Frame {
            own_titlebar: true,
            trailing: 138.0,
            ..Frame::default()
        };
        let b = band(TabBar::Auto, 2, csd);
        assert_eq!((b.height, b.left, b.right), (BAND, GAP, 138.0 + GAP));
        assert!(
            !band(TabBar::Auto, 1, csd).tabs,
            "one tab: the window's title"
        );
    }
}
