//! Versioned, tab-separated records. A tab owns one prefix-ordered split tree.

use std::fmt::Write;
use std::str::Lines;

use super::{MAX_BYTES, MAX_DEPTH, MAX_PANES, MAX_WINDOWS, SavedPane, SavedTab, Window, cwd};
use crate::app::Term;
use crate::layout::{Axis, Node, PaneId};
use crate::tabs::Tab;

const HEADER: &str = "termy-layout 1";

fn name(value: &str) -> Option<&str> {
    (!value.is_empty()
        && value.len() <= 512
        && !value.contains("://")
        && !value.chars().any(char::is_control))
    .then_some(value)
}

#[derive(Default)]
pub(super) struct Writer {
    windows: usize,
    panes: usize,
    text: String,
}

impl Writer {
    pub(super) fn window(&mut self, term: &Term) -> Option<()> {
        if self.windows == MAX_WINDOWS || term.tabs.len() > MAX_PANES {
            return None;
        }
        if self.windows == 0 {
            writeln!(self.text, "{HEADER}").ok()?;
        }
        self.windows += 1;
        writeln!(self.text, "window\t{}\t{}", term.active, term.tabs.len()).ok()?;
        for tab in &term.tabs {
            let title = tab.name.as_deref().and_then(name).unwrap_or_default();
            writeln!(self.text, "tab\t{}\t{title}", tab.zoomed()).ok()?;
            self.node(tab, &tab.root, 0)?;
        }
        Some(())
    }

    fn node(&mut self, tab: &Tab, node: &Node, depth: usize) -> Option<()> {
        if depth > MAX_DEPTH || self.panes >= MAX_PANES {
            return None;
        }
        match node {
            Node::Pane(id) => {
                let pane = tab.pane(*id)?;
                self.panes += 1;
                let dir = cwd::directory(pane);
                let dir = dir.as_ref().and_then(|p| p.to_str()).unwrap_or_default();
                writeln!(
                    self.text,
                    "pane\t{}\t{}\t{dir}",
                    *id == tab.focus,
                    pane.user_zoom
                )
                .ok()?;
            }
            Node::Split {
                axis,
                ratio,
                children,
            } => {
                let axis = match axis {
                    Axis::Row => "row",
                    Axis::Column => "column",
                };
                writeln!(self.text, "{axis}\t{ratio}").ok()?;
                for child in children.iter() {
                    self.node(tab, child, depth + 1)?;
                }
            }
        }
        (self.text.len() <= MAX_BYTES).then_some(())
    }

    pub(super) fn finish(self) -> Option<String> {
        (self.windows > 0).then_some(self.text)
    }
}

pub(super) fn parse(text: &str) -> Option<Vec<Window>> {
    let mut lines = text.lines();
    if text.len() > MAX_BYTES || !text.ends_with('\n') || lines.next()? != HEADER {
        return None;
    }
    let mut windows = vec![];
    let mut remaining = MAX_PANES;
    while let Some(line) = lines.next() {
        let mut fields = line.strip_prefix("window\t")?.split('\t');
        let active = fields.next()?.parse().ok()?;
        let count: usize = fields.next()?.parse().ok()?;
        if fields.next().is_some()
            || count > remaining
            || active >= count
            || windows.len() >= MAX_WINDOWS
        {
            return None;
        }
        let mut tabs = vec![];
        let mut next_id = 1;
        for _ in 0..count {
            let (zoomed, title) = lines.next()?.strip_prefix("tab\t")?.split_once('\t')?;
            let zoomed = zoomed.parse().ok()?;
            let name = name(title).map(str::to_owned);
            let mut tree = Tree {
                panes: vec![],
                focus: None,
                next_id,
                remaining,
            };
            let root = tree.node(&mut lines, 0)?;
            remaining = tree.remaining;
            next_id = tree.next_id;
            tabs.push(SavedTab {
                name,
                zoomed,
                focus: tree.focus?,
                root,
                panes: tree.panes,
            });
        }
        windows.push(Window { active, tabs });
    }
    (!windows.is_empty()).then_some(windows)
}

struct Tree {
    panes: Vec<SavedPane>,
    focus: Option<PaneId>,
    next_id: PaneId,
    remaining: usize,
}

impl Tree {
    fn node(&mut self, lines: &mut Lines<'_>, depth: usize) -> Option<Node> {
        if depth > MAX_DEPTH || self.remaining == 0 {
            return None;
        }
        let (kind, rest) = lines.next()?.split_once('\t')?;
        if kind == "pane" {
            let mut fields = rest.split('\t');
            let focused: bool = fields.next()?.parse().ok()?;
            let zoom = fields.next()?.parse::<f32>().ok()?;
            let dir = fields.next()?;
            if fields.next().is_some() || !(-200.0..=200.0).contains(&zoom) {
                return None;
            }
            let id = self.next_id;
            if focused && self.focus.replace(id).is_some() {
                return None;
            }
            self.next_id += 1;
            self.remaining -= 1;
            self.panes.push(SavedPane {
                id,
                zoom,
                cwd: cwd::local(dir),
            });
            return Some(Node::Pane(id));
        }
        let axis = match kind {
            "row" => Axis::Row,
            "column" => Axis::Column,
            _ => return None,
        };
        let ratio = rest.parse().ok()?;
        if !(0.0 < ratio && ratio < 1.0) {
            return None;
        }
        let children = Box::new([self.node(lines, depth + 1)?, self.node(lines, depth + 1)?]);
        Some(Node::Split {
            axis,
            ratio,
            children,
        })
    }
}
