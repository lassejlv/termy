//! iTerm2's inline images (OSC 1337 `File=`, and `MultipartFile=` / `FilePart=` / `FileEnd`
//! for large files): the arguments, iTerm2's sizing (cells, pixels, percent of the session or
//! the image's own size, with or without its aspect ratio), and decoding PNG, JPEG and GIF
//! (animated GIFs become animations) into the image store.

use super::placement::CellSize;
use super::store::{Animation, Frame, Image};
use super::{Graphics, ImageId, MAX_SIDE, ScreenInfo, gif, jpeg, png};

/// One dimension of an inline image as the program asked for it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Size {
    #[default]
    Auto,
    Cells(u32),
    Pixels(u32),
    Percent(u32),
}

impl Size {
    fn parse(v: &str) -> Size {
        let num = |s: &str| s.parse::<u32>().ok();
        if v == "auto" {
            Size::Auto
        } else if let Some(n) = v.strip_suffix("px").and_then(num) {
            Size::Pixels(n)
        } else if let Some(n) = v.strip_suffix('%').and_then(num) {
            Size::Percent(n.min(100))
        } else {
            num(v).map_or(Size::Auto, Size::Cells)
        }
    }

    /// Pixels, given a cell's and the session's extent in this direction.
    fn pixels(self, cell: u32, session: u32) -> Option<u32> {
        match self {
            Size::Auto => None,
            Size::Cells(n) => Some(n.saturating_mul(cell)),
            Size::Pixels(n) => Some(n),
            Size::Percent(p) => Some((u64::from(session) * u64::from(p) / 100) as u32),
        }
        .map(|v| v.clamp(1, MAX_SIDE * 4))
    }
}

/// The arguments of `File=` or `MultipartFile=`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileArgs {
    pub name: String,
    pub size: Option<usize>,
    pub width: Size,
    pub height: Size,
    pub preserve_aspect: bool,
    pub inline: bool,
    pub move_cursor: bool,
}

impl FileArgs {
    /// `key=value` pairs separated by `;`; unknown keys are ignored, as iTerm2 does.
    pub fn parse(args: &[u8]) -> FileArgs {
        let mut out = FileArgs {
            name: String::new(),
            size: None,
            width: Size::Auto,
            height: Size::Auto,
            preserve_aspect: true,
            inline: false,
            move_cursor: true,
        };
        let text = String::from_utf8_lossy(args);
        for pair in text.split(';') {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            match key {
                "name" => {
                    out.name = crate::base64::decode(value.as_bytes())
                        .map(|b| String::from_utf8_lossy(&b).into_owned())
                        .unwrap_or_default()
                }
                "size" => out.size = value.parse().ok(),
                "width" => out.width = Size::parse(value),
                "height" => out.height = Size::parse(value),
                "preserveAspectRatio" => out.preserve_aspect = value != "0",
                "inline" => out.inline = value == "1",
                "doNotMoveCursor" => out.move_cursor = value != "1",
                _ => {}
            }
        }
        out
    }
}

/// A multipart transfer in progress.
#[derive(Debug)]
pub(crate) struct Upload {
    pub args: FileArgs,
    pub data: Vec<u8>,
}

/// Decodes PNG, JPEG or GIF bytes into a store image for `screen`.
fn decode(data: &[u8], screen: usize, budget: usize) -> Option<Image> {
    if data.starts_with(b"\x89PNG") {
        let png = png::decode(data, MAX_SIDE, budget).ok()?;
        return Some(Image::from_frame(
            screen, 0, 0, png.width, png.height, png.rgba,
        ));
    }
    if data.starts_with(&[0xff, 0xd8]) {
        let jpeg = jpeg::decode(data, MAX_SIDE, budget).ok()?;
        return Some(Image::from_frame(
            screen,
            0,
            0,
            jpeg.width,
            jpeg.height,
            jpeg.rgba,
        ));
    }
    if data.starts_with(b"GIF8") {
        let gif = gif::decode(data, MAX_SIDE, budget).ok()?;
        let mut frames = gif.frames.into_iter();
        let (rgba, gap) = frames.next()?;
        let mut image = Image::from_frame(screen, 0, 0, gif.width, gif.height, rgba);
        if frames.len() > 0 {
            image.frames[0].gap = gap;
            image
                .frames
                .extend(frames.map(|(rgba, gap)| Frame { gap, rgba }));
            image.animation = Animation::Running;
            image.max_loops = gif.loops;
        }
        return Some(image);
    }
    None
}

/// iTerm2's size in pixels for an image of `w` x `h` pixels in a session of `cols` x `rows`
/// cells.
fn size(
    args: &FileArgs,
    (w, h): (u32, u32),
    cell: CellSize,
    (cols, rows): (u16, u16),
) -> (u32, u32) {
    let (sw, sh) = (cols as u32 * cell.width, rows as u32 * cell.height);
    let want_w = args.width.pixels(cell.width, sw);
    let want_h = args.height.pixels(cell.height, sh);
    let scale =
        |v: u32, num: u32, den: u32| ((v as u64 * num as u64 / den.max(1) as u64) as u32).max(1);
    let (tw, th) = match (want_w, want_h) {
        // Its own size, narrowed to the session's width.
        (None, None) if w > sw && sw > 0 => (sw, scale(h, sw, w)),
        (None, None) => (w, h),
        (Some(tw), None) if args.preserve_aspect => (tw, scale(h, tw, w)),
        (None, Some(th)) if args.preserve_aspect => (scale(w, th, h), th),
        (Some(tw), None) => (tw, h),
        (None, Some(th)) => (w, th),
        (Some(tw), Some(th)) if args.preserve_aspect => {
            if tw as u64 * h as u64 <= th as u64 * w as u64 {
                (tw, scale(h, tw, w))
            } else {
                (scale(w, th, h), th)
            }
        }
        (Some(tw), Some(th)) => (tw, th),
    };
    (tw.max(1), th.max(1))
}

impl Graphics {
    /// Shows the file as an inline image at the cursor; the cells it covers, or `None` when
    /// the data is no image the engine decodes (or too large).
    pub fn iterm_image(
        &mut self,
        args: &FileArgs,
        data: &[u8],
        s: &ScreenInfo,
        session: (u16, u16),
    ) -> Option<(u32, u32)> {
        let image = decode(data, s.index, self.store.limit())?;
        let animated = image.frames.len() > 1;
        let px = size(args, (image.width, image.height), s.cell, session);
        // Aspect-ratio expansion can exceed the requested side limit by the
        // entire height of a one-pixel-wide source.
        let footprint = (px.0.div_ceil(s.cell.width), px.1.div_ceil(s.cell.height));
        if footprint.0 > MAX_SIDE || footprint.1 > MAX_SIDE {
            return None;
        }
        let at = (s.cursor_line, s.cursor_x);
        // Text overwrites an image cell by cell, as in iTerm2 (not animations' other frames).
        let id: ImageId = self.place_image(at, image, ((0, 0), Some(px)), !animated, s.cell);
        self.store.get(id)?;
        Some(footprint)
    }

    /// `MultipartFile=`: a transfer starts (replacing an unfinished one).
    pub fn iterm_begin(&mut self, args: FileArgs) {
        self.iterm = Some(Upload {
            args,
            data: Vec::new(),
        });
    }

    /// `FilePart=`: more base64 data; a transfer past the image budget is dropped.
    pub fn iterm_part(&mut self, base64: &[u8]) {
        let limit = self.store.limit();
        let Some(up) = &mut self.iterm else {
            return;
        };
        match crate::base64::decode(base64) {
            Some(part) if up.data.len() + part.len() <= limit => up.data.extend_from_slice(&part),
            _ => self.iterm = None,
        }
    }

    /// `FileEnd`: the finished transfer, if one was in progress.
    pub fn iterm_end(&mut self) -> Option<Upload> {
        self.iterm.take()
    }
}

crate::snapshot::variants!(Size { 0=>Auto, 1=>Cells(n), 2=>Pixels(n), 3=>Percent(n) });
crate::snapshot::record!(FileArgs {
    name,
    size,
    width,
    height,
    preserve_aspect,
    inline,
    move_cursor
});
crate::snapshot::record!(Upload { args, data });
