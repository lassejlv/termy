//! Only a desktop layout crosses a host restart. Never encode engine checkpoints here.

mod directory;
mod store;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::command::Open;
use crate::host::Signal;
use crate::layout::{Axis, Node, PaneId};
use crate::model::{MAX_PER_TAB, Place, Session, Tab, World};
use crate::pane::Pane;
use crate::wire::{self, Reader};

const MAGIC: &[u8] = b"TERMY-WORKSPACE\x01";
const MAX_SHELLS: usize = 64;

#[derive(Default)]
pub struct Recovery {
    desktop: Option<u32>,
    launched: bool,
    queued: bool,
}

#[derive(Default)]
pub struct Writer {
    previous: Vec<u8>,
}

impl Writer {
    pub fn update(&mut self, snapshot: Option<Vec<u8>>) {
        match snapshot {
            None => {
                store::clear();
                self.previous.clear();
            }
            Some(bytes) if bytes != self.previous && store::write(&bytes).is_ok() => {
                self.previous = bytes;
            }
            Some(_) => {}
        }
    }
}

impl World {
    pub fn desktop_selected(&mut self, index: usize) {
        let session = &self.sessions[index];
        if session.attached() {
            self.recovery.desktop = Some(session.id);
            self.recovery.launched = true;
        }
        self.workspace_changed(session.id);
    }

    pub fn workspace_changed(&mut self, session: u32) {
        if self.recovery.desktop == Some(session) && self.config.general.restore_workspace {
            self.queue_workspace();
        }
    }

    pub fn desktop_closed(&mut self, session: u32) {
        if self.recovery.desktop == Some(session) {
            self.recovery.desktop = self
                .sessions
                .iter()
                .find(|s| s.id == self.active && s.attached())
                .map(|s| s.id);
            if self.config.general.restore_workspace {
                self.queue_workspace();
            }
        }
    }

    pub fn queue_workspace(&mut self) {
        if !self.recovery.queued {
            self.recovery.queued = true;
            let _ = self.wake.send(Signal::Workspace);
        }
    }

    pub fn workspace_snapshot(&mut self) -> Option<Vec<u8>> {
        self.recovery.queued = false;
        if !self.config.general.restore_workspace {
            return None;
        }
        let session = &self.sessions[self.session_index(self.recovery.desktop?)?];
        encode(session, &self.panes)
    }

    pub fn has_desktop(&self) -> bool {
        self.recovery.desktop.is_some()
    }

    pub fn restore(&mut self, grid: Option<(u16, u16)>) -> Option<Place> {
        if !self.config.general.restore_workspace
            || self.recovery.launched
            || !self.sessions.is_empty()
        {
            return None;
        }
        self.recovery.launched = true;
        let bytes = store::load().ok()?;
        let mut layout = decode(&bytes, || self.allocate().ok())?;
        let grid = grid.unwrap_or((80, 24));
        let session = self.allocate().ok()?;
        let mut panes = BTreeMap::new();
        let mut config = self.config.clone();
        config.shell.working_dir = None;
        config.shell.working_dir_fallback = termy_engine::config::WorkingDirFallback::Home;
        let mut rects = Vec::new();
        for tab in &layout.tabs {
            tab.root.lay_out(
                [0., 0., grid.0.into(), grid.1.into()],
                &mut rects,
                &mut Vec::new(),
            );
            for (id, [_, _, w, h]) in rects.drain(..) {
                let size = (w.max(1.) as u16, h.max(1.) as u16);
                let spawn = |cwd| {
                    Pane::spawn(
                        (session, tab.id, id),
                        &Open {
                            cwd,
                            ..Open::default()
                        },
                        size,
                        &config,
                        self.appearance.map(|(_, scheme)| scheme),
                        self.wake.clone(),
                    )
                };
                let pane = layout
                    .paths
                    .remove(&id)
                    .filter(|path| directory::available(path))
                    .and_then(|path| spawn(Some(path)).ok())
                    .or_else(|| spawn(None).ok())?;
                panes.insert(id, pane);
            }
        }
        self.panes = panes;
        Some(self.add_session(session, None, layout.tabs, layout.active, grid))
    }
}

fn encode(session: &Session, panes: &BTreeMap<PaneId, Pane>) -> Option<Vec<u8>> {
    if panes.values().filter(|p| p.session == session.id).count() > MAX_SHELLS {
        return None;
    }
    let mut out = MAGIC.to_vec();
    out.push(session.tabs.len() as u8);
    out.push(session.active as u8);
    for tab in &session.tabs {
        write_node(&mut out, &tab.root, tab.focus, panes);
    }
    out.extend(checksum(&out).to_le_bytes());
    Some(out)
}

fn checksum(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325, |hash, &b| {
        (hash ^ u64::from(b)).wrapping_mul(0x100000001b3)
    })
}

fn write_node(out: &mut Vec<u8>, node: &Node, focus: PaneId, panes: &BTreeMap<PaneId, Pane>) {
    match node {
        Node::Pane(id) => {
            out.push(u8::from(*id == focus));
            let path = directory::verified(&panes[id]);
            wire::text(
                out,
                path.as_deref().and_then(Path::to_str).unwrap_or_default(),
            );
        }
        Node::Split {
            axis,
            ratio,
            children,
        } => {
            out.push(match axis {
                Axis::Row => 2,
                Axis::Column => 3,
            });
            wire::number(out, ratio.to_bits());
            for child in children.iter() {
                write_node(out, child, focus, panes);
            }
        }
    }
}

struct Layout {
    tabs: Vec<Tab>,
    active: usize,
    paths: BTreeMap<PaneId, PathBuf>,
}

fn decode(bytes: &[u8], mut allocate: impl FnMut() -> Option<u32>) -> Option<Layout> {
    let (data, sum) = bytes.split_last_chunk::<8>()?;
    if checksum(data) != u64::from_le_bytes(*sum) {
        return None;
    }
    let mut reader = Reader(data.strip_prefix(MAGIC)?);
    let count = usize::from(reader.byte().ok()?);
    let active = usize::from(reader.byte().ok()?);
    if active >= count || count > MAX_SHELLS {
        return None;
    }
    let mut tabs = Vec::with_capacity(count);
    let mut paths = BTreeMap::new();
    let mut shells = 0;
    for _ in 0..count {
        let id = allocate()?;
        let mut focus = None;
        let mut leaves = 0;
        let root = read_node(&mut reader, 0, &mut |focused, path| {
            leaves += 1;
            shells += 1;
            if leaves > MAX_PER_TAB || shells > MAX_SHELLS {
                return None;
            }
            let pane = allocate()?;
            if focused && focus.replace(pane).is_some() {
                return None;
            }
            if !path.is_empty() {
                let path = Path::new(path);
                if !directory::valid(path) {
                    return None;
                }
                paths.insert(pane, path.to_owned());
            }
            Some(pane)
        })?;
        tabs.push(Tab {
            id,
            name: None,
            root,
            focus: focus?,
        });
    }
    reader.end().ok()?;
    Some(Layout {
        tabs,
        active,
        paths,
    })
}

fn read_node(
    reader: &mut Reader<'_>,
    depth: usize,
    leaf: &mut impl FnMut(bool, &str) -> Option<PaneId>,
) -> Option<Node> {
    if depth >= MAX_PER_TAB {
        return None;
    }
    let axis = match reader.byte().ok()? {
        tag @ 0..=1 => return Some(Node::Pane(leaf(tag == 1, reader.text().ok()?)?)),
        2 => Axis::Row,
        3 => Axis::Column,
        _ => return None,
    };
    let ratio = f32::from_bits(reader.number().ok()?);
    if !(0. < ratio && ratio < 1.) {
        return None;
    }
    Some(Node::Split {
        axis,
        ratio,
        children: Box::new([
            read_node(reader, depth + 1, leaf)?,
            read_node(reader, depth + 1, leaf)?,
        ]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn accepts(body: &[u8]) -> bool {
        let mut bytes = MAGIC.to_vec();
        bytes.extend(body);
        bytes.extend(checksum(&bytes).to_le_bytes());
        let mut ids = 1..;
        decode(&bytes, || ids.next()).is_some()
    }

    #[test]
    fn even_with_an_intact_checksum_validate_the_whole_tree() {
        let leaf = [1, 0, 0, 0, 0];
        let mut single = vec![1, 0];
        single.extend(leaf);
        assert!(accepts(&single));
        single[1] = 1;
        assert!(!accepts(&single), "active tab out of bounds");
        single[1] = 0;
        single[2] = 0;
        assert!(!accepts(&single), "no focus");
        single[2] = 1;
        single.push(0);
        assert!(!accepts(&single), "trailing bytes");
        assert!(!accepts(&[1, 0, 1, 1, 0, 0, 0, b'.']), "relative path");

        let mut split = vec![1, 0, 2];
        split.extend(0.5_f32.to_le_bytes());
        split.extend(leaf);
        split.extend(leaf);
        assert!(!accepts(&split), "two focused leaves");
        split[7] = 0;
        assert!(accepts(&split));
        for ratio in [0., 1., -1., f32::NAN, f32::INFINITY] {
            split[3..7].copy_from_slice(&ratio.to_le_bytes());
            assert!(!accepts(&split), "{ratio}");
        }
    }

    #[test]
    fn the_shell_budget_is_shared_between_tabs() {
        let mut body = vec![MAX_SHELLS as u8, 0];
        for _ in 0..MAX_SHELLS {
            body.extend([1, 0, 0, 0, 0]);
        }
        assert!(accepts(&body));
        body.truncate(body.len() - 5);
        body.push(3);
        body.extend(0.5_f32.to_le_bytes());
        body.extend([1, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert!(!accepts(&body));
    }
}
