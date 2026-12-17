//! Tabs and the panes in them: opening, switching, moving and closing tabs; splitting,
//! focusing, resizing, evening out, zooming and closing panes; asking before closing a pane
//! a program other than the shell runs in; and laying the current tab's panes out.

use rune::Tx;
use termy_engine::config::Side;
use termy_engine::encode_focus;
use termy_server::TabAction;

use crate::app::{Term, View};
use crate::layout::{Axis, Divider, Node, PaneId, Rect, neighbor};
use crate::pane::Pane;

/// How far a resize binding moves a divider, in cells.
const RESIZE_CELLS: f32 = 4.0;

pub struct Tab {
    /// The founding pane's unique ID, retained even after that pane exits.
    pub(crate) id: PaneId,
    pub panes: Vec<Pane>,
    pub root: Node,
    pub focus: PaneId,
    /// The focused pane fills the tab; the others wait off screen.
    pub zoomed: bool,
    /// The dividers between the panes on screen, at the last layout.
    pub dividers: Vec<Divider>,
    /// It has been the current tab: under `tab_width_mode = "active_grow_sticky"` it keeps the
    /// width it grew to.
    pub grown: bool,
    /// A program in it asked for attention (a notification, the bell) while it wasn't being
    /// viewed: its tab is marked until it is.
    pub attention: bool,
    /// The name it was given (`rename_tab`), and the field while it is being given one.
    pub name: Option<String>,
    pub rename: Option<rune::TextEdit>,
}

impl Tab {
    pub fn new(pane: Pane) -> Tab {
        Tab {
            id: pane.id,
            focus: pane.id,
            root: Node::Pane(pane.id),
            panes: vec![pane],
            zoomed: false,
            dividers: Vec::new(),
            grown: false,
            attention: false,
            name: None,
            rename: None,
        }
    }

    pub fn pane(&self, id: PaneId) -> Option<&Pane> {
        self.panes.iter().find(|p| p.id == id)
    }

    pub fn pane_mut(&mut self, id: PaneId) -> Option<&mut Pane> {
        self.panes.iter_mut().find(|p| p.id == id)
    }

    pub fn focused(&self) -> &Pane {
        self.pane(self.focus).unwrap_or(&self.panes[0])
    }

    /// Whether the tab shows the focused pane alone.
    pub fn zoomed(&self) -> bool {
        self.zoomed && self.panes.len() > 1
    }

    /// The panes on screen: the focused one alone while zoomed.
    pub fn visible(&self) -> impl Iterator<Item = &Pane> {
        let (zoomed, focus) = (self.zoomed(), self.focus);
        self.panes.iter().filter(move |p| !zoomed || p.id == focus)
    }

    /// The panes in layout order.
    fn order(&self) -> Vec<PaneId> {
        let mut out = Vec::new();
        self.root.panes(&mut out);
        out
    }
}

/// How far a press on a tab moves before it is a drag, in points.
const DRAG_SLOP: f32 = 4.0;
/// Space between tabs in the tab row, in points.
pub const TAB_GAP: f32 = 2.0;

/// A tab being dragged along the tab row.
pub struct TabDrag {
    pub id: u32,
    /// It moved past the slop: it follows the pointer.
    pub moved: bool,
}

/// What a close waits for the user to confirm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Closing {
    Pane(PaneId),
    Tab(PaneId),
    Window,
}

/// What the user is asked before it happens.
#[derive(Clone, PartialEq)]
pub enum Confirm {
    /// A close, while a program other than the shell (named) runs in what it closes, or of the
    /// window under `[general] warn_on_quit`.
    Close(Closing, Option<String>),
    /// A program in a pane asks to read a clipboard (OSC 52, `[clipboard] read = "ask"`).
    ClipboardRead(PaneId, u8),
}

impl Term {
    pub fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    pub fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    /// Pane `id` in whichever tab holds it.
    pub fn any_pane(&mut self, id: PaneId) -> Option<&mut Pane> {
        self.tabs.iter_mut().find_map(|t| t.pane_mut(id))
    }

    fn next_pane_id(&mut self) -> PaneId {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Opens a tab after the current one, its shell in the current pane's working directory.
    pub fn new_tab(&mut self) {
        self.open_tab(Vec::new());
    }

    /// Opens a tab after the current one running `command` (the shell when empty) in the
    /// current pane's working directory.
    pub fn open_tab(&mut self, command: Vec<String>) {
        self.end_rename(true);
        if self.client.is_some() {
            let launch = termy_server::Launch {
                command,
                ..Default::default()
            };
            if let Err(launch) = self.open_native_tab(launch) {
                self.tab_input(crate::tab_input::Input::Open(launch));
            }
            return;
        }
        let cwd = self.tab().focused().cwd.clone();
        let id = self.next_pane_id();
        let at = self.active + 1;
        let pane = Pane::new(id, cwd, &self.metrics);
        self.tabs.insert(at, Tab::new(pane));
        self.select_tab(at);
        self.start(id);
    }

    /// Shows tab `index` (the last one past the end).
    pub fn select_tab(&mut self, index: usize) {
        let index = index.min(self.tabs.len() - 1);
        if index == self.active && !self.waiting_for_tab() {
            return;
        }
        self.end_rename(true);
        if self.request_tab(TabAction::Select(self.tabs[index].id)) {
            return;
        }
        self.report_focus(false);
        self.tabs[self.active].grown = true;
        self.active = index;
        self.tabs[index].grown = true;
        self.tabs[index].attention = false;
        self.fit_history();
        self.report_focus(true);
        self.lay_out();
        self.refresh_visible(true);
    }

    /// Gives the tabs not shown the smaller scrollback `[scrollback] inactive_tab_lines` asks
    /// for (their oldest lines go, and their memory) and the current tab the whole one.
    pub fn fit_history(&mut self) {
        if self.client.is_some() {
            return;
        }
        let lines = self.config.scrollback.lines;
        let away = self
            .config
            .scrollback
            .inactive_tab_lines
            .map_or(lines, |n| n.min(lines));
        for (i, tab) in self.tabs.iter_mut().enumerate() {
            let keep = if i == self.active { lines } else { away };
            for pane in &mut tab.panes {
                pane.backend.with_terminal(|t| t.set_scrollback_lines(keep));
            }
        }
    }

    /// Shows the tab `by` places on, wrapping around.
    pub fn step_tab(&mut self, by: isize) {
        if self.step_native_tab(by) {
            return;
        }
        let n = self.tabs.len() as isize;
        self.select_tab((self.active as isize + by).rem_euclid(n) as usize);
    }

    /// Focuses the pane at `place` (from 1) in the current tab's layout order; 9 and past the
    /// last pane, the last.
    pub fn focus_pane_at(&mut self, place: u8) {
        let order = self.tab().order();
        let at = usize::from(place.max(1)) - 1;
        if let Some(&id) = order.get(at).filter(|_| place < 9).or(order.last()) {
            self.set_focus(id);
        }
    }

    /// Focuses the pane `by` places on from the focused one in layout order, wrapping round.
    pub fn step_pane(&mut self, by: isize) {
        let order = self.tab().order();
        let at = order
            .iter()
            .position(|&p| p == self.tab().focus)
            .unwrap_or(0);
        let next = (at as isize + by).rem_euclid(order.len() as isize) as usize;
        self.set_focus(order[next]);
    }

    /// Moves the current tab `by` places along the bar.
    pub fn move_tab(&mut self, by: isize) {
        let to = (self.active as isize + by).clamp(0, self.tabs.len() as isize - 1) as usize;
        self.move_tab_to(self.active, to);
    }

    /// Moves tab `from` to place `to` (clamped), the current tab staying current.
    pub fn move_tab_to(&mut self, from: usize, to: usize) {
        let to = to.min(self.tabs.len() - 1);
        if from >= self.tabs.len() || from == to {
            return;
        }
        if self.request_tab(TabAction::Move(self.tabs[from].id, self.tabs[to].id)) {
            return;
        }
        let current = self.active;
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = match current {
            c if c == from => to,
            c if from < c && c <= to => c - 1,
            c if to <= c && c < from => c + 1,
            c => c,
        };
    }

    /// A press and drag on tab `index` in the tab row: the press shows the tab; past
    /// `DRAG_SLOP` the tab follows the pointer along the row (clamped to its ends) and the
    /// release drops it at the place it is over. Escape (Rune ends the drag cancelled) puts it
    /// back.
    pub fn drag_tab(&mut self, id: u32, d: &rune::Drag, tx: &mut Tx) {
        let Some(index) = self.tabs.iter().position(|t| t.id == id) else {
            return;
        };
        let step = d.w + TAB_GAP;
        let n = self.tabs.len();
        match d.phase {
            rune::Phase::Down => {
                tx.instant();
                if d.clicks == 2 {
                    self.begin_rename(index);
                } else {
                    self.select_tab(index);
                }
                self.update_title(tx);
                self.tab_drag = Some(TabDrag { id, moved: false });
                self.tab_offset.set([0.0, 0.0]);
            }
            rune::Phase::Move => {
                let Some(drag) = self.tab_drag.as_mut() else {
                    return;
                };
                let started = !drag.moved && d.dx.abs() > DRAG_SLOP;
                drag.moved |= started;
                if drag.moved {
                    let left = -(index as f32) * step;
                    let right = (n - 1 - index) as f32 * step;
                    self.tab_offset.set([d.dx.clamp(left, right), 0.0]);
                }
                if !started {
                    tx.live_only();
                }
            }
            rune::Phase::Up => {
                tx.instant();
                if let Some(drag) = self.tab_drag.take()
                    && drag.moved
                    && !d.cancelled()
                {
                    let places = (d.dx / step).round() as isize;
                    let to = (index as isize + places).clamp(0, n as isize - 1) as usize;
                    self.move_tab_to(index, to);
                }
                self.tab_offset.set([0.0, 0.0]);
            }
        }
    }

    /// Splits the focused pane along `axis`, the new pane (focused, its shell in the focused
    /// pane's working directory) after it.
    pub fn split(&mut self, axis: Axis) {
        let at = self.tab().focus;
        if self.client.is_some() {
            self.tab_mut().zoomed = false;
            let side = match axis {
                Axis::Row => Side::Right,
                Axis::Column => Side::Down,
            };
            self.request_tab(TabAction::Split(at, side));
            return;
        }
        let cwd = self.tab().focused().cwd.clone();
        let id = self.next_pane_id();
        let metrics = self.metrics;
        let tab = self.tab_mut();
        tab.zoomed = false;
        tab.root.split(at, id, axis);
        tab.panes.push(Pane::new(id, cwd, &metrics));
        self.set_focus(id);
        self.lay_out();
        self.start(id);
        self.refresh_visible(true);
    }

    /// Moves the keyboard to pane `id` of the current tab.
    pub fn set_focus(&mut self, id: PaneId) {
        if self.tab().focus == id
            || self.tab().pane(id).is_none()
            || self.request_tab(TabAction::Focus(id))
        {
            return;
        }
        self.report_focus(false);
        self.tab_mut().focus = id;
        self.report_focus(true);
        let zoomed = self.tab().zoomed();
        if zoomed {
            self.lay_out();
        }
        self.refresh_visible(zoomed);
    }

    /// Focuses the pane next to the focused one on `side`.
    pub fn focus_side(&mut self, side: Side) {
        let tab = self.tab();
        let panes: Vec<(PaneId, Rect)> = tab.visible().map(|p| (p.id, p.rect)).collect();
        if let Some(id) = neighbor(&panes, tab.focus, side) {
            self.set_focus(id);
        }
    }

    /// Moves the focused pane's nearest divider on `side`'s axis towards `side`.
    pub fn resize_pane(&mut self, side: Side) {
        let cell = match side {
            Side::Left | Side::Right => self.pane().metrics.cell_w,
            Side::Up | Side::Down => self.pane().metrics.cell_h,
        };
        let (area, focus) = (self.area, self.tab().focus);
        if self
            .tab_mut()
            .root
            .resize(focus, side, RESIZE_CELLS * cell, area)
        {
            self.lay_out();
            self.refresh_visible(true);
            self.send_ratios();
        }
    }

    /// Moves divider `split` so its first side is `ratio` of the split; the host hears of it
    /// once the divider is `placed` (the drag ended).
    pub fn set_ratio(&mut self, split: usize, ratio: f32, placed: bool) {
        let Some(r) = self.tab_mut().root.ratio_mut(split) else {
            return;
        };
        if *r != ratio {
            *r = ratio;
            self.lay_out();
            self.refresh_visible(true);
        }
        if placed {
            self.send_ratios();
        }
    }

    /// Gives the panes along each run of same-way splits an equal share.
    pub fn equalize(&mut self) {
        self.tab_mut().root.equalize();
        self.lay_out();
        self.refresh_visible(true);
        self.send_ratios();
    }

    /// Tells the host the current tab's split ratios, which the window already shows.
    fn send_ratios(&mut self) {
        if self.client.is_none() {
            return;
        }
        let mut ratios = Vec::new();
        self.tab().root.ratios(&mut ratios);
        self.request_tab(TabAction::Ratios(self.tab().id, ratios));
    }

    /// Shows the focused pane alone, or all the tab's panes again.
    pub fn toggle_zoom(&mut self) {
        let tab = self.tab_mut();
        if tab.panes.len() < 2 {
            return;
        }
        tab.zoomed = !tab.zoomed;
        self.lay_out();
        self.refresh_visible(true);
    }

    /// Closes pane `id` of the current tab, first asking when a program other than the shell
    /// runs in it.
    pub fn close_pane(&mut self, id: PaneId, tx: &mut Tx) {
        if self.confirm.is_some() {
            return;
        }
        if self.client.is_some() {
            let action = if self.tab().panes.len() > 1 {
                TabAction::ClosePane(id)
            } else {
                TabAction::CloseSingle(self.tab().id)
            };
            self.request_tab(action);
            return;
        }
        match self.tab().pane(id).and_then(|p| self.ask_for(p)) {
            Some(program) => {
                self.confirm = Some(Confirm::Close(Closing::Pane(id), Some(program)));
            }
            None => self.remove_pane(self.active, id, tx),
        }
    }

    /// Closes tab `index`, first asking when a program other than the shell runs in a pane.
    pub fn close_tab(&mut self, index: usize, tx: &mut Tx) {
        if self.confirm.is_some() {
            return;
        }
        if self.request_tab(TabAction::Close(self.tabs[index].id)) {
            return;
        }
        match self.tabs[index].panes.iter().find_map(|p| self.ask_for(p)) {
            Some(program) => {
                self.confirm = Some(Confirm::Close(
                    Closing::Tab(self.tabs[index].id),
                    Some(program),
                ));
            }
            None => self.remove_tab(index, tx),
        }
    }

    /// Whether closing the window should ask first: what runs in it, if anything other than
    /// shells and `[general] warn_on_quit_with_running_process` is on.
    pub fn running(&self) -> Option<String> {
        self.tabs
            .iter()
            .flat_map(|t| &t.panes)
            .find_map(|p| self.ask_for(p))
    }

    /// The program a close of pane `p` asks about, if closes ask at all.
    fn ask_for(&self, p: &Pane) -> Option<String> {
        if !self.config.general.warn_on_quit_with_running_process {
            return None;
        }
        p.running()
    }

    /// Answers the question on screen: `yes` closes what it asked about, or lets the program
    /// read the clipboard.
    pub fn answer(&mut self, yes: bool, tx: &mut Tx) {
        let closing = match self.confirm.take() {
            Some(Confirm::Close(closing, _)) if yes => closing,
            Some(Confirm::ClipboardRead(id, selection)) => {
                return self.answer_clipboard_read(id, selection, yes, tx);
            }
            _ => return,
        };
        match closing {
            Closing::Pane(id) => {
                if let Some(tab) = self.tabs.iter().position(|t| t.pane(id).is_some()) {
                    self.remove_pane(tab, id, tx);
                }
            }
            Closing::Tab(id) => {
                if let Some(index) = self.tabs.iter().position(|tab| tab.id == id) {
                    self.remove_tab(index, tx);
                }
            }
            Closing::Window => {
                self.closed = true;
                tx.close_window();
            }
        }
    }

    /// Takes pane `id` out of tab `tab`, ending its shell. The tab goes with its last pane,
    /// and the window with its last tab.
    pub fn remove_pane(&mut self, tab: usize, id: PaneId, tx: &mut Tx) {
        if self.request_tab(TabAction::ConfirmClosePane(id)) {
            return;
        }
        if matches!(self.confirm, Some(Confirm::Close(Closing::Pane(p), _) | Confirm::ClipboardRead(p, _)) if p == id)
        {
            self.confirm = None;
        }
        let t = &mut self.tabs[tab];
        if t.panes.len() <= 1 {
            self.remove_tab(tab, tx);
            return;
        }
        let order = t.order();
        let at = order.iter().position(|&p| p == id).unwrap_or(0);
        t.root.remove(id);
        t.panes.retain(|p| p.id != id);
        if t.focus == id {
            let rest: Vec<PaneId> = order.into_iter().filter(|&p| p != id).collect();
            t.focus = rest[at.saturating_sub(1).min(rest.len() - 1)];
        }
        if tab == self.active {
            self.report_focus(true);
            self.lay_out();
            self.refresh_visible(true);
        }
    }

    /// Closes tab `index` and the shells in it; the window goes with the last tab.
    pub fn remove_tab(&mut self, index: usize, tx: &mut Tx) {
        if self.request_tab(TabAction::ConfirmClose(self.tabs[index].id)) {
            return;
        }
        let removed = &self.tabs[index];
        if match self.confirm {
            Some(Confirm::Close(Closing::Tab(id), _)) => id == removed.id,
            Some(Confirm::Close(Closing::Pane(id), _) | Confirm::ClipboardRead(id, _)) => {
                removed.pane(id).is_some()
            }
            _ => false,
        } {
            self.confirm = None;
        }
        if self.tabs.len() <= 1 {
            self.closed = true;
            tx.close_window();
            return;
        }
        self.tabs.remove(index);
        if self.active > index || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        self.fit_history();
        self.report_focus(true);
        self.lay_out();
        self.refresh_visible(true);
    }

    /// Tells the current tab's focused pane it gained or lost the keyboard (when the window has
    /// it and the application asked, DEC mode 1004).
    pub fn report_focus(&mut self, gained: bool) {
        if self.focused {
            let id = self.tab().focus;
            self.on_pane(id, |s| {
                s.send_with(|modes, out| encode_focus(gained, modes, out));
            });
        }
    }

    /// Lays the current tab's panes out in the panes' area and fits each grid to its pane.
    /// Returns whether a grid changed size.
    pub fn lay_out(&mut self) -> bool {
        let (area, scale) = (self.area, self.scale);
        if area[2] <= 0.0 || area[3] <= 0.0 {
            return false;
        }
        let tab = &mut self.tabs[self.active];
        if let Some(client) = &mut self.client {
            client.viewport(tab.focus, self.metrics.grid_size(area[2], area[3]));
        }
        let (mut rects, mut dividers) = (Vec::new(), Vec::new());
        if tab.zoomed() {
            rects.push((tab.focus, area));
        } else {
            tab.root.lay_out(area, &mut rects, &mut dividers);
        }
        tab.dividers = dividers;
        let mut changed = false;
        for (id, rect) in rects {
            if let Some(pane) = tab.pane_mut(id) {
                pane.rect = rect;
                let metrics = pane.metrics;
                changed |= pane.regrid(&metrics, scale);
            }
        }
        changed
    }

    /// Brings every pane on screen up to date; with `full`, rebuilds every row.
    pub fn refresh_visible(&mut self, full: bool) -> bool {
        let ids: Vec<PaneId> = self.tab().visible().map(|p| p.id).collect();
        let mut changed = false;
        for id in ids {
            changed |= self.on_pane(id, |s| s.refresh(View::Keep, full));
        }
        changed
    }
}
