//! Decoded images under one byte budget. Every image belongs to a screen (kitty keeps the main
//! and alternate screens' images apart, so ids from a full-screen program don't collide with the
//! shell's) and is RGBA. Over budget, images without placements go first, then the least
//! recently used.

use std::collections::HashMap;

use super::ImageId;

/// Bytes counted for an image besides its pixels, so a flood of tiny images is bounded too.
pub(super) const IMAGE_OVERHEAD: usize = 256;
pub(super) const MAX_FRAMES: usize = 4096;

/// An animation frame: its full RGBA pixels and how long it shows.
#[derive(Debug)]
pub(super) struct Frame {
    /// Milliseconds before the next frame; 0 skips the frame while animating.
    pub gap: u32,
    pub rgba: Vec<u8>,
}

checkpoint!(Frame { gap, rgba });

/// Kitty's animation states (`a=a,s=`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Animation {
    #[default]
    Stopped,
    /// Runs, but waits at the last frame for more to arrive.
    Loading,
    Running,
}

checkpoint_enum!(Animation { 0 => Stopped, 1 => Loading, 2 => Running });

#[derive(Debug)]
pub(super) struct Image {
    pub screen: usize,
    pub client_id: u32,
    pub client_number: u32,
    pub width: u32,
    pub height: u32,
    /// The root frame first; every frame is fully composed.
    pub frames: Vec<Frame>,
    /// Index of the frame on display.
    pub current: usize,
    pub animation: Animation,
    /// Loops to play before stopping (0: forever), and loops played.
    pub max_loops: u32,
    pub loops: u32,
    /// When the current frame went up, on the host's animation clock.
    pub shown_at: Option<u64>,
    /// Logical time of the last transmit or placement, for eviction.
    pub used: u64,
    /// Changes whenever the displayed pixels change.
    pub version: u32,
    /// Draw order among equal z: kitty's image id, which a retransmission keeps.
    pub order: u64,
}

checkpoint!(Image {
    screen,
    client_id,
    client_number,
    width,
    height,
    frames,
    current,
    animation,
    max_loops,
    loops,
    shown_at,
    used,
    version,
    order
});

impl Image {
    pub fn from_frame(
        screen: usize,
        client_id: u32,
        client_number: u32,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    ) -> Self {
        Image {
            screen,
            client_id,
            client_number,
            width,
            height,
            frames: vec![Frame { gap: 0, rgba }],
            current: 0,
            animation: Animation::Stopped,
            max_loops: 0,
            loops: 0,
            shown_at: None,
            used: 0,
            version: 0,
            order: 0,
        }
    }

    pub fn cost(&self) -> usize {
        // The root frame's metadata is included in IMAGE_OVERHEAD.
        self.frames.iter().map(|f| f.rgba.capacity()).sum::<usize>()
            + IMAGE_OVERHEAD
            + self.frames.capacity().saturating_sub(1) * size_of::<Frame>()
    }

    /// The pixels on display.
    pub fn pixels(&self) -> &[u8] {
        &self.frames[self.current.min(self.frames.len() - 1)].rgba
    }
}

#[derive(Debug)]
pub(super) struct Store {
    images: HashMap<u64, Image>,
    anonymous: [std::collections::HashSet<ImageId>; 2],
    /// Client id to image, per screen.
    by_client: [HashMap<u32, u64>; 2],
    pub(super) next: u64,
    clock: u64,
    used: usize,
    limit: usize,
}

impl crate::snapshot::Wire for Store {
    fn write(&self, w: &mut crate::snapshot::Writer) {
        self.next.write(w);
        self.clock.write(w);
        self.limit.write(w);
        let mut keys: Vec<_> = self.images.keys().copied().collect();
        keys.sort_unstable();
        keys.len().write(w);
        for id in keys {
            id.write(w);
            self.images[&id].write(w);
        }
    }

    fn read(r: &mut crate::snapshot::Reader<'_>) -> Result<Self, crate::SnapshotError> {
        let next = u64::read(r)?;
        let clock = u64::read(r)?;
        let mut store = Self::new(usize::read(r)?);
        store.next = next;
        store.clock = clock;
        let n = usize::read(r)?;
        r.charge::<Image>(n)?;
        for _ in 0..n {
            let id = u64::read(r)?;
            let image = Image::read(r)?;
            if id == 0
                || id >= next
                || image.screen > 1
                || image.frames.is_empty()
                || image.frames.len() > MAX_FRAMES
                || image.current >= image.frames.len()
                || !(1..=super::MAX_SIDE).contains(&image.width)
                || !(1..=super::MAX_SIDE).contains(&image.height)
                || image
                    .frames
                    .iter()
                    .any(|f| f.rgba.len() != image.width as usize * image.height as usize * 4)
            {
                return Err(crate::SnapshotError::Invalid);
            }
            if image.client_id == 0 {
                store.anonymous[image.screen].insert(ImageId(id));
            } else {
                store.by_client[image.screen].insert(image.client_id, id);
            }
            store.used += image.cost();
            if store.images.insert(id, image).is_some() {
                return Err(crate::SnapshotError::Invalid);
            }
        }
        Ok(store)
    }
}

impl Store {
    pub fn new(limit: usize) -> Self {
        Store {
            images: HashMap::new(),
            anonymous: Default::default(),
            by_client: [HashMap::new(), HashMap::new()],
            next: 1,
            clock: 0,
            used: 0,
            limit,
        }
    }

    pub fn limit(&self) -> usize {
        self.limit
    }

    pub fn count(&self) -> usize {
        self.images.len()
    }

    pub fn used(&self) -> usize {
        self.used
    }

    pub fn get(&self, id: ImageId) -> Option<&Image> {
        self.images.get(&id.0)
    }

    /// Changes an image in place, keeping the byte count in step with its frames.
    pub fn update<R>(&mut self, id: ImageId, f: impl FnOnce(&mut Image) -> R) -> Option<R> {
        let image = self.images.get_mut(&id.0)?;
        let before = image.cost();
        let result = f(image);
        self.used = self.used - before + image.cost();
        Some(result)
    }

    /// Every image, for animation.
    pub fn ids(&self) -> Vec<ImageId> {
        self.images.keys().map(|&k| ImageId(k)).collect()
    }

    pub fn by_client(&self, screen: usize, client_id: u32) -> Option<ImageId> {
        self.by_client[screen].get(&client_id).map(|&k| ImageId(k))
    }

    /// The newest image with `number` on `screen` (by kitty's order, which a retransmission
    /// keeps).
    pub fn by_number(&self, screen: usize, number: u32) -> Option<ImageId> {
        self.images
            .iter()
            .filter(|(_, i)| i.screen == screen && i.client_number == number)
            .max_by_key(|(_, i)| i.order)
            .map(|(&k, _)| ImageId(k))
    }

    /// The smallest client id above every one in use on `screen` (kitty hands out ids so).
    pub fn free_client_id(&self, screen: usize) -> u32 {
        let mut used: Vec<u32> = self.by_client[screen].keys().copied().collect();
        used.sort_unstable();
        let mut candidate = 1u32;
        for id in used {
            if id == candidate {
                candidate = candidate.wrapping_add(1).max(1);
            } else if id > candidate {
                break;
            }
        }
        candidate
    }

    pub fn touch(&mut self, id: ImageId) {
        self.clock += 1;
        if let Some(image) = self.images.get_mut(&id.0) {
            image.used = self.clock;
        }
    }

    /// Stores an image, replacing the one with the same client id on its screen. The caller
    /// trims the store to its budget afterwards.
    pub fn insert(&mut self, mut image: Image) -> ImageId {
        if image.client_id != 0
            && let Some(old) = self.by_client(image.screen, image.client_id)
        {
            self.remove(old);
        }
        self.clock += 1;
        image.used = self.clock;
        let id = self.next;
        self.next += 1;
        if image.order == 0 {
            image.order = id;
        }
        self.used += image.cost();
        if image.client_id != 0 {
            self.by_client[image.screen].insert(image.client_id, id);
        } else {
            self.anonymous[image.screen].insert(ImageId(id));
        }
        self.images.insert(id, image);
        ImageId(id)
    }

    pub fn remove(&mut self, id: ImageId) -> Option<Image> {
        let image = self.images.remove(&id.0)?;
        if image.client_id == 0 {
            self.anonymous[image.screen].remove(&id);
        }
        self.used -= image.cost();
        if image.client_id != 0 && self.by_client[image.screen].get(&image.client_id) == Some(&id.0)
        {
            self.by_client[image.screen].remove(&image.client_id);
        }
        Some(image)
    }

    pub fn anonymous(&self, screen: usize) -> &std::collections::HashSet<ImageId> {
        &self.anonymous[screen]
    }

    /// Ids of the images on `screen`.
    pub fn on_screen(&self, screen: usize) -> Vec<ImageId> {
        self.images
            .iter()
            .filter(|(_, i)| i.screen == screen)
            .map(|(&k, _)| ImageId(k))
            .collect()
    }

    /// Evicts until `room` more bytes fit the budget: first images `placed` says nothing shows,
    /// then the least recently used. `keep` (the image being added to) never goes for `room`,
    /// only when it alone is over budget.
    pub fn trim(
        &mut self,
        placed: impl Fn(ImageId) -> bool,
        keep: Option<ImageId>,
        room: usize,
    ) -> Vec<ImageId> {
        let mut evicted = Vec::new();
        let fits = |s: &Self| s.used + room <= s.limit;
        if fits(self) {
            return evicted;
        }
        let mut order: Vec<(bool, u64, u64)> = self
            .images
            .iter()
            .filter(|(k, _)| Some(ImageId(**k)) != keep)
            .map(|(&k, i)| (placed(ImageId(k)), i.used, k))
            .collect();
        order.sort_unstable();
        for (_, _, k) in order {
            if fits(self) {
                break;
            }
            self.remove(ImageId(k));
            evicted.push(ImageId(k));
        }
        if self.used > self.limit
            && let Some(k) = keep
        {
            self.remove(k);
            evicted.push(k);
        }
        evicted
    }

    /// Drops every image on `screen`.
    pub fn clear_screen(&mut self, screen: usize) {
        for id in self.on_screen(screen) {
            self.remove(id);
        }
    }
}
