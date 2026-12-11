//! A one-use layout for a normal launch, never a terminal snapshot.

mod cwd;
mod file;
mod format;
#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::path::PathBuf;

use rune::Tx;
use termy_engine::Config;

use crate::actions::FONT_SIZES;
use crate::app::{self, Term};
use crate::layout::{Node, PaneId};
use crate::metrics::Metrics;
use crate::pane::Pane;
use crate::platform::{Dirs, launch};
use crate::tabs::Tab;

const MAX_BYTES: usize = 256 * 1024;
const MAX_WINDOWS: usize = 8;
const MAX_PANES: usize = 64;
const MAX_DEPTH: usize = 16;

pub struct Window {
    active: usize,
    tabs: Vec<SavedTab>,
}

struct SavedTab {
    name: Option<String>,
    zoomed: bool,
    focus: PaneId,
    root: Node,
    panes: Vec<SavedPane>,
}

struct SavedPane {
    id: PaneId,
    zoom: f32,
    cwd: Option<PathBuf>,
}

impl Window {
    pub fn apply(self, term: &mut Term) {
        term.tabs.clear();
        term.next_id = 1;
        for saved in self.tabs {
            let mut panes = saved.panes.into_iter().map(|p| {
                let mut pane = Pane::new(p.id, p.cwd, &term.metrics);
                let base = term.config.font.size;
                let size = (base + p.zoom).clamp(*FONT_SIZES.start(), *FONT_SIZES.end());
                if size != base {
                    pane.zoom = size - base;
                    pane.user_zoom = pane.zoom;
                    pane.metrics = Metrics::measure_at(&term.config, size, term.scale);
                }
                pane
            });
            let mut tab = Tab::new(panes.next().expect("a validated layout has a leaf"));
            tab.panes.extend(panes);
            term.next_id += tab.panes.len() as PaneId;
            tab.root = saved.root;
            tab.name = saved.name;
            tab.focus = saved.focus;
            tab.zoomed = saved.zoomed;
            term.tabs.push(tab);
        }
        term.active = self.active;
    }
}

struct Restore {
    path: PathBuf,
    others: Vec<Window>,
    output: Option<format::Writer>,
}

thread_local! {
    static RESTORE: RefCell<Option<Restore>> = const { RefCell::new(None) };
}

pub fn begin(config: &Config, headless: bool, args: &[String]) -> Option<Window> {
    if headless || !args.is_empty() || !config.general.native_tab_persistence {
        return None;
    }
    let path = Dirs::get()?.state.join("restore").join("layout");
    let mut windows = file::consume(&path)
        .and_then(|text| format::parse(&text))
        .unwrap_or_default()
        .into_iter();
    let first = windows.next();
    RESTORE.set(Some(Restore {
        path,
        others: windows.collect(),
        output: Some(format::Writer::default()),
    }));
    first
}

pub fn open_others(config: &Config, tx: &mut Tx) {
    let others =
        RESTORE.with_borrow_mut(|state| state.as_mut().map(|s| std::mem::take(&mut s.others)));
    for window in others.into_iter().flatten() {
        tx.instant();
        launch::open_app(app::app(config.clone(), None, vec![], None, Some(window)));
    }
}

pub fn capture(term: &Term) {
    if term.closed {
        return;
    }
    RESTORE.with_borrow_mut(|state| {
        if let Some(s) = state
            && let Some(output) = &mut s.output
            && (!term.config.general.native_tab_persistence || output.window(term).is_none())
        {
            s.output = None;
        }
    });
}

pub fn finish() {
    if let Some(state) = RESTORE.take()
        && let Some(text) = state.output.and_then(format::Writer::finish)
        && let Err(e) = file::write(&state.path, &text)
    {
        eprintln!("termy: could not save window layout: {e}");
    }
}
