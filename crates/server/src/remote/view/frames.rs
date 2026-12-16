use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io;
use std::sync::{Arc, Mutex};

use termy_engine::{DisplayEncoder, Terminal};

use super::id;
use crate::command;
use crate::frame::{self, Mirror};
use crate::model::{MAX_REMOTE_PANES as PANE_LIMIT, Tab};
use crate::wire::{self, Reader};

pub(super) const FRAME_LIMIT: usize = 32 << 20;
const DISPLAY_LIMIT: usize = DisplayEncoder::MAX_BYTES;
pub(super) const CLOSED: u8 = 0;
pub(super) const TOO_LARGE: u8 = 2;
const FRAME: u8 = 1;
const START: u8 = 3;
const PART: u8 = 4;
const RESYNC: u8 = 5;

fn label(value: &str) -> io::Result<Option<String>> {
    if value.is_empty() {
        return Ok(None);
    }
    let mut name = command::name(value).map_err(|_| wire::invalid())?;
    name.retain(DisplayEncoder::allows_title_char);
    Ok((!name.trim().is_empty()).then_some(name))
}

#[cfg(target_os = "linux")]
mod send {
    use super::*;
    use crate::model::World;
    use crate::pane::Pane;

    #[derive(Default)]
    pub(in crate::remote::view) struct Sender {
        encoders: BTreeMap<u32, DisplayEncoder>,
        seq: u32,
        data: Vec<u8>,
        parts: VecDeque<u32>,
        cursor: u32,
    }

    impl Sender {
        pub fn more(&self) -> bool {
            !self.parts.is_empty()
        }

        fn pane(&mut self, id: u32, pane: &Pane) -> io::Result<()> {
            let encoder = self.encoders.entry(id).or_default();
            let data = &mut self.data;
            wire::number(data, id);
            let len = data.len();
            wire::number(data, 0);
            pane.process.with_terminal(|t| {
                pane.unattended(t);
                encoder.encode(t, data).map_err(|_| wire::invalid())?;
                pane.changes.lock().expect("change buffer").projected();
                Ok::<_, io::Error>(())
            })?;
            let n = data.len() - len - 4;
            if n > DISPLAY_LIMIT || data.len() > FRAME_LIMIT {
                return Err(wire::invalid());
            }
            data[len..len + 4].copy_from_slice(&(n as u32).to_le_bytes());
            Ok(())
        }

        pub fn prepare(&mut self, world: &mut World, viewer: u32) -> io::Result<&[u8]> {
            let Some(index) = world.viewing(viewer) else {
                return Ok(&[CLOSED]);
            };
            let session = &mut world.sessions[index];
            let view = session.viewer.as_mut().expect("attached window");
            let data = &mut self.data;
            if data.capacity() > wire::DELTA_LIMIT {
                *data = Vec::new();
            }
            data.clear();
            data.push(FRAME);
            self.seq = self.seq.wrapping_add(1);
            wire::number(data, self.seq);
            if let Some(id) = self.parts.pop_front() {
                let Some(pane) = world.panes.get(&id).filter(|p| p.session == session.id) else {
                    return Ok(&[RESYNC]);
                };
                data[0] = PART;
                self.pane(id, pane)?;
                return Ok(&self.data);
            }
            let controls = view.controls.as_mut().expect("network tab controls");
            let changed = std::mem::take(&mut view.dirty) || controls.target.is_some();
            if changed {
                self.encoders.retain(|id, _| world.panes.contains_key(id));
                self.parts.extend(world.panes.iter().filter_map(|(&id, p)| {
                    (p.session == session.id && !self.encoders.contains_key(&id)).then_some(id)
                }));
                if self.encoders.len() + self.parts.len() > PANE_LIMIT {
                    return Err(wire::invalid());
                }
            }
            let defer = self.parts.len() > 1
                || self
                    .parts
                    .front()
                    .is_some_and(|&id| controls.target.is_some_and(|p| p != id));
            let (reply, confirm, error) = if defer {
                view.wake();
                (None, None, false)
            } else {
                (
                    controls.target.take(),
                    controls.confirm.take(),
                    view.error.take().is_some(),
                )
            };
            data.push(u8::from(error));
            wire::number(data, reply.unwrap_or(u32::MAX));
            let (confirm, program) = confirm.unwrap_or_default();
            wire::number(data, confirm);
            wire::text(
                data,
                if confirm == 0 {
                    ""
                } else if program.trim().is_empty()
                    || program.len() > 256
                    || !program.chars().all(DisplayEncoder::allows_title_char)
                {
                    "A program"
                } else {
                    &program
                },
            );
            if changed {
                wire::number(data, session.tabs.len() as u32);
                wire::number(data, session.id);
                wire::number(data, session.active as u32);
                for tab in &session.tabs {
                    wire::number(data, tab.id);
                    wire::text(data, tab.name.as_deref().unwrap_or_default());
                    wire::number(data, tab.focus);
                    frame::node(data, &tab.root);
                }
                if self.parts.len() > 1 {
                    data[0] = START;
                    return Ok(&self.data);
                }
            } else {
                wire::number(data, 0);
            }
            let first = self
                .parts
                .pop_front()
                .or_else(|| reply.filter(|&id| id == session.tabs[session.active].focus));
            if let Some(id) = first {
                self.pane(id, &world.panes[&id])?;
            }
            let start = self.cursor;
            for (&id, pane) in world.panes.range(start..).chain(world.panes.range(..start)) {
                if Some(id) == first
                    || pane.session != session.id
                    || !pane.changes.lock().expect("change buffer").pending()
                {
                    continue;
                }
                if self.data.len() + 8 + DISPLAY_LIMIT > FRAME_LIMIT {
                    self.cursor = id;
                    view.wake();
                    break;
                }
                self.pane(id, pane)?;
            }
            Ok(&self.data)
        }
    }
}

#[cfg(target_os = "linux")]
pub(super) use send::Sender;

pub(super) struct Receiver {
    session: u32,
    next: u32,
    parts: VecDeque<u32>,
    pub frame: frame::Receiver,
}

impl Receiver {
    pub fn new(session: u32) -> Self {
        let mut frame = frame::Receiver::default();
        frame.layout.session = session;
        frame.controls = true;
        Self {
            session,
            next: 1,
            parts: VecDeque::new(),
            frame,
        }
    }

    pub fn more(&self) -> bool {
        !self.parts.is_empty()
    }

    pub fn apply(&mut self, bytes: &[u8]) -> io::Result<bool> {
        if bytes == [CLOSED] {
            return Ok(false);
        }
        if bytes == [TOO_LARGE] || bytes.len() > FRAME_LIMIT {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "session exceeds remote display limits",
            ));
        }
        if bytes == [RESYNC] {
            return Err(io::ErrorKind::ConnectionReset.into());
        }
        let mut r = Reader(bytes);
        let kind = r.byte()?;
        if r.number()? != self.next {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionReset,
                "display update out of order",
            ));
        }
        if let Some(&pane) = self.parts.front() {
            if kind != PART || id(&mut r)? != pane {
                return Err(wire::invalid());
            }
            let n = r.number()? as usize;
            let payload = r.take(n)?;
            r.end()?;
            let mirror = &self.frame.layout.panes[&pane];
            mirror
                .terminal
                .lock()
                .expect("unpublished display")
                .apply_display(payload)
                .map_err(|_| wire::invalid())?;
            mirror.compact();
            self.next = self.next.wrapping_add(1);
            self.parts.pop_front();
            return Ok(true);
        }
        if !matches!(kind, FRAME | START) {
            return Err(wire::invalid());
        }
        let error = match r.byte()? {
            0 => None,
            1 => Some("The server rejected this action. Check the active pane or tab.".into()),
            _ => return Err(wire::invalid()),
        };
        let target = r.number()?;
        let tab_target = (target != u32::MAX).then_some(target);
        let confirm = r.number()?;
        let program = label(r.text()?)?;
        let confirm_close = match (confirm, program) {
            (0, None) => None,
            (0, _) | (_, None) => return Err(wire::invalid()),
            (tab, Some(name)) => Some((tab, name)),
        };
        let count = r.number()? as usize;
        let layout = &self.frame.layout;
        if count == 0 && (layout.tabs.is_empty() || tab_target.is_some() || confirm != 0) {
            return Err(wire::invalid());
        }
        let next = (count != 0)
            .then(|| self.layout(&mut r, count))
            .transpose()?;
        let mut payloads = BTreeMap::new();
        let visible = next.as_ref().unwrap_or(layout);
        while !r.0.is_empty() {
            let pane = id(&mut r)?;
            if !visible.panes.contains_key(&pane) {
                return Err(wire::invalid());
            }
            let n = r.number()? as usize;
            if !(1..=DISPLAY_LIMIT).contains(&n) || payloads.insert(pane, r.take(n)?).is_some() {
                return Err(wire::invalid());
            }
        }
        let mut added = visible
            .panes
            .keys()
            .filter(|id| !layout.panes.contains_key(id));
        if kind == START {
            if !payloads.is_empty()
                || tab_target.is_some()
                || confirm != 0
                || added.clone().take(2).count() < 2
            {
                return Err(wire::invalid());
            }
            self.parts.extend(added.copied());
        } else if added.any(|id| !payloads.contains_key(id))
            || tab_target.is_some_and(|id| {
                id == visible.tabs[visible.active].focus && !payloads.contains_key(&id)
            })
        {
            return Err(wire::invalid());
        }
        {
            let mut guards: Vec<_> = payloads
                .keys()
                .map(|id| visible.panes[id].terminal.lock().expect("display terminal"))
                .collect();
            let mut updates: Vec<_> = guards
                .iter_mut()
                .map(|t| &mut **t)
                .zip(payloads.values().copied())
                .collect();
            Terminal::apply_displays(&mut updates).map_err(|_| wire::invalid())?;
        }
        for pane in payloads.keys() {
            visible.panes[pane].compact();
        }
        self.frame.changed = next.is_some();
        if let Some(layout) = next {
            self.frame.layout = layout;
        }
        self.frame.tab_target = tab_target;
        self.frame.error = error;
        self.frame.confirm_close = confirm_close;
        self.next = self.next.wrapping_add(1);
        Ok(true)
    }

    fn layout(&self, r: &mut Reader<'_>, count: usize) -> io::Result<frame::Layout> {
        if count > PANE_LIMIT || id(r)? != self.session {
            return Err(wire::invalid());
        }
        let active = r.number()? as usize;
        if active >= count {
            return Err(wire::invalid());
        }
        let mut ids = BTreeSet::new();
        let mut used = BTreeSet::from([self.session]);
        let mut tabs = Vec::with_capacity(count);
        for _ in 0..count {
            let tab = id(r)?;
            if !used.insert(tab) {
                return Err(wire::invalid());
            }
            let name = label(r.text()?)?;
            let focus = id(r)?;
            let root = frame::read_node(r, &mut ids, 0, PANE_LIMIT)?;
            let tab = Tab {
                id: tab,
                name,
                focus,
                root,
            };
            if !tab.panes().contains(&focus) {
                return Err(wire::invalid());
            }
            tabs.push(tab);
        }
        if !used.is_disjoint(&ids) || ids.contains(&0) || ids.contains(&u32::MAX) {
            return Err(wire::invalid());
        }
        let panes = ids
            .into_iter()
            .map(|id| {
                let pane = self
                    .frame
                    .layout
                    .panes
                    .get(&id)
                    .cloned()
                    .unwrap_or_else(|| Mirror {
                        terminal: Arc::new(Mutex::new(Terminal::new(Default::default()))),
                        cwd: None,
                    });
                (id, pane)
            })
            .collect();
        Ok(frame::Layout {
            session: self.session,
            active,
            tabs,
            panes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Node;

    fn header(seq: u32, session: u32) -> Vec<u8> {
        let mut data = vec![FRAME];
        wire::number(&mut data, seq);
        data.push(0);
        wire::number(&mut data, u32::MAX);
        wire::number(&mut data, 0);
        wire::text(&mut data, "");
        wire::number(&mut data, 1);
        wire::number(&mut data, session);
        wire::number(&mut data, 0);
        data
    }

    fn one(data: &[u8]) -> Vec<u8> {
        let mut bytes = header(1, 1);
        wire::number(&mut bytes, 2);
        wire::text(&mut bytes, "build");
        wire::number(&mut bytes, 3);
        frame::node(&mut bytes, &Node::Pane(3));
        wire::number(&mut bytes, 3);
        wire::number(&mut bytes, data.len() as u32);
        bytes.extend(data);
        bytes
    }

    #[test]
    fn multipart_layout_requires_each_missing_pane_once_in_order() {
        let mut start = header(1, 1);
        start[0] = START;
        wire::number(&mut start, 2);
        wire::text(&mut start, "build\u{202e}");
        wire::number(&mut start, 3);
        frame::node(
            &mut start,
            &Node::Split {
                axis: crate::layout::Axis::Row,
                ratio: 0.5,
                children: Box::new([Node::Pane(4), Node::Pane(3)]),
            },
        );
        let mut source = Terminal::new(Default::default());
        let mut data = Vec::new();
        DisplayEncoder::default()
            .encode(&mut source, &mut data)
            .unwrap();
        let part = |seq, pane| {
            let mut bytes = vec![PART];
            wire::number(&mut bytes, seq);
            wire::number(&mut bytes, pane);
            wire::number(&mut bytes, data.len() as u32);
            bytes.extend_from_slice(&data);
            bytes
        };
        let mut receiver = Receiver::new(1);
        assert!(receiver.apply(&part(1, 3)).is_err());
        let mut premature = start.clone();
        premature[6..10].copy_from_slice(&3u32.to_le_bytes());
        assert!(receiver.apply(&premature).is_err());
        assert!(receiver.apply(&start).unwrap());
        assert!(receiver.more());
        assert_eq!(receiver.frame.layout.tabs[0].name.as_deref(), Some("build"));
        for bad in [part(2, 4), part(2, 5), part(3, 3), one(&data)] {
            assert!(receiver.apply(&bad).is_err());
        }
        assert!(receiver.apply(&part(2, 3)).unwrap());
        assert!(receiver.more());
        assert!(receiver.apply(&part(3, 3)).is_err());
        let mut extra = part(3, 4);
        extra.push(0);
        assert!(receiver.apply(&extra).is_err());
        assert!(receiver.apply(&part(3, 4)).unwrap());
        assert!(!receiver.more());
        assert!(receiver.apply(&part(4, 4)).is_err());
        assert_eq!(
            receiver.apply(&[RESYNC]).unwrap_err().kind(),
            io::ErrorKind::ConnectionReset
        );
    }

    #[test]
    fn a_gap_requires_a_fresh_display_even_when_the_next_message_is_valid() {
        let mut terminal = Terminal::new(Default::default());
        terminal.feed("界é".as_bytes());
        let mut projection = Vec::new();
        DisplayEncoder::default()
            .encode(&mut terminal, &mut projection)
            .unwrap();
        let mut receiver = Receiver::new(1);
        let mut data = one(&projection);
        assert!(receiver.apply(&data).unwrap());
        assert!(
            receiver.frame.layout.panes[&3]
                .terminal
                .lock()
                .unwrap()
                .text()
                .contains("界é")
        );
        data[1] = 3;
        assert_eq!(
            receiver.apply(&data).unwrap_err().kind(),
            io::ErrorKind::ConnectionReset
        );
        data[1] = 1;
        assert_eq!(
            receiver.apply(&data).unwrap_err().kind(),
            io::ErrorKind::ConnectionReset
        );
        assert!(Receiver::new(1).apply(&data).unwrap());
    }

    #[test]
    fn no_trusted_checkpoints_raw_output_or_ambiguous_panels_are_accepted() {
        let mut terminal = Terminal::new(Default::default());
        let mut projection = Vec::new();
        DisplayEncoder::default()
            .encode(&mut terminal, &mut projection)
            .unwrap();
        assert!(
            Receiver::new(1)
                .apply(&one(&terminal.encode_snapshot()))
                .is_err()
        );
        assert!(Receiver::new(1).apply(&one(b"\x1b]52;c;?\x07")).is_err());
        let valid = one(&projection);
        assert!(Receiver::new(2).apply(&valid).is_err());
        for end in [0, 1, 4, 8, 21, 27, valid.len() - 1] {
            assert!(Receiver::new(1).apply(&valid[..end]).is_err());
        }
        let mut wrong = valid.clone();
        let start = valid.len() - projection.len() - 8;
        wrong[start..start + 4].copy_from_slice(&4u32.to_le_bytes());
        assert!(Receiver::new(1).apply(&wrong).is_err());
        let mut duplicate = valid.clone();
        duplicate.extend_from_slice(&valid[start..]);
        assert!(Receiver::new(1).apply(&duplicate).is_err());
        let mut corrupted = valid;
        corrupted[start + 4..start + 8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(Receiver::new(1).apply(&corrupted).is_err());
    }

    #[test]
    fn a_bad_envelope_cannot_publish_new_input_modes_or_partial_text() {
        let mut source = Terminal::new(Default::default());
        let mut encoder = DisplayEncoder::default();
        let mut data = Vec::new();
        source.feed(b"before");
        encoder.encode(&mut source, &mut data).unwrap();
        let mut receiver = Receiver::new(1);
        receiver.apply(&one(&data)).unwrap();
        let visible = receiver.frame.layout.panes[&3].clone();
        data.clear();
        source.feed(b"\x1b[?2004h\r\nafter");
        encoder.encode(&mut source, &mut data).unwrap();
        let mut next = one(&data);
        next[1] = 2;
        let mut corrupt = next.clone();
        corrupt.push(42);
        assert!(receiver.apply(&corrupt).is_err());
        {
            let t = visible.terminal.lock().unwrap();
            assert!(!t.input_modes().bracketed_paste);
            assert!(!t.text().contains("after"));
        }
        assert!(receiver.apply(&next).unwrap());
        let t = visible.terminal.lock().unwrap();
        assert!(t.input_modes().bracketed_paste && t.text().contains("after"));
    }
}
