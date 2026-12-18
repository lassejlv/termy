//! The pane focus effect (`[window] pane_focus_effect`, `pane_focus_strength`), Termy's previous
//! four styles: with several panes on screen, the panes without the keyboard step back (their
//! text moves towards the background, their cells' own backgrounds a little, and under
//! `cinematic` their colour drains). Each style's amounts are the previous Termy's, scaled by
//! the strength (0 to 2). The previous Termy's ring round the focused pane is left out: its top
//! edge drew a line under the tab row.

use termy_engine::Rgb;
use termy_engine::config::{PaneFocusEffect, WindowConfig};

use crate::colors::mix;

/// How a pane without the keyboard steps back: how far its text and its cells' backgrounds
/// move towards the pane's background, and how much colour drains from both.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fade {
    pub text: f32,
    pub background: f32,
    pub drain: f32,
}

/// A style's amounts at strength 1: text, backgrounds, colour drained.
fn preset(effect: PaneFocusEffect) -> Option<[f32; 3]> {
    match effect {
        PaneFocusEffect::Off => None,
        PaneFocusEffect::SoftSpotlight => Some([0.36, 0.12, 0.0]),
        PaneFocusEffect::Cinematic => Some([0.52, 0.18, 0.34]),
        PaneFocusEffect::Minimal => Some([0.22, 0.08, 0.0]),
    }
}

/// How a pane without the keyboard steps back; none when the effect is off or has no strength.
pub fn fade(window: &WindowConfig) -> Option<Fade> {
    let k = window.pane_focus_strength.clamp(0.0, 2.0);
    let amounts = preset(window.pane_focus_effect).filter(|_| k > f32::EPSILON)?;
    let [text, background, drain] = amounts.map(|v| (v * k).min(1.0));
    Some(Fade {
        text,
        background,
        drain,
    })
}

impl Fade {
    /// Text colour `c` stepped back over background `to`.
    pub fn text(&self, c: Rgb, to: Rgb) -> Rgb {
        drain(mix(c, to, self.text), self.drain)
    }

    /// A cell's own background `c` stepped back over the pane's background `to`, which stays.
    pub fn background(&self, c: Rgb, to: Rgb) -> Rgb {
        if c == to {
            return c;
        }
        drain(mix(c, to, self.background), self.drain)
    }

    /// The fade as part of a row's cache key.
    pub fn key(&self) -> u64 {
        let q = |v: f32| (v * 65535.0) as u64;
        q(self.text) | q(self.background) << 16 | q(self.drain) << 32 | 1 << 52
    }
}

/// `c` moved `amount` of the way to the grey of its luminance.
fn drain(c: Rgb, amount: f32) -> Rgb {
    if amount <= f32::EPSILON {
        return c;
    }
    let y = 0.2126 * f32::from(c.r) + 0.7152 * f32::from(c.g) + 0.0722 * f32::from(c.b);
    let grey = y.round() as u8;
    mix(c, Rgb::new(grey, grey, grey), amount)
}

#[cfg(test)]
mod tests {
    use termy_engine::Config;

    use super::*;

    fn window(effect: PaneFocusEffect, strength: f32) -> WindowConfig {
        WindowConfig {
            pane_focus_effect: effect,
            pane_focus_strength: strength,
            ..Config::default().window
        }
    }

    #[test]
    fn the_styles_scale_with_the_strength_and_off_fades_nothing() {
        assert_eq!(fade(&window(PaneFocusEffect::Off, 1.0)), None);
        assert_eq!(fade(&window(PaneFocusEffect::Minimal, 0.0)), None);
        let soft = fade(&window(PaneFocusEffect::SoftSpotlight, 0.6)).unwrap();
        assert!((soft.text - 0.216).abs() < 1e-6 && soft.drain == 0.0);
        let cinema = fade(&window(PaneFocusEffect::Cinematic, 1.0)).unwrap();
        assert!(cinema.text > soft.text && cinema.drain > 0.0);
        let strong = fade(&window(PaneFocusEffect::Cinematic, 5.0)).unwrap();
        assert_eq!(
            strong.text, 1.0,
            "the strength stops at 2 and the amounts at 1"
        );
    }

    #[test]
    fn text_moves_towards_the_background_and_cinematic_drains_colour() {
        let (black, red) = (Rgb::new(0, 0, 0), Rgb::new(200, 0, 0));
        let soft = fade(&window(PaneFocusEffect::SoftSpotlight, 1.0)).unwrap();
        assert_eq!(soft.text(red, black), Rgb::new(128, 0, 0));
        assert_eq!(
            soft.background(black, black),
            black,
            "the pane's background stays"
        );
        let cinema = fade(&window(PaneFocusEffect::Cinematic, 1.0)).unwrap();
        let drained = cinema.text(red, black);
        assert!(drained.g > 0 && drained.r < 128, "{drained:?}");
    }
}
