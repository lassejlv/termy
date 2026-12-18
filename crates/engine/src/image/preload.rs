//! During synchronized output the marker parser already sees complete
//! uploads. Decode direct transfers outside the lock before the one atomic
//! replay. Only reuse a result on an exact input match. File reads, validation,
//! placement, replies and all other effects stay with the authoritative parser.
use super::{Command, FileArgs, command, iterm, load, store};
use std::collections::VecDeque;

const MAX_JOBS: usize = 32;

#[derive(Default, Debug)]
pub(crate) struct Preload {
    kitty: Option<(Command, Vec<u8>)>,
    inline: Option<Vec<u8>>,
    jobs: Vec<(Option<Command>, Vec<u8>)>,
}

impl Preload {
    pub fn is_empty(&self) -> bool {
        self.jobs.is_empty()
    }

    pub fn apc(&mut self, bytes: &[u8]) {
        if self.jobs.len() >= MAX_JOBS {
            return;
        }
        let pending = self.kitty.as_ref().map(|(cmd, _)| cmd);
        let Some((cmd, payload)) = command::parse(bytes, pending) else {
            return;
        };
        if !matches!(cmd.action, b't' | b'T' | b'q' | b'f') || cmd.medium != b'd' {
            return;
        }
        let more = cmd.more;
        let (start, data) = if let Some((start, mut bytes)) = self.kitty.take() {
            bytes.extend_from_slice(&payload);
            (start, bytes)
        } else {
            (cmd, payload)
        };
        if more {
            self.kitty = Some((start, data));
        } else if load::check_start(&start).is_ok() {
            self.jobs.push((Some(start), data));
        }
    }

    pub fn osc(&mut self, bytes: &[u8]) {
        if self.jobs.len() >= MAX_JOBS {
            return;
        }
        let Some(command) = bytes.strip_prefix(b"1337;") else {
            return;
        };
        if let Some(value) = command.strip_prefix(b"File=") {
            if let Some(i) = value.iter().position(|&b| b == b':')
                && FileArgs::parse(&value[..i]).inline
                && let Some(data) = crate::base64::decode(&value[i + 1..])
            {
                self.jobs.push((None, data));
            }
        } else if let Some(args) = command.strip_prefix(b"MultipartFile=") {
            self.inline = FileArgs::parse(args).inline.then(Vec::new);
        } else if let Some(part) = command.strip_prefix(b"FilePart=") {
            if let Some(buf) = &mut self.inline
                && let Some(data) = crate::base64::decode(part)
            {
                buf.extend(data);
            }
        } else if command == b"FileEnd"
            && let Some(data) = self.inline.take()
        {
            self.jobs.push((None, data));
        }
    }

    pub fn prepare(self, limit: usize) -> Ready {
        let mut ready = Ready::default();
        let mut remaining = limit;
        for (command, data) in self.jobs {
            if remaining == 0 {
                break;
            }
            if let Some(cmd) = command {
                let pixels = load::decode(&cmd, data.clone(), remaining);
                if let Ok(px) = &pixels {
                    remaining = remaining.saturating_sub(px.rgba.capacity());
                } else if remaining != limit {
                    break;
                }
                ready.kitty.push_back((cmd, data, pixels));
            } else {
                let image = iterm::decode(&data, 0, remaining);
                if let Some(img) = &image {
                    remaining = remaining.saturating_sub(img.cost());
                } else if remaining != limit {
                    break;
                }
                ready.inline.push_back((data, image));
            }
        }
        ready
    }
}

type Pixels = Result<load::Pixels, load::Failure>;
#[derive(Debug, Default)]
pub(crate) struct Ready {
    kitty: VecDeque<(Command, Vec<u8>, Pixels)>,
    inline: VecDeque<(Vec<u8>, Option<store::Image>)>,
}

impl Ready {
    pub(super) fn kitty(&mut self, cmd: &Command, data: &[u8]) -> Option<Pixels> {
        let (start, bytes, px) = self.kitty.pop_front()?;
        (start.width == cmd.width
            && start.height == cmd.height
            && start.size == cmd.size
            && start.compressed == cmd.compressed
            && start.format == cmd.format
            && bytes == data)
            .then_some(px)
    }
    pub(super) fn inline(&mut self, data: &[u8]) -> Option<Option<store::Image>> {
        let (bytes, image) = self.inline.pop_front()?;
        (bytes == data).then_some(image)
    }
}
