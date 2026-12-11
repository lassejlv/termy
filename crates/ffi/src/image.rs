//! Inline images (kitty graphics, sixel): the placements to draw in the viewport, the pixels
//! they show, and animation on the host's clock.

use termy_engine::{ImageId, ImagePlacement, ImageView};

use crate::abi::{Error, TermyResult, as_mut, call, query, slice_mut, write};
use crate::terminal::{TermyTerminal, terminal};

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_set_regis_reports(
    t: *mut TermyTerminal,
    enabled: bool,
) -> TermyResult {
    call(|| {
        unsafe { as_mut(t) }?.get_mut()?.set_regis_reports(enabled);
        Ok(())
    })
}

/// `termy_placement_t`: one placement to draw, in viewport cells and pixels.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TermyPlacement {
    pub image: u64,
    pub id: u32,
    pub placement: u32,
    pub x: i32,
    pub y: i32,
    pub cols: u32,
    pub rows: u32,
    pub dest: [f32; 4],
    pub src: [f32; 4],
    pub z: i32,
}

impl From<&ImagePlacement> for TermyPlacement {
    fn from(p: &ImagePlacement) -> Self {
        TermyPlacement {
            image: p.image.get(),
            id: p.id,
            placement: p.placement,
            x: p.x,
            y: p.y,
            cols: p.cols,
            rows: p.rows,
            dest: p.dest,
            src: p.src,
            z: p.z,
        }
    }
}

/// `termy_image_t`: the pixels an image shows now, borrowed from the terminal.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TermyImage {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub rgba: *const u8,
    pub len: usize,
    pub version: u32,
}

impl From<ImageView<'_>> for TermyImage {
    fn from(v: ImageView<'_>) -> Self {
        TermyImage {
            id: v.id.get(),
            width: v.width,
            height: v.height,
            rgba: v.rgba.as_ptr(),
            len: v.rgba.len(),
            version: v.version,
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_image_placements(
    t: *const TermyTerminal,
    out: *mut TermyPlacement,
    cap: usize,
) -> usize {
    query(0, || {
        let t = unsafe { terminal(t) }.ok()?;
        let out = unsafe { slice_mut(out, cap) }.ok()?;
        let mut placements = Vec::new();
        t.image_placements(&mut placements);
        for (slot, p) in out.iter_mut().zip(&placements) {
            *slot = p.into();
        }
        Some(placements.len())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_image_get(
    t: *const TermyTerminal,
    id: u64,
    out: *mut TermyImage,
) -> TermyResult {
    call(|| {
        let t = unsafe { terminal(t) }?;
        let view = t.image(ImageId::from_raw(id)).ok_or(Error::NOT_FOUND)?;
        unsafe { write(out, view.into()) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_image_count(t: *const TermyTerminal) -> usize {
    query(0, || Some(unsafe { terminal(t) }.ok()?.image_count()))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_image_generation(t: *const TermyTerminal) -> u64 {
    query(0, || Some(unsafe { terminal(t) }.ok()?.images_generation()))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_image_animate(
    t: *mut TermyTerminal,
    now_ms: u64,
    wake_after_ms: *mut u64,
) -> bool {
    query(false, || {
        let next = unsafe { as_mut(t) }
            .ok()?
            .get_mut()
            .ok()?
            .animate_images(now_ms);
        if let Some(ms) = next {
            unsafe { write(wake_after_ms, ms) }.ok()?;
        }
        Some(next.is_some())
    })
}
