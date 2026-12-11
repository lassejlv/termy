//! URLs and file paths in plain text, found on demand (`termy_detect_at`, `termy_detect_viewport`).

use std::ffi::c_char;

use termy_engine::Point;
use termy_engine::detect::{DetectOptions, Detected, Kind};

use crate::abi::{Error, TermyResult, call, copy_out, slice_mut, write, write_str};
use crate::selection::TermyPoint;
use crate::terminal::{TermyTerminal, terminal};

pub const TERMY_DETECT_URLS: u32 = 0x01;
pub const TERMY_DETECT_PATHS: u32 = 0x02;

pub const TERMY_DETECTED_URL: u32 = 0;
pub const TERMY_DETECTED_PATH: u32 = 1;

/// `termy_detected_t`: a URL or path's first and last cell, and a path's `:line:col`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TermyDetected {
    pub start: TermyPoint,
    pub end: TermyPoint,
    pub kind: u32,
    pub line: u32,
    pub column: u32,
}

impl From<&Detected> for TermyDetected {
    fn from(d: &Detected) -> Self {
        TermyDetected {
            start: d.start.into(),
            end: d.end.into(),
            kind: match d.kind {
                Kind::Url => TERMY_DETECTED_URL,
                Kind::Path => TERMY_DETECTED_PATH,
            },
            line: d.line.unwrap_or(0),
            column: d.column.unwrap_or(0),
        }
    }
}

fn options(what: u32) -> Result<DetectOptions, Error> {
    if what & !(TERMY_DETECT_URLS | TERMY_DETECT_PATHS) != 0 {
        return Err(Error::INVALID);
    }
    Ok(DetectOptions {
        urls: what & TERMY_DETECT_URLS != 0,
        paths: what & TERMY_DETECT_PATHS != 0,
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_detect_at(
    t: *const TermyTerminal,
    line: u64,
    col: u16,
    what: u32,
    out: *mut TermyDetected,
    buf: *mut u8,
    cap: usize,
    len: *mut usize,
) -> TermyResult {
    call(|| {
        let options = options(what)?;
        let d = unsafe { terminal(t) }?
            .detect_at(Point { line, col }, options)
            .ok_or(Error::NOT_FOUND)?;
        unsafe { write(out, (&d).into()) }?;
        let mut text = Vec::with_capacity(d.target.len() + 1);
        for s in std::iter::once(&d.target).chain(&d.candidates) {
            text.extend_from_slice(s.as_bytes());
            text.push(0);
        }
        unsafe { copy_out(&text, buf, cap, len) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_detect_viewport(
    t: *const TermyTerminal,
    what: u32,
    out: *mut TermyDetected,
    cap: usize,
    count: *mut usize,
) -> TermyResult {
    call(|| {
        let options = options(what)?;
        let found = unsafe { terminal(t) }?.detect_viewport(options);
        unsafe { write(count, found.len()) }?;
        let out = unsafe { slice_mut(out, cap) }?;
        for (slot, d) in out.iter_mut().zip(&found) {
            *slot = d.into();
        }
        if found.len() > cap {
            return Err(Error::TOO_SMALL);
        }
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_cwd(
    t: *const TermyTerminal,
    ptr: *mut *const c_char,
    len: *mut usize,
) -> TermyResult {
    call(|| {
        let cwd = unsafe { terminal(t) }?.cwd();
        unsafe { write_str(cwd, ptr, len) }
    })
}
