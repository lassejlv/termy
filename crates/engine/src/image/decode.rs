//! A completed upload can be decoded without borrowing the terminal. The
//! reader commits its result in stream order, before parsing subsequent bytes.
use super::{Command, Effect, FileArgs, Graphics, ImageId, ScreenInfo, iterm, load, store};

#[derive(Debug)]
pub(crate) struct Decode {
    kind: Kind,
    data: Vec<u8>,
    limit: usize,
}

#[derive(Debug)]
enum Kind {
    Batch(super::Preload),
    Kitty(Command, Target),
    Inline(FileArgs),
}

#[derive(Debug)]
pub(super) enum Target {
    Image {
        order: (u64, u32),
        answer: Command,
        query: bool,
    },
    Frame {
        image: ImageId,
        number: u32,
        answer: Command,
    },
}

pub(crate) struct Decoded(ResultData);
enum ResultData {
    Batch(super::preload::Ready),
    Kitty(Command, Target, Result<load::Pixels, load::Failure>),
    Inline(FileArgs, Option<store::Image>),
}

impl Decoded {
    pub fn is_batch(&self) -> bool {
        matches!(self.0, ResultData::Batch(_))
    }
}
impl Decode {
    pub fn batch(queue: super::Preload, limit: usize) -> Self {
        Self {
            kind: Kind::Batch(queue),
            limit,
            data: Vec::new(),
        }
    }
    pub fn prepare(self) -> Decoded {
        let Self { kind, data, limit } = self;
        Decoded(match kind {
            Kind::Batch(queue) => ResultData::Batch(queue.prepare(limit)),
            Kind::Kitty(cmd, target) => {
                let pixels = load::decode(&cmd, data, limit);
                ResultData::Kitty(cmd, target, pixels)
            }
            Kind::Inline(args) => ResultData::Inline(args, iterm::decode(&data, 0, limit)),
        })
    }
}

impl Graphics {
    pub(super) fn decode_kitty(
        &mut self,
        cmd: Command,
        data: Vec<u8>,
        target: Target,
        s: &ScreenInfo,
    ) -> Effect {
        if let Some(px) = self.ready.kitty(&cmd, &data) {
            return self.commit(Decoded(ResultData::Kitty(cmd, target, px)), s, (0, 0));
        }
        let job = Decode {
            kind: Kind::Kitty(cmd, target),
            data,
            limit: self.limit(),
        };
        if self.defer {
            self.pending = Some(Box::new(job));
            return Effect::default();
        }
        self.commit(job.prepare(), s, (0, 0))
    }

    pub fn decode_inline(
        &mut self,
        args: FileArgs,
        data: Vec<u8>,
        s: &ScreenInfo,
        size: (u16, u16),
    ) -> Effect {
        if let Some(image) = self.ready.inline(&data) {
            return self.commit(Decoded(ResultData::Inline(args, image)), s, size);
        }
        let job = Decode {
            kind: Kind::Inline(args),
            data,
            limit: self.limit(),
        };
        if self.defer {
            self.pending = Some(Box::new(job));
            return Effect::default();
        }
        self.commit(job.prepare(), s, size)
    }

    pub fn commit(&mut self, decoded: Decoded, s: &ScreenInfo, size: (u16, u16)) -> Effect {
        let before = self.generation;
        let mut effect = match decoded.0 {
            ResultData::Batch(ready) => {
                self.ready = ready;
                Effect::default()
            }
            ResultData::Kitty(
                cmd,
                Target::Image {
                    order,
                    answer,
                    query,
                },
                pixels,
            ) => self.finish_image(cmd, order, answer, query, pixels, s),
            ResultData::Kitty(
                cmd,
                Target::Frame {
                    image,
                    number,
                    answer,
                },
                pixels,
            ) => self.finish_frame(cmd, image, number, answer, pixels),
            ResultData::Inline(args, Some(mut img)) => {
                img.screen = s.index;
                let extent = self.iterm_image(&args, img, s, size);
                Effect {
                    // iTerm2 uses the pending wrap as an extra column.
                    cursor_move: extent
                        .filter(|_| args.move_cursor)
                        .map(|(x, y)| (x + u32::from(s.cursor_x == size.0), y)),
                    ..Effect::default()
                }
            }
            ResultData::Inline(_, None) => Effect::default(),
        };
        effect.changed = self.generation != before;
        effect
    }
}
