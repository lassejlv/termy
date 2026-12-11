//! The window as programs see it: XTWINOPS window operations, the window state the reports
//! answer from, the icon label, and the security policy for risky sequences.

use std::ffi::c_char;

use termy_engine::{
    Event, FontRequest, FullScreen, Maximize, SecurityPolicy, WindowOp, WindowState,
};

use crate::abi::{Error, TermyResult, as_mut, as_ref, call, query, utf8, write};
use crate::config::{TermyConfig, config};
use crate::terminal::{TermyTerminal, terminal};

pub type TermyWindowOpKind = u32;
pub const TERMY_WINDOW_DEICONIFY: TermyWindowOpKind = 1;
pub const TERMY_WINDOW_ICONIFY: TermyWindowOpKind = 2;
pub const TERMY_WINDOW_MOVE: TermyWindowOpKind = 3;
pub const TERMY_WINDOW_RAISE: TermyWindowOpKind = 5;
pub const TERMY_WINDOW_LOWER: TermyWindowOpKind = 6;
pub const TERMY_WINDOW_RESTORE: TermyWindowOpKind = 7;
pub const TERMY_WINDOW_MAXIMIZE: TermyWindowOpKind = 8;
pub const TERMY_WINDOW_MAXIMIZE_VERTICALLY: TermyWindowOpKind = 9;
pub const TERMY_WINDOW_MAXIMIZE_HORIZONTALLY: TermyWindowOpKind = 10;
pub const TERMY_WINDOW_FULL_SCREEN_EXIT: TermyWindowOpKind = 11;
pub const TERMY_WINDOW_FULL_SCREEN_ENTER: TermyWindowOpKind = 12;
pub const TERMY_WINDOW_FULL_SCREEN_TOGGLE: TermyWindowOpKind = 13;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TermyWindowOp {
    pub kind: TermyWindowOpKind,
    pub x: i32,
    pub y: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TermyWindowState {
    pub iconified: bool,
    pub has_position: bool,
    pub x: i32,
    pub y: i32,
    pub screen_width: u32,
    pub screen_height: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TermySecurityPolicy {
    pub allow_title_report: bool,
    pub allow_udk: bool,
    pub allow_font_change: bool,
    pub allow_log_file: bool,
}

impl From<SecurityPolicy> for TermySecurityPolicy {
    fn from(p: SecurityPolicy) -> Self {
        TermySecurityPolicy {
            allow_title_report: p.allow_title_report,
            allow_udk: p.allow_udk,
            allow_font_change: p.allow_font_change,
            allow_log_file: p.allow_log_file,
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_event_window_op(
    t: *const TermyTerminal,
    out: *mut TermyWindowOp,
) -> TermyResult {
    call(|| {
        let Some(Event::WindowOp(op)) = &unsafe { as_ref(t) }?.event else {
            return Err(Error::NOT_FOUND);
        };
        let (kind, (x, y)) = match *op {
            WindowOp::Deiconify => (TERMY_WINDOW_DEICONIFY, (0, 0)),
            WindowOp::Iconify => (TERMY_WINDOW_ICONIFY, (0, 0)),
            WindowOp::Move { x, y } => (TERMY_WINDOW_MOVE, (x, y)),
            WindowOp::Raise => (TERMY_WINDOW_RAISE, (0, 0)),
            WindowOp::Lower => (TERMY_WINDOW_LOWER, (0, 0)),
            WindowOp::Maximize(how) => (
                match how {
                    Maximize::Restore => TERMY_WINDOW_RESTORE,
                    Maximize::Both => TERMY_WINDOW_MAXIMIZE,
                    Maximize::Vertically => TERMY_WINDOW_MAXIMIZE_VERTICALLY,
                    Maximize::Horizontally => TERMY_WINDOW_MAXIMIZE_HORIZONTALLY,
                },
                (0, 0),
            ),
            WindowOp::FullScreen(how) => (
                match how {
                    FullScreen::Exit => TERMY_WINDOW_FULL_SCREEN_EXIT,
                    FullScreen::Enter => TERMY_WINDOW_FULL_SCREEN_ENTER,
                    FullScreen::Toggle => TERMY_WINDOW_FULL_SCREEN_TOGGLE,
                },
                (0, 0),
            ),
        };
        unsafe { write(out, TermyWindowOp { kind, x, y }) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_set_window_state(
    t: *mut TermyTerminal,
    state: *const TermyWindowState,
) -> TermyResult {
    call(|| {
        let s = unsafe { as_ref(state) }?;
        let screen = (s.screen_width > 0 && s.screen_height > 0)
            .then_some((s.screen_width, s.screen_height));
        unsafe { as_mut(t) }?
            .get_mut()?
            .set_window_state(WindowState {
                iconified: s.iconified,
                position: s.has_position.then_some((s.x, s.y)),
                screen,
            });
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_icon_name(
    t: *const TermyTerminal,
    len: *mut usize,
) -> *const c_char {
    query(std::ptr::null(), || {
        let icon = unsafe { terminal(t) }.ok()?.icon_name();
        unsafe { write(len, icon.len()) }.ok()?;
        Some(icon.as_ptr().cast())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_security_policy(
    t: *const TermyTerminal,
    out: *mut TermySecurityPolicy,
) -> TermyResult {
    call(|| {
        let policy = unsafe { terminal(t) }?.security_policy();
        unsafe { write(out, policy.into()) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_set_security_policy(
    t: *mut TermyTerminal,
    policy: *const TermySecurityPolicy,
) -> TermyResult {
    call(|| {
        let p = unsafe { as_ref(policy) }?;
        unsafe { as_mut(t) }?
            .get_mut()?
            .set_security_policy(SecurityPolicy {
                allow_title_report: p.allow_title_report,
                allow_udk: p.allow_udk,
                allow_font_change: p.allow_font_change,
                allow_log_file: p.allow_log_file,
            });
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_config_security(
    c: *const TermyConfig,
    out: *mut TermySecurityPolicy,
) -> TermyResult {
    call(|| {
        let policy = unsafe { config(c) }?.security;
        unsafe { write(out, policy.into()) }
    })
}

pub type TermyFontRequestKind = u32;
pub const TERMY_FONT_SET: TermyFontRequestKind = 1;
pub const TERMY_FONT_STEP: TermyFontRequestKind = 2;
pub const TERMY_FONT_RESET: TermyFontRequestKind = 3;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TermyFontRequest {
    pub kind: TermyFontRequestKind,
    pub size: f32,
    pub steps: i32,
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_event_font(
    t: *const TermyTerminal,
    out: *mut TermyFontRequest,
) -> TermyResult {
    call(|| {
        let Some(Event::FontChange(request)) = &unsafe { as_ref(t) }?.event else {
            return Err(Error::NOT_FOUND);
        };
        let out_request = match request {
            FontRequest::Set { size, .. } => TermyFontRequest {
                kind: TERMY_FONT_SET,
                size: size.unwrap_or(0.0),
                steps: 0,
            },
            FontRequest::Step(steps) => TermyFontRequest {
                kind: TERMY_FONT_STEP,
                size: 0.0,
                steps: *steps,
            },
            FontRequest::Reset => TermyFontRequest {
                kind: TERMY_FONT_RESET,
                size: 0.0,
                steps: 0,
            },
        };
        unsafe { write(out, out_request) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_set_font(
    t: *mut TermyTerminal,
    family: *const c_char,
    family_len: usize,
    size: f32,
) -> TermyResult {
    call(|| {
        let family = unsafe { utf8(family, family_len) }?;
        unsafe { as_mut(t) }?.get_mut()?.set_font(family, size);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_set_utf8(t: *mut TermyTerminal, utf8: bool) -> TermyResult {
    call(|| {
        unsafe { as_mut(t) }?.get_mut()?.set_utf8(utf8);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_sync_deadline_ms(t: *const TermyTerminal) -> i64 {
    query(-1, || {
        let deadline = unsafe { terminal(t) }.ok()?.sync_deadline()?;
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        Some(i64::try_from(left.as_millis()).unwrap_or(i64::MAX))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_flush_sync(t: *mut TermyTerminal) -> bool {
    query(false, || {
        Some(unsafe { as_mut(t) }.ok()?.get_mut().ok()?.flush_sync())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_commit_sync_if_due(t: *mut TermyTerminal) -> bool {
    query(false, || {
        let t = unsafe { as_mut(t) }.ok()?.get_mut().ok()?;
        Some(t.commit_sync_if_due(std::time::Instant::now()))
    })
}
