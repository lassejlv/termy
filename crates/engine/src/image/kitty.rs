//! Kitty graphics commands: transmission (chunked, or from files and shared memory), queries,
//! placements, deletion, and the replies kitty sends for them.

use super::command::{self, Command};
use super::file;
use super::load::{self, Failure, Pixels, fail};
use super::placement::{Placement, Rect};
use super::store::Image;
use super::{Effect, Graphics, ImageId, ScreenInfo, Upload};

/// Deepest chain of relative placements.
const PARENT_DEPTH: usize = 8;

/// Kitty's reply: `ESC _ G i=..[,I=..][,p=..][,r=..] ; OK|CODE:message ESC \`, or nothing when
/// the command named no image, or `q` silences it.
pub(super) fn reply(
    cmd: &Command,
    id: u32,
    frame: u32,
    result: &Result<bool, Failure>,
) -> Option<Vec<u8>> {
    let message = match result {
        Ok(false) => return None,
        Ok(true) if cmd.quiet >= 1 => return None,
        Ok(true) => "OK".to_owned(),
        Err(_) if cmd.quiet >= 2 => return None,
        Err(f) => format!("{}:{}", f.code, f.msg),
    };
    if id == 0 && cmd.number == 0 {
        return None;
    }
    let mut out = String::from("\x1b_G");
    if id != 0 {
        out.push_str(&format!("i={id}"));
    }
    if cmd.number != 0 {
        out.push_str(&format!(",I={}", cmd.number));
    }
    if cmd.placement != 0 {
        out.push_str(&format!(",p={}", cmd.placement));
    }
    if frame != 0 && matches!(cmd.action, b'f' | b'a') {
        out.push_str(&format!(",r={frame}"));
    }
    out.push(';');
    out.extend(message.chars().filter(|c| (' '..='~').contains(c)));
    out.push_str("\x1b\\");
    Some(out.into_bytes())
}

impl Graphics {
    /// Runs the kitty graphics command in an APC string (`G...`).
    pub fn kitty(&mut self, apc: &[u8], s: &ScreenInfo) -> Effect {
        let pending = self.upload.as_ref().map(|u| &u.cmd);
        let Some((cmd, payload)) = command::parse(apc, pending) else {
            return Effect::default();
        };
        if cmd.id != 0 && cmd.number != 0 {
            let err = fail("EINVAL", "Must not specify both image id and image number");
            return Effect {
                reply: reply(&cmd, cmd.id, 0, &err),
                ..Effect::default()
            };
        }
        let before = self.generation;
        let mut effect = match cmd.action {
            b't' | b'T' | b'q' => self.transmit(cmd, payload, s),
            b'p' if cmd.id == 0 && cmd.number == 0 => Effect::default(),
            b'p' => match self.put(&cmd, None, s) {
                Ok((id, cursor_move)) => Effect {
                    reply: reply(&cmd, id, 0, &Ok(true)),
                    cursor_move,
                    ..Effect::default()
                },
                Err(e) => {
                    let id = self.unloaded_id(&cmd, s.index).unwrap_or(cmd.id);
                    Effect {
                        reply: reply(&cmd, id, 0, &Err(e)),
                        ..Effect::default()
                    }
                }
            },
            b'd' => {
                self.delete(&cmd, s);
                Effect::default()
            }
            _ => self.animation(cmd, payload, s),
        };
        effect.changed = self.generation != before;
        effect
    }

    fn transmit(&mut self, cmd: Command, payload: Vec<u8>, s: &ScreenInfo) -> Effect {
        let query = cmd.action == b'q';
        if query && cmd.id == 0 {
            return Effect::default();
        }
        // A query answers under its own id and quiet level only, and never stores the image.
        let answer = Command {
            action: b'q',
            id: cmd.id,
            quiet: cmd.quiet,
            ..Command::default()
        };
        let continuing = cmd.medium == b'd' && self.upload.as_ref().is_some_and(|u| u.frame == 0);
        // What the image this transmission replaces keeps in kitty: its draw order and number.
        let mut order = (0, 0);
        let (start, data) = if continuing {
            let mut up = self.upload.take().expect("checked");
            if cmd.quiet != 0 {
                up.cmd.quiet = cmd.quiet;
            }
            if up.data.len() + payload.len() > load::direct_limit(&up.cmd, self.store.limit()) {
                let err = fail("EFBIG", "Too much data");
                return Effect {
                    reply: reply(&up.cmd, up.cmd.id, 0, &err),
                    ..Effect::default()
                };
            }
            up.data.extend_from_slice(&payload);
            if cmd.more {
                self.upload = Some(up);
                return Effect::default();
            }
            order = up.order;
            (up.cmd, up.data)
        } else {
            self.upload = None;
            let mut start = cmd;
            let who = if query { &answer } else { &start };
            if let Err(e) = load::check_size(&start) {
                return Effect {
                    reply: reply(who, who.id, 0, &Err(e)),
                    ..Effect::default()
                };
            }
            self.unloaded[s.index] = None;
            if start.id == 0 && start.number != 0 && !query {
                start.id = self.store.free_client_id(s.index);
            }
            // Kitty drops the image an id names (and its placements) as soon as a new
            // transmission under that id starts, whether or not the new data loads.
            if !query
                && start.id != 0
                && let Some(old) = self.store.by_client(s.index, start.id)
            {
                order = self
                    .store
                    .get(old)
                    .map_or((0, 0), |i| (i.order, i.client_number));
                self.retain_placements(s.index, |p| p.image == old, |_| true);
                self.store.remove(old);
                self.changed();
            }
            if !query && start.id != 0 {
                let number = if order.0 != 0 { order.1 } else { start.number };
                // A retransmission keeps the image's place in kitty's order; a new one is newest.
                let rank = if order.0 != 0 { order.0 } else { u64::MAX };
                self.unloaded[s.index] = Some((start.id, number, rank));
            }
            let who = if query { &answer } else { &start };
            if let Err(e) = load::check_start(&start) {
                return Effect {
                    reply: reply(who, who.id, 0, &Err(e)),
                    ..Effect::default()
                };
            }
            if start.medium != b'd' {
                match file::read(
                    start.medium,
                    &payload,
                    start.size,
                    start.offset,
                    self.store.limit(),
                ) {
                    Ok(data) => (start, data),
                    Err(e) => {
                        let who = if query { &answer } else { &start };
                        return Effect {
                            reply: reply(who, who.id, 0, &Err(e)),
                            ..Effect::default()
                        };
                    }
                }
            } else if payload.len() > load::direct_limit(&start, self.store.limit()) {
                let err = fail("EFBIG", "Too much data");
                return Effect {
                    reply: reply(&start, start.id, 0, &err),
                    ..Effect::default()
                };
            } else if start.more {
                self.upload = Some(Upload {
                    cmd: start,
                    screen: s.index,
                    data: payload,
                    frame: 0,
                    target: None,
                    order,
                });
                return Effect::default();
            } else {
                (start, payload)
            }
        };
        self.decode_kitty(
            start,
            data,
            super::decode::Target::Image {
                order,
                answer,
                query,
            },
            s,
        )
    }

    pub(super) fn finish_image(
        &mut self,
        start: Command,
        order: (u64, u32),
        answer: Command,
        query: bool,
        pixels: Result<Pixels, Failure>,
        s: &ScreenInfo,
    ) -> Effect {
        if start.action == b'q' {
            let result = pixels.map(|_| query);
            return Effect {
                reply: reply(&answer, answer.id, 0, &result),
                ..Effect::default()
            };
        }
        let pixels = match pixels {
            Ok(p) => p,
            Err(e) => {
                return Effect {
                    reply: reply(&start, start.id, 0, &Err(e)),
                    ..Effect::default()
                };
            }
        };
        let image = self.store_image(&start, s.index, pixels, order);
        let mut effect = Effect {
            reply: reply(&start, start.id, 0, &Ok(true)),
            ..Effect::default()
        };
        // Kitty answers OK for the transmission even when the placement then fails.
        if start.action == b'T'
            && let Ok((_, cursor_move)) = self.put(&start, Some(image), s)
        {
            effect.cursor_move = cursor_move;
        }
        self.trim(Some(image), 0);
        effect
    }

    /// Stores transmitted pixels as a new image, replacing (with its placements) one under the
    /// same client id.
    fn store_image(
        &mut self,
        cmd: &Command,
        screen: usize,
        pixels: Pixels,
        (order, number): (u64, u32),
    ) -> ImageId {
        if cmd.id != 0
            && let Some(old) = self.store.by_client(screen, cmd.id)
        {
            self.retain_placements(screen, |p| p.image == old, |_| true);
            self.store.remove(old);
        }
        self.drop_unreachable(screen);
        self.unloaded[screen] = None;
        let number = if order != 0 { number } else { cmd.number };
        let mut image = Image::new(screen, cmd.id, number, pixels);
        image.order = order;
        let id = self.store.insert(image);
        self.changed();
        id
    }

    /// Kitty drops anonymous images nothing shows whenever another is added.
    pub(super) fn drop_unreachable(&mut self, screen: usize) {
        let candidates = self.store.anonymous(screen);
        if candidates.is_empty() {
            return;
        }
        let placed = self.placements[screen].iter().map(|p| p.image).collect();
        let stale: Vec<_> = candidates.difference(&placed).copied().collect();
        for image in stale {
            self.store.remove(image);
        }
    }

    /// Evicts images until `room` more bytes fit the budget, then their placements.
    pub(super) fn trim(&mut self, keep: Option<ImageId>, room: usize) {
        if self.store.used().saturating_add(room) <= self.store.limit() {
            return;
        }
        let placed: std::collections::HashSet<ImageId> =
            self.placements.iter().flatten().map(|p| p.image).collect();
        let evicted = self.store.trim(|id| placed.contains(&id), keep, room);
        if !evicted.is_empty() {
            for screen in 0..2 {
                self.retain_placements(screen, |p| evicted.contains(&p.image), |_| false);
            }
            self.changed();
        }
    }

    /// The client id of the unloaded image a command names by id or number on `screen`.
    pub(super) fn unloaded_id(&self, cmd: &Command, screen: usize) -> Option<u32> {
        let (id, number, rank) = self.unloaded[screen]?;
        let named = if cmd.id != 0 {
            cmd.id == id
        } else {
            let newer = |i: ImageId| self.store.get(i).is_some_and(|img| img.order > rank);
            cmd.number != 0
                && cmd.number == number
                && !self.store.by_number(screen, number).is_some_and(newer)
        };
        named.then_some(id)
    }

    /// The image a command names by id or number on `screen`.
    pub(super) fn find(&self, cmd: &Command, screen: usize) -> Option<ImageId> {
        if self.unloaded_id(cmd, screen).is_some() {
            return None;
        }
        if cmd.id != 0 {
            self.store.by_client(screen, cmd.id)
        } else if cmd.number != 0 {
            self.store.by_number(screen, cmd.number)
        } else {
            None
        }
    }

    /// Kitty's put: places `image` (or the one the command names) at the cursor. Returns the
    /// image's client id for the reply and the cursor movement.
    fn put(
        &mut self,
        cmd: &Command,
        image: Option<ImageId>,
        s: &ScreenInfo,
    ) -> Result<(u32, Option<(u32, u32)>), Failure> {
        let screen = s.index;
        if cmd.unicode && cmd.parent != 0 {
            return fail(
                "EINVAL",
                "Put command creating a virtual placement cannot refer to a parent",
            );
        }
        if image.is_none() && self.unloaded_id(cmd, screen).is_some() {
            return fail(
                "ENOENT",
                format!(
                    "Put command refers to image with id: {} that could not load its data",
                    cmd.id
                ),
            );
        }
        let Some(image) = image.or_else(|| self.find(cmd, screen)) else {
            return fail(
                "ENOENT",
                format!(
                    "Put command refers to non-existent image with id: {} and number: {}",
                    cmd.id, cmd.number
                ),
            );
        };
        let (client_id, width, height) = {
            let img = self.store.get(image).expect("found");
            (img.client_id, img.width, img.height)
        };
        let parent = if cmd.parent != 0 {
            let Some(parent_image) = self.store.by_client(screen, cmd.parent) else {
                return fail(
                    "ENOPARENT",
                    format!(
                        "Put command refers to a parent image with id: {} that does not exist",
                        cmd.parent
                    ),
                );
            };
            let candidates = self.placements[screen]
                .iter()
                .filter(|p| p.image == parent_image);
            let found = if cmd.parent_placement != 0 {
                candidates
                    .filter(|p| p.client_id == cmd.parent_placement)
                    .min_by_key(|p| p.serial)
            } else {
                candidates.min_by_key(|p| p.serial)
            };
            match found {
                Some(p) => Some((parent_image, p.serial)),
                None if cmd.parent_placement != 0 => {
                    return fail(
                        "ENOPARENT",
                        format!(
                            "Put command refers to a parent image placement with id: {} and placement id: {} that does not exist",
                            cmd.parent, cmd.parent_placement
                        ),
                    );
                }
                None => {
                    return fail(
                        "ENOPARENT",
                        format!(
                            "Put command refers to a parent image with id: {} that has no placements",
                            cmd.parent
                        ),
                    );
                }
            }
        } else {
            None
        };
        let existing = if cmd.placement != 0 && client_id != 0 {
            self.placements[screen]
                .iter()
                .position(|p| p.image == image && p.client_id == cmd.placement)
        } else {
            None
        };
        let serial = match existing {
            Some(i) => self.placements[screen][i].serial,
            None => self.next_serial(),
        };
        if let Some((pimg, pserial)) = parent {
            if pimg == image && pserial == serial {
                return fail("EINVAL", "Put command refers to itself as its own parent");
            }
            self.check_ancestry(screen, image, serial, (pimg, pserial))?;
        }
        // Like kitty, an origin past the image stays as given; the size is then 0.
        let (src_x, src_y) = (cmd.x, cmd.y);
        let mut p = Placement {
            image,
            client_id: if client_id != 0 { cmd.placement } else { 0 },
            serial,
            line: if cmd.unicode { 0 } else { s.cursor_line },
            col: if cmd.unicode { 0 } else { s.cursor_x as i32 },
            req_cols: cmd.cols,
            req_rows: cmd.rows,
            cols: 0,
            rows: 0,
            cell_x: cmd.cell_x,
            cell_y: cmd.cell_y,
            src: Rect {
                x: src_x,
                y: src_y as f32,
                w: if cmd.w != 0 { cmd.w } else { width }.min(width - src_x.min(width)),
                h: if cmd.h != 0 { cmd.h } else { height }.min(height - src_y.min(height)) as f32,
            },
            z: cmd.z,
            is_virtual: cmd.unicode,
            parent,
            parent_offset: (cmd.parent_x, cmd.parent_y),
            sixel: false,
            size: None,
        };
        p.fit(s.cell);
        if p.cols > super::MAX_SIDE || p.rows > super::MAX_SIDE {
            return fail("EINVAL", "Image placement too large");
        }
        let footprint = (p.cols, p.rows);
        match existing {
            Some(i) => {
                self.placements[screen][i] = p;
                self.recount(screen);
                self.changed();
            }
            None => self.add_placement(screen, p),
        }
        self.store.touch(image);
        let moves = parent.is_none() && cmd.cursor != 1 && !cmd.unicode;
        Ok((client_id, moves.then_some(footprint)))
    }

    /// Rejects a parent that would make a cycle or a chain deeper than kitty allows.
    fn check_ancestry(
        &self,
        screen: usize,
        image: ImageId,
        serial: u64,
        parent: (ImageId, u64),
    ) -> Result<(), Failure> {
        let mut current = Some(parent);
        let mut depth = 0;
        while let Some((pimg, pserial)) = current {
            if pimg == image && pserial == serial {
                return fail("ECYCLE", "This parent reference creates a cycle");
            }
            depth += 1;
            if depth > PARENT_DEPTH {
                return fail("ETOODEEP", "Too many levels of parent references");
            }
            let Some(p) = self.placements[screen]
                .iter()
                .find(|p| p.image == pimg && p.serial == pserial)
            else {
                return fail("ENOENT", "One of the ancestors of this ref was not found");
            };
            current = p.parent;
        }
        Ok(())
    }

    /// Kitty's delete (`a=d`): which placements go depends on `d`; the uppercase forms also free
    /// images left without placements.
    fn delete(&mut self, cmd: &Command, s: &ScreenInfo) {
        self.upload = None;
        let screen = s.index;
        let upper = cmd.delete.is_ascii_uppercase();
        // An unloaded image has no placements; the uppercase forms free it, and either way the
        // older images it shadows stay.
        if matches!(cmd.delete, b'i' | b'I' | b'n' | b'N')
            && self.unloaded_id(cmd, screen).is_some()
        {
            if upper {
                self.unloaded[screen] = None;
            }
            return;
        }
        if cmd.placement == 0 {
            let lone = match cmd.delete {
                b'I' => self.store.by_client(screen, cmd.id),
                b'N' => self.store.by_number(screen, cmd.number),
                b'R' => {
                    for image in self.store.on_screen(screen) {
                        let in_range = self.store.get(image).is_some_and(|i| {
                            i.client_id != 0 && cmd.x <= i.client_id && i.client_id <= cmd.y
                        });
                        if in_range && !self.placements[screen].iter().any(|p| p.image == image) {
                            self.store.remove(image);
                            self.changed();
                        }
                    }
                    None
                }
                _ => None,
            };
            if let Some(image) = lone
                && !self.placements[screen].iter().any(|p| p.image == image)
            {
                self.store.remove(image);
                self.changed();
                return;
            }
        }
        let top = s.top;
        let client = |g: &Graphics, p: &Placement| g.store.get(p.image).map_or(0, |i| i.client_id);
        let row = |y: u32| top + y as i64 - 1;
        let col = |x: u32| x as i32 - 1;
        let (cx, cy) = (s.cursor_x as i32, s.cursor_line);
        let matches: Vec<bool> = self.placements[screen]
            .iter()
            .map(|p| {
                let real = !p.is_virtual;
                match cmd.delete.to_ascii_lowercase() {
                    b'a' => real && p.end_line() > top,
                    b'i' => {
                        cmd.id != 0
                            && client(self, p) == cmd.id
                            && (cmd.placement == 0 || p.client_id == cmd.placement)
                    }
                    b'r' => {
                        let id = client(self, p);
                        id != 0 && cmd.x <= id && id <= cmd.y
                    }
                    b'n' => {
                        Some(p.image) == self.store.by_number(screen, cmd.number)
                            && (cmd.placement == 0 || p.client_id == cmd.placement)
                    }
                    b'p' => real && p.covers(col(cmd.x), row(cmd.y)),
                    b'q' => real && p.covers(col(cmd.x), row(cmd.y)) && p.z == cmd.z,
                    b'x' => real && p.covers_col(col(cmd.x)),
                    b'y' => real && p.covers_line(row(cmd.y)),
                    b'z' => real && p.z == cmd.z,
                    b'c' => real && p.covers(cx, cy),
                    _ => false,
                }
            })
            .collect();
        if cmd.delete.eq_ignore_ascii_case(&b'f') {
            self.delete_frames(cmd, screen);
            return;
        }
        let mut it = matches.into_iter();
        let free_number = cmd.delete == b'N';
        self.retain_placements(
            screen,
            |_| it.next().unwrap_or(false),
            |_| upper || free_number,
        );
    }
}

impl Image {
    pub(super) fn new(screen: usize, client_id: u32, client_number: u32, pixels: Pixels) -> Self {
        Image::from_frame(
            screen,
            client_id,
            client_number,
            pixels.width,
            pixels.height,
            pixels.rgba,
        )
    }
}
