//! What programs report about themselves: OSC 7501 program status records, OSC 9;4
//! progress, the OSC 22 pointer shape, XTSMPOINTER and the DECSWBV bell volume.

use std::ffi::c_char;

use termy_engine::{BlockedKind, PointerMode, ProgressState, StatusState};

use crate::abi::{Error, TermyResult, as_mut, call, query, write, write_str};
use crate::terminal::{TermyTerminal, terminal};

pub type TermyStatusState = u32;
pub const TERMY_STATUS_IDLE: TermyStatusState = 0;
pub const TERMY_STATUS_WORKING: TermyStatusState = 1;
pub const TERMY_STATUS_DONE: TermyStatusState = 2;
pub const TERMY_STATUS_BLOCKED: TermyStatusState = 3;
pub const TERMY_STATUS_ERROR: TermyStatusState = 4;

pub type TermyProgressState = u32;
pub const TERMY_PROGRESS_NONE: TermyProgressState = 0;
pub const TERMY_PROGRESS_NORMAL: TermyProgressState = 1;
pub const TERMY_PROGRESS_ERROR: TermyProgressState = 2;
pub const TERMY_PROGRESS_INDETERMINATE: TermyProgressState = 3;
pub const TERMY_PROGRESS_PAUSED: TermyProgressState = 4;

pub type TermyPointerHide = u32;
pub const TERMY_POINTER_HIDE_NEVER: TermyPointerHide = 0;
pub const TERMY_POINTER_HIDE_UNLESS_TRACKING: TermyPointerHide = 1;
pub const TERMY_POINTER_HIDE_ALWAYS: TermyPointerHide = 2;
pub const TERMY_POINTER_HIDE_EVEN_OUTSIDE: TermyPointerHide = 3;

pub type TermyBlockedKind = u32;
pub const TERMY_BLOCKED_NONE: TermyBlockedKind = 0;
pub const TERMY_BLOCKED_PERMISSION: TermyBlockedKind = 1;
pub const TERMY_BLOCKED_QUESTION: TermyBlockedKind = 2;
pub const TERMY_BLOCKED_AUTH: TermyBlockedKind = 3;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TermyStatusRecord {
    pub id: *const c_char,
    pub id_len: usize,
    pub state: TermyStatusState,
    pub kind: TermyBlockedKind,
    pub progress: i32,
    pub app: *const c_char,
    pub app_len: usize,
    pub title: *const c_char,
    pub title_len: usize,
    pub msg: *const c_char,
    pub msg_len: usize,
    pub indicator: i32,
    pub title_color: i32,
}

/// 0xRRGGBB, or -1 for none.
fn rgb_or_none(c: Option<termy_engine::Rgb>) -> i32 {
    c.map_or(-1, |c| (c.r as i32) << 16 | (c.g as i32) << 8 | c.b as i32)
}

fn str_parts(s: Option<&str>) -> (*const c_char, usize) {
    s.map_or((std::ptr::null(), 0), |s| (s.as_ptr().cast(), s.len()))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_status_count(t: *const TermyTerminal) -> usize {
    query(0, || {
        Some(
            unsafe { terminal(t) }
                .ok()?
                .program_status()
                .records()
                .len(),
        )
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_status_record(
    t: *const TermyTerminal,
    index: usize,
    out: *mut TermyStatusRecord,
) -> TermyResult {
    call(|| {
        let status = unsafe { terminal(t) }?.program_status();
        let record = status.records().get(index).ok_or(Error::NOT_FOUND)?;
        let (id, id_len) = (record.id().as_ptr().cast(), record.id().len());
        let (app, app_len) = str_parts(status.app(record));
        let (title, title_len) = str_parts(record.title());
        let (msg, msg_len) = str_parts(record.msg());
        let out_record = TermyStatusRecord {
            id,
            id_len,
            state: match record.state() {
                StatusState::Idle => TERMY_STATUS_IDLE,
                StatusState::Working => TERMY_STATUS_WORKING,
                StatusState::Done => TERMY_STATUS_DONE,
                StatusState::Blocked => TERMY_STATUS_BLOCKED,
                StatusState::Error => TERMY_STATUS_ERROR,
            },
            kind: match record.kind() {
                None => TERMY_BLOCKED_NONE,
                Some(BlockedKind::Permission) => TERMY_BLOCKED_PERMISSION,
                Some(BlockedKind::Question) => TERMY_BLOCKED_QUESTION,
                Some(BlockedKind::Auth) => TERMY_BLOCKED_AUTH,
            },
            progress: record.progress().map_or(-1, i32::from),
            app,
            app_len,
            title,
            title_len,
            msg,
            msg_len,
            indicator: rgb_or_none(record.indicator()),
            title_color: rgb_or_none(record.title_color()),
        };
        unsafe { write(out, out_record) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_program_exited(t: *mut TermyTerminal) -> TermyResult {
    call(|| {
        unsafe { as_mut(t) }?.get_mut()?.program_exited();
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_progress(
    t: *const TermyTerminal,
    state: *mut TermyProgressState,
    value: *mut u8,
) -> TermyResult {
    call(|| {
        let progress = unsafe { terminal(t) }?.progress();
        let s = match progress.state {
            ProgressState::None => TERMY_PROGRESS_NONE,
            ProgressState::Normal => TERMY_PROGRESS_NORMAL,
            ProgressState::Error => TERMY_PROGRESS_ERROR,
            ProgressState::Indeterminate => TERMY_PROGRESS_INDETERMINATE,
            ProgressState::Paused => TERMY_PROGRESS_PAUSED,
        };
        unsafe { write(state, s) }?;
        unsafe { write(value, progress.value) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_pointer_shape(
    t: *const TermyTerminal,
    name: *mut *const c_char,
    len: *mut usize,
) -> TermyResult {
    call(|| {
        let shape = unsafe { terminal(t) }?.pointer_shape();
        unsafe { write_str(shape.map(|s| s.name()), name, len) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_pointer_hide(t: *const TermyTerminal) -> TermyPointerHide {
    query(TERMY_POINTER_HIDE_UNLESS_TRACKING, || {
        Some(match unsafe { terminal(t) }.ok()?.pointer_mode() {
            PointerMode::Never => TERMY_POINTER_HIDE_NEVER,
            PointerMode::UnlessTracking => TERMY_POINTER_HIDE_UNLESS_TRACKING,
            PointerMode::Always => TERMY_POINTER_HIDE_ALWAYS,
            PointerMode::Hidden => TERMY_POINTER_HIDE_EVEN_OUTSIDE,
        })
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_bell_volume(t: *const TermyTerminal) -> u8 {
    query(8, || Some(unsafe { terminal(t) }.ok()?.bell_volume()))
}
