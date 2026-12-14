//! Kitty animation: frame transmission and editing (`a=f`), composition (`a=c`), control
//! (`a=a`), frame deletion (`a=d,d=f`), and advancing frames on the host's clock. Every frame is
//! stored fully composed, so showing one never recomputes it; frames count against the image
//! budget like any pixels.

use super::command::Command;
use super::file;
use super::kitty::reply;
use super::load::{self, Failure, Pixels, fail};
use super::store::{Animation, Frame};
use super::{Effect, Graphics, ImageId, ScreenInfo, Upload};

/// Gap of a new frame when `z` is not given, in milliseconds.
const DEFAULT_GAP: u32 = 40;

/// Kitty's alpha blend of `src` over `dst` (straight alpha), with its float rounding.
fn blend(dst: &mut [u8; 4], src: &[u8; 4]) {
    let sa = src[3] as f32 / 255.0;
    if dst[3] == 255 {
        for i in 0..3 {
            dst[i] = (src[i] as f32 * sa + dst[i] as f32 * (1.0 - sa)) as u8;
        }
        return;
    }
    if src[3] == 0 {
        return;
    }
    let da = dst[3] as f32 / 255.0;
    let alpha = sa + da * (1.0 - sa);
    dst[3] = (255.0 * alpha) as u8;
    if dst[3] == 0 {
        dst[..3].fill(0);
        return;
    }
    for i in 0..3 {
        dst[i] = ((src[i] as f32 * sa + dst[i] as f32 * da * (1.0 - sa)) / alpha) as u8;
    }
}

/// Composes a `w` x `h` rectangle of `src` (row stride `src_w`) at (`sx`, `sy`) onto `dst`
/// (stride `dst_w`) at (`dx`, `dy`), clipped to `dst`, blending unless `replace`.
#[allow(clippy::too_many_arguments)]
fn compose(
    dst: &mut [u8],
    dst_w: u32,
    dst_h: u32,
    (dx, dy): (u32, u32),
    src: &[u8],
    src_w: u32,
    (sx, sy): (u32, u32),
    (w, h): (u32, u32),
    replace: bool,
) {
    let w = w.min(dst_w.saturating_sub(dx));
    if w == 0 {
        return;
    }
    for y in 0..h.min(dst_h.saturating_sub(dy)) {
        let d = (((dy + y) * dst_w + dx) * 4) as usize;
        let s = (((sy + y) * src_w + sx) * 4) as usize;
        let n = (w * 4) as usize;
        if replace {
            dst[d..d + n].copy_from_slice(&src[s..s + n]);
        } else {
            for (dp, sp) in dst[d..d + n]
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(src[s..s + n].as_chunks::<4>().0)
            {
                blend(dp, sp);
            }
        }
    }
}

impl Graphics {
    /// `a=f`, `a=a` and `a=c`.
    pub(super) fn animation(&mut self, cmd: Command, payload: Vec<u8>, s: &ScreenInfo) -> Effect {
        let loading = self
            .upload
            .as_ref()
            .and_then(|u| u.target.filter(|_| u.frame != 0));
        if cmd.id == 0 && cmd.number == 0 && (cmd.action == b'c' || loading.is_none()) {
            return Effect::default();
        }
        let image = match loading {
            Some(target) if cmd.action != b'c' => Some(target),
            _ => self.find(&cmd, s.index),
        };
        let Some(image) = image.filter(|&i| self.store.get(i).is_some()) else {
            let err = fail(
                "ENOENT",
                format!(
                    "Animation command refers to non-existent image with id: {} and number: {}",
                    cmd.id, cmd.number
                ),
            );
            return Effect {
                reply: reply(&cmd, cmd.id, 0, &err),
                ..Effect::default()
            };
        };
        match cmd.action {
            b'f' => self.load_frame(cmd, payload, image, s),
            b'a' => {
                self.control(&cmd, image);
                Effect::default()
            }
            _ => {
                let result = self.compose_frames(&cmd, image).map(|()| true);
                Effect {
                    reply: reply(&cmd, cmd.id, 0, &result),
                    ..Effect::default()
                }
            }
        }
    }

    fn load_frame(
        &mut self,
        cmd: Command,
        payload: Vec<u8>,
        image: ImageId,
        s: &ScreenInfo,
    ) -> Effect {
        let count = self.store.get(image).map_or(0, |i| i.frames.len() as u32);
        let continuing = cmd.medium == b'd'
            && self
                .upload
                .as_ref()
                .is_some_and(|u| u.frame != 0 && u.target == Some(image));
        let (start, data, frame) = if continuing {
            let mut up = self.upload.take().expect("checked");
            if cmd.quiet != 0 {
                up.cmd.quiet = cmd.quiet;
            }
            up.data.extend_from_slice(&payload);
            if up.data.len() > load::direct_limit(&up.cmd, self.store.limit()) {
                let err = fail("EFBIG", "Too much data");
                return Effect {
                    reply: reply(&cmd, cmd.id, up.frame, &err),
                    ..Effect::default()
                };
            }
            if cmd.more {
                self.upload = Some(up);
                return Effect::default();
            }
            (up.cmd, up.data, up.frame)
        } else {
            self.upload = None;
            let frame = if cmd.rows == 0 || cmd.rows > count + 1 {
                count + 1
            } else {
                cmd.rows
            };
            if let Err(e) = load::check_start(&cmd) {
                return Effect {
                    reply: reply(&cmd, cmd.id, frame, &Err(e)),
                    ..Effect::default()
                };
            }
            if cmd.medium != b'd' {
                match file::read(
                    cmd.medium,
                    &payload,
                    cmd.size,
                    cmd.offset,
                    self.store.limit(),
                ) {
                    Ok(data) => (cmd.clone(), data, frame),
                    Err(e) => {
                        return Effect {
                            reply: reply(&cmd, cmd.id, frame, &Err(e)),
                            ..Effect::default()
                        };
                    }
                }
            } else if cmd.more {
                self.upload = Some(Upload {
                    cmd,
                    screen: s.index,
                    data: payload,
                    frame,
                    target: Some(image),
                    order: (0, 0),
                });
                return Effect::default();
            } else {
                (cmd.clone(), payload, frame)
            }
        };
        let mut answer = cmd.clone();
        answer.quiet = if cmd.quiet != 0 {
            cmd.quiet
        } else {
            start.quiet
        };
        answer.action = b'f';
        self.decode_kitty(
            start,
            data,
            super::decode::Target::Frame {
                image,
                number: frame,
                answer,
            },
            s,
        )
    }

    pub(super) fn finish_frame(
        &mut self,
        start: Command,
        image: ImageId,
        frame: u32,
        answer: Command,
        pixels: Result<Pixels, Failure>,
    ) -> Effect {
        if self
            .store
            .get(image)
            .is_none_or(|i| frame as usize > i.frames.len() + 1)
        {
            return Effect::default();
        }
        let result = pixels.and_then(|px| self.put_frame(&start, image, frame, px));
        let effect = Effect {
            reply: reply(&answer, answer.id, frame, &result.map(|()| true)),
            ..Effect::default()
        };
        self.trim(Some(image), 0);
        effect
    }

    /// Composes transmitted pixels into frame `number` (1-based; one past the last adds a frame).
    fn put_frame(
        &mut self,
        cmd: &Command,
        image: ImageId,
        number: u32,
        px: Pixels,
    ) -> Result<(), Failure> {
        let (width, height, count) = {
            let img = self.store.get(image).expect("checked");
            (img.width, img.height, img.frames.len() as u32)
        };
        if px.width > width {
            return fail(
                "EINVAL",
                format!("Frame width {} larger than image width: {width}", px.width),
            );
        }
        if px.height > height {
            return fail(
                "EINVAL",
                format!(
                    "Frame height {} larger than image height: {height}",
                    px.height
                ),
            );
        }
        let replace = cmd.cell_x == 1 || px.opaque;
        let gap = match cmd.z {
            z if z > 0 => z as u32,
            z if z < 0 => 0,
            _ => DEFAULT_GAP,
        };
        let size = width as usize * height as usize * 4 + size_of::<Frame>();
        if number == count + 1 {
            if count as usize >= super::store::MAX_FRAMES {
                return fail("ENOSPC", "Too many frames");
            }
            if self.store.used() + size > self.store.limit() {
                self.trim(Some(image), size);
                if self.store.used() + size > self.store.limit() {
                    return fail("ENOSPC", "Cache size exceeded cannot add new frames");
                }
            }
            let img = self.store.get(image).expect("checked");
            let mut canvas = if cmd.cols != 0 {
                let Some(base) = img.frames.get(cmd.cols as usize - 1) else {
                    return fail(
                        "EINVAL",
                        format!("No frame with number: {} found", cmd.cols),
                    );
                };
                base.rgba.clone()
            } else {
                let [r, g, b, a] = cmd.cell_y.to_be_bytes();
                [r, g, b, a].repeat(width as usize * height as usize)
            };
            compose(
                &mut canvas,
                width,
                height,
                (cmd.x, cmd.y),
                &px.rgba,
                px.width,
                (0, 0),
                (px.width, px.height),
                replace,
            );
            self.store.update(image, |img| {
                img.frames.reserve_exact(1);
                img.frames.push(Frame { gap, rgba: canvas });
            });
        } else {
            self.store.update(image, |img| {
                let index = number as usize - 1;
                if cmd.z != 0 {
                    img.frames[index].gap = gap;
                }
                compose(
                    &mut img.frames[index].rgba,
                    width,
                    height,
                    (cmd.x, cmd.y),
                    &px.rgba,
                    px.width,
                    (0, 0),
                    (px.width, px.height),
                    replace,
                );
                if index == img.current {
                    img.version += 1;
                }
            });
        }
        self.changed();
        Ok(())
    }

    /// `a=a`: gaps, the current frame, the animation state and the loop count.
    fn control(&mut self, cmd: &Command, image: ImageId) {
        self.store.update(image, |img| {
            if cmd.rows != 0
                && cmd.z != 0
                && let Some(frame) = img.frames.get_mut(cmd.rows as usize - 1)
            {
                frame.gap = cmd.z.max(0) as u32;
            }
            if cmd.cols != 0 {
                let index = cmd.cols as usize - 1;
                if index != img.current && index < img.frames.len() {
                    img.current = index;
                    img.version += 1;
                }
            }
            if cmd.width != 0 {
                let old = img.animation;
                img.animation = match cmd.width {
                    1 => Animation::Stopped,
                    2 => Animation::Loading,
                    3 => Animation::Running,
                    _ => old,
                };
                if old == Animation::Stopped && img.animation != Animation::Stopped {
                    img.shown_at = None;
                }
                img.loops = 0;
            }
            if cmd.height != 0 {
                img.max_loops = cmd.height - 1;
            }
        });
        self.changed();
    }

    /// `a=c`: composes a rectangle of frame `r` (at `X`,`Y`) onto frame `c` (at `x`,`y`).
    fn compose_frames(&mut self, cmd: &Command, image: ImageId) -> Result<(), Failure> {
        let img = self.store.get(image).expect("checked");
        let (iw, ih, count) = (img.width, img.height, img.frames.len() as u32);
        let frame = |n: u32| (n >= 1 && n <= count).then(|| n as usize - 1);
        let Some(src) = frame(cmd.rows) else {
            return fail(
                "ENOENT",
                format!(
                    "No source frame number {} exists in image id: {}",
                    cmd.rows, img.client_id
                ),
            );
        };
        let Some(dst) = frame(cmd.cols) else {
            return fail(
                "ENOENT",
                format!(
                    "No destination frame number {} exists in image id: {}",
                    cmd.cols, img.client_id
                ),
            );
        };
        let (w, h) = (
            if cmd.w != 0 { cmd.w } else { iw },
            if cmd.h != 0 { cmd.h } else { ih },
        );
        let (dx, dy, sx, sy) = (cmd.x, cmd.y, cmd.cell_x, cmd.cell_y);
        if dx as u64 + w as u64 > iw as u64 || dy as u64 + h as u64 > ih as u64 {
            return fail("EINVAL", "The destination rectangle is out of bounds");
        }
        if sx as u64 + w as u64 > iw as u64 || sy as u64 + h as u64 > ih as u64 {
            return fail("EINVAL", "The source rectangle is out of bounds");
        }
        if src == dst && sx.max(dx) < sx.min(dx) + w && sy.max(dy) < sy.min(dy) + h {
            return fail(
                "EINVAL",
                "The source and destination rectangles overlap and the src and destination frames are the same",
            );
        }
        let source = img.frames[src].rgba.clone();
        let replace = cmd.cursor != 0;
        self.store.update(image, |img| {
            compose(
                &mut img.frames[dst].rgba,
                iw,
                ih,
                (dx, dy),
                &source,
                iw,
                (sx, sy),
                (w, h),
                replace,
            );
            if dst == img.current {
                img.version += 1;
            }
        });
        self.changed();
        Ok(())
    }

    /// `a=d,d=f`: deletes frame `r` (default the first); `F` also deletes an image left with one.
    pub(super) fn delete_frames(&mut self, cmd: &Command, screen: usize) {
        let Some(image) = self.find(cmd, screen) else {
            return;
        };
        let count = self.store.get(image).map_or(0, |i| i.frames.len());
        if count <= 1 {
            if cmd.delete == b'F' {
                self.retain_placements(screen, |p| p.image == image, |_| true);
                self.store.remove(image);
                self.changed();
            }
            return;
        }
        let index = (cmd.rows.max(1) as usize).min(count) - 1;
        self.store.update(image, |img| {
            img.frames.remove(index);
            img.frames.shrink_to_fit();
            // Kitty compares the current frame with the removed frame's index among the frames
            // after the root, so removing the frame on display shows the one before it.
            let removed = index.saturating_sub(1);
            if img.current >= img.frames.len() {
                img.current = img.frames.len() - 1;
                img.version += 1;
            } else if removed == img.current {
                img.version += 1;
            } else if removed < img.current {
                img.current -= 1;
                img.version += 1;
            }
        });
        self.changed();
    }

    /// Advances the frames of running animations that `visible` says are on screen, on the
    /// host's millisecond clock `now`. Returns how long until the next frame is due, or `None`
    /// when nothing visible animates (so the host needn't wake).
    pub fn animate(&mut self, now: u64, visible: impl Fn(ImageId) -> bool) -> Option<u64> {
        let mut next: Option<u64> = None;
        let mut changed = false;
        for id in self.store.ids() {
            if !visible(id) {
                continue;
            }
            let due = self.store.update(id, |img| {
                let duration: u64 = img.frames.iter().map(|f| f.gap as u64).sum();
                let animatable = img.animation != Animation::Stopped
                    && img.frames.len() > 1
                    && duration > 0
                    && (img.max_loops == 0 || img.loops < img.max_loops);
                if !animatable {
                    return None;
                }
                let shown = *img.shown_at.get_or_insert(now);
                let mut due = shown + img.frames[img.current].gap as u64;
                if now >= due {
                    let mut current = img.current;
                    loop {
                        let n = (current + 1) % img.frames.len();
                        if n == 0 {
                            if img.animation == Animation::Loading {
                                return None;
                            }
                            img.loops += 1;
                            if img.max_loops != 0 && img.loops >= img.max_loops {
                                return None;
                            }
                        }
                        current = n;
                        if img.frames[current].gap != 0 {
                            break;
                        }
                    }
                    img.current = current;
                    img.version += 1;
                    img.shown_at = Some(now);
                    changed = true;
                    due = now + img.frames[current].gap as u64;
                }
                Some(due - now)
            });
            if let Some(Some(wait)) = due {
                next = Some(next.map_or(wait, |n| n.min(wait)));
            }
        }
        if changed {
            self.changed();
        }
        next
    }
}
