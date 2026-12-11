//! Where each window was, remembered between launches: its frame, scale and whether it was
//! maximized or full screen. Windows take slots in the order they open (the first window
//! slot 0, then the lowest slot no open window holds), so the first window of a launch opens
//! where the first window of the last one closed. A placement is checked against the displays
//! there are now: one no longer on any display moves to the primary display, and one larger
//! than its display shrinks to fit. The file (`windows` in the state folder) is written a
//! second after the last move and when a window closes, never on every step of a drag.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rune::{Display, WindowPlacement};

/// The least of a saved frame that must stay on a display, in physical pixels, for it to keep
/// its position.
const VISIBLE: i64 = 64;
/// How long after the last move the placements are written.
const SETTLE: Duration = Duration::from_secs(1);

/// A window's place as saved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Saved {
    /// The frame's top-left, in physical desktop pixels.
    pub position: (i32, i32),
    /// The content's size, in physical pixels.
    pub size: (u32, u32),
    pub scale: f64,
    pub maximized: bool,
    pub full_screen: bool,
}

impl Saved {
    pub fn from_placement(p: &WindowPlacement) -> Saved {
        let (position, size) = match p.restore {
            Some(frame) if p.maximized => frame,
            _ => (p.position, p.content_size),
        };
        Saved {
            position,
            size,
            scale: p.scale,
            maximized: p.maximized,
            full_screen: p.full_screen,
        }
    }

    pub fn placement(&self) -> WindowPlacement {
        WindowPlacement {
            position: self.position,
            content_position: self.position,
            content_size: self.size,
            scale: self.scale,
            maximized: self.maximized,
            full_screen: self.full_screen,
            ..WindowPlacement::default()
        }
    }

    /// One line of the file: `x y width height scale maximized full_screen`.
    fn line(&self) -> String {
        let (x, y) = self.position;
        let (w, h) = self.size;
        let flag = |b| if b { 1 } else { 0 };
        format!(
            "{x} {y} {w} {h} {} {} {}",
            self.scale,
            flag(self.maximized),
            flag(self.full_screen)
        )
    }

    fn parse(line: &str) -> Option<Saved> {
        let mut f = line.split_ascii_whitespace();
        let mut next = || f.next();
        let saved = Saved {
            position: (next()?.parse().ok()?, next()?.parse().ok()?),
            size: (next()?.parse().ok()?, next()?.parse().ok()?),
            scale: next()?
                .parse()
                .ok()
                .filter(|s: &f64| s.is_finite() && *s > 0.0)?,
            maximized: next()? == "1",
            full_screen: next()? == "1",
        };
        (saved.size.0 > 0 && saved.size.1 > 0).then_some(saved)
    }

    /// This placement on `displays` as they are now: kept where at least `VISIBLE` pixels of
    /// it each way are on a display, else centred on the primary one; never larger than the
    /// display it ends up on. Unchanged when no display is known.
    pub fn fit(&self, displays: &[Display]) -> Saved {
        let overlap = |d: &Display| {
            let (x, y) = (i64::from(self.position.0), i64::from(self.position.1));
            let (w, h) = (i64::from(self.size.0), i64::from(self.size.1));
            let (dx, dy) = (i64::from(d.position.0), i64::from(d.position.1));
            let (dw, dh) = (i64::from(d.size.0), i64::from(d.size.1));
            let across = (x + w).min(dx + dw) - x.max(dx);
            let down = (y + h).min(dy + dh) - y.max(dy);
            (across >= VISIBLE.min(w) && down >= VISIBLE.min(h)).then_some(across * down)
        };
        let on = displays
            .iter()
            .filter_map(|d| Some((overlap(d)?, d)))
            .max_by_key(|&(area, _)| area)
            .map(|(_, d)| d);
        let Some(display) = on.or_else(|| displays.iter().find(|d| d.primary).or(displays.first()))
        else {
            return *self;
        };
        let size = (
            self.size.0.min(display.size.0),
            self.size.1.min(display.size.1),
        );
        let position = if on.is_some() {
            self.position
        } else {
            let centre = |at: i32, room: u32, len: u32| at + (room.saturating_sub(len) / 2) as i32;
            (
                centre(display.position.0, display.size.0, size.0),
                centre(display.position.1, display.size.1, size.1),
            )
        };
        Saved {
            position,
            size,
            ..*self
        }
    }
}

/// The file's lines as slots; a line that doesn't read is an empty slot.
pub fn parse(text: &str) -> Vec<Option<Saved>> {
    text.lines().map(Saved::parse).collect()
}

pub fn format(slots: &[Option<Saved>]) -> String {
    slots
        .iter()
        .map(|s| s.map_or_else(|| "-".to_owned(), |s| s.line()) + "\n")
        .collect()
}

/// Every window's slot and the placements saved for them.
struct Slots {
    saved: Vec<Option<Saved>>,
    /// The key of the open window holding each slot.
    holders: Vec<Option<String>>,
    loaded: bool,
    /// Changed since the last write, at this moment.
    dirty: Option<Instant>,
}

static SLOTS: Mutex<Slots> = Mutex::new(Slots {
    saved: Vec::new(),
    holders: Vec::new(),
    loaded: false,
    dirty: None,
});

fn path() -> Option<PathBuf> {
    super::Dirs::get().map(|d| d.state.join("windows"))
}

fn slots() -> std::sync::MutexGuard<'static, Slots> {
    let mut slots = SLOTS.lock().unwrap_or_else(|e| e.into_inner());
    if !slots.loaded {
        slots.loaded = true;
        if let Some(text) = path().and_then(|p| std::fs::read_to_string(p).ok()) {
            slots.saved = parse(&text);
        }
    }
    slots
}

/// Gives window `key` the lowest free slot; the placement saved there, fitted to the displays
/// there are now, if any.
pub fn claim(key: &str) -> Option<WindowPlacement> {
    let mut slots = slots();
    let slot = match slots.holders.iter().position(Option::is_none) {
        Some(free) => free,
        None => {
            slots.holders.push(None);
            slots.holders.len() - 1
        }
    };
    slots.holders[slot] = Some(key.to_owned());
    let saved = slots.saved.get(slot).copied().flatten()?;
    Some(saved.fit(&rune::displays()).placement())
}

/// Window `key` is now at `placement`. Returns whether that changed what is saved.
pub fn moved(key: &str, placement: &WindowPlacement) -> bool {
    if placement.minimized || placement.content_size.0 == 0 || placement.content_size.1 == 0 {
        return false;
    }
    let mut slots = slots();
    let Some(slot) = slots.holders.iter().position(|h| h.as_deref() == Some(key)) else {
        return false;
    };
    if slots.saved.len() <= slot {
        slots.saved.resize(slot + 1, None);
    }
    let saved = Some(Saved::from_placement(placement));
    if slots.saved[slot] == saved {
        return false;
    }
    slots.saved[slot] = saved;
    slots.dirty = Some(Instant::now());
    true
}

/// Window `key` closed: its slot is free for the next window, its placement stays saved.
pub fn release(key: &str) {
    let mut slots = slots();
    if let Some(h) = slots.holders.iter_mut().find(|h| h.as_deref() == Some(key)) {
        *h = None;
    }
}

/// Writes the placements once a second has passed since the last change.
pub fn flush_settled() {
    let settled = SLOTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .dirty
        .is_some_and(|at| at.elapsed() >= SETTLE);
    if settled {
        flush();
    }
}

/// Writes the placements if any changed since the last write.
pub fn flush() {
    let mut slots = slots();
    if slots.dirty.take().is_none() {
        return;
    }
    let text = format(&slots.saved);
    drop(slots);
    if let Some(path) = path()
        && let Err(err) = super::write_atomic(&path, &text)
    {
        eprintln!("termy: could not save window placement: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(position: (i32, i32), size: (u32, u32), primary: bool) -> Display {
        Display {
            id: None,
            name: None,
            position,
            size,
            scale: 2.0,
            primary,
        }
    }

    fn saved(position: (i32, i32), size: (u32, u32)) -> Saved {
        Saved {
            position,
            size,
            scale: 2.0,
            maximized: false,
            full_screen: false,
        }
    }

    #[test]
    fn the_file_round_trips_and_skips_bad_lines() {
        let slots = vec![
            Some(Saved {
                maximized: true,
                ..saved((-1440, 25), (2600, 1600))
            }),
            None,
            Some(Saved {
                full_screen: true,
                scale: 1.5,
                ..saved((10, 20), (800, 600))
            }),
        ];
        let text = format(&slots);
        assert_eq!(text, "-1440 25 2600 1600 2 1 0\n-\n10 20 800 600 1.5 0 1\n");
        assert_eq!(parse(&text), slots);
        assert_eq!(
            parse("garbage\n1 2 0 600 1 0 0\n1 2 3 4 NaN 0 0\n1 2 3\n"),
            vec![None; 4]
        );
    }

    #[test]
    fn a_placement_on_a_display_stays() {
        let displays = [
            display((0, 0), (3024, 1964), true),
            display((3024, 0), (2560, 1440), false),
        ];
        let s = saved((3200, 100), (1600, 1000));
        assert_eq!(s.fit(&displays), s);
        let partly = saved((-1500, 100), (1600, 1000));
        assert_eq!(partly.fit(&displays), partly, "100 px still show");
    }

    #[test]
    fn a_placement_off_every_display_moves_to_the_primary_one() {
        let displays = [
            display((0, 0), (1920, 1080), false),
            display((1920, 0), (2560, 1440), true),
        ];
        let gone = saved((6000, 200), (1600, 1000));
        let fitted = gone.fit(&displays);
        assert_eq!(fitted.position, (1920 + 480, 220));
        assert_eq!(fitted.size, (1600, 1000));
        let sliver = saved((1900, 1060), (800, 600));
        assert_eq!(
            sliver.fit(&displays[..1]).position,
            (560, 240),
            "20 px left on screen isn't enough"
        );
    }

    #[test]
    fn a_placement_larger_than_its_display_shrinks() {
        let displays = [display((0, 0), (1280, 800), true)];
        let big = saved((0, 0), (2600, 1600));
        assert_eq!(big.fit(&displays).size, (1280, 800));
        assert_eq!(big.fit(&[]), big, "no displays known: unchanged");
    }

    #[test]
    fn a_maximized_window_saves_the_frame_it_restores_to() {
        let p = WindowPlacement {
            position: (0, 0),
            content_size: (2560, 1400),
            scale: 1.0,
            maximized: true,
            restore: Some(((100, 80), (1200, 800))),
            ..WindowPlacement::default()
        };
        let s = Saved::from_placement(&p);
        assert_eq!(
            (s.position, s.size, s.maximized),
            ((100, 80), (1200, 800), true)
        );
        let back = s.placement();
        assert!(back.maximized && !back.full_screen);
        assert_eq!(back.content_size, (1200, 800));
    }
}
