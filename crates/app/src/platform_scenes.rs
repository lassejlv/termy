//! Scenes for headless renders of the platform features (`--scene NAME`).

use termy_engine::Point;
use termy_engine::config::ScrollbarVisibility;

use crate::app::{Term, View};
use crate::debug::{Meter, Sample};
use crate::links::{Link, Target};
use crate::scenes::ls;
use crate::updates::{Found, Notice, Release, Version};

/// A newer release waiting in the corner over `ls`.
pub fn update(s: &mut Term) {
    s.show(ls().as_bytes());
    s.extras.update = Some(Notice {
        found: Found::Newer(Release {
            tag: "v0.2.0".into(),
            version: Version::parse("0.2.0").expect("a version"),
            page: "https://github.com/lassejlv/termy/releases/tag/v0.2.0".into(),
            download: None,
            manifest: None,
            files: Vec::new(),
        }),
        since: 0.0,
    });
}

/// A newer release in place, waiting for a restart.
pub fn update_ready(s: &mut Term) {
    s.show(ls().as_bytes());
    s.extras.update = Some(Notice {
        found: Found::Ready(Release {
            tag: "v1.5.0-alpha.2".into(),
            version: Version::parse("1.5.0-alpha.2").expect("a version"),
            page: "https://github.com/lassejlv/termy/releases/tag/v1.5.0-alpha.2".into(),
            download: None,
            manifest: None,
            files: Vec::new(),
        }),
        since: 0.0,
    });
}

/// The answer to `check_for_updates` when there is nothing newer.
pub fn update_latest(s: &mut Term) {
    s.show(ls().as_bytes());
    s.extras.update = Some(Notice {
        found: Found::Latest,
        since: 0.0,
    });
}

/// The theme picker over `ls`, the theme in use first.
pub fn themes(s: &mut Term) {
    s.show(ls().as_bytes());
    s.switch_theme();
}

/// The debug overlay with typical figures.
pub fn debug(s: &mut Term) {
    s.show(ls().as_bytes());
    s.config.general.show_debug_overlay = true;
    let mut meter = Meter::default();
    meter.sample = Sample {
        fps: 60.0,
        frame_ms: 1.4,
        worst_ms: 3.1,
        cpu: 2.6,
        memory: Some(186 * 1_048_576),
    };
    s.extras.meter = Some(meter);
}

/// The link preview over a URL in `links`, the open modifier held.
pub fn link_preview(s: &mut Term) {
    s.show(crate::scenes::links().as_bytes());
    let pane = s.pane_mut();
    pane.links.held = true;
    pane.pointer.hovered = Some((12, 2));
    pane.links.link = Some(Link {
        start: Point { line: 2, col: 4 },
        end: Point { line: 2, col: 60 },
        target: Target::Url(
            "https://github.com/lassejlv/termy/pull/489/files#diff-architecture".into(),
        ),
    });
}

/// Scrolled back in a long log with the scrollbar showing.
pub fn scrollbar(s: &mut Term) {
    let mut out = String::new();
    for i in 1..=300 {
        out.push_str(&format!(
            "\x1b[90m{i:>4}\x1b[0m  line {i} of the build log\r\n"
        ));
    }
    s.show(out.as_bytes());
    s.config.window.scrollbar_visibility = ScrollbarVisibility::Always;
    s.refresh(View::By(120), false);
}
