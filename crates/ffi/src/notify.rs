//! kitty desktop notifications (OSC 99): the event's details and the answers.

use std::ffi::c_char;

use termy_engine::{DesktopNotification, Event, Occasion, Urgency};

use crate::abi::{Error, TermyResult, as_mut, as_ref, call, utf8, write};
use crate::terminal::TermyTerminal;

pub type TermyUrgency = u32;
pub const TERMY_URGENCY_LOW: TermyUrgency = 0;
pub const TERMY_URGENCY_NORMAL: TermyUrgency = 1;
pub const TERMY_URGENCY_CRITICAL: TermyUrgency = 2;

pub type TermyOccasion = u32;
pub const TERMY_OCCASION_ALWAYS: TermyOccasion = 0;
pub const TERMY_OCCASION_UNFOCUSED: TermyOccasion = 1;
pub const TERMY_OCCASION_INVISIBLE: TermyOccasion = 2;

/// A UTF-8 string borrowed from the current event.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TermyStr {
    pub ptr: *const c_char,
    pub len: usize,
}

impl TermyStr {
    pub(crate) fn of(s: Option<&str>) -> TermyStr {
        s.map_or(
            TermyStr {
                ptr: std::ptr::null(),
                len: 0,
            },
            |s| TermyStr {
                ptr: s.as_ptr().cast(),
                len: s.len(),
            },
        )
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TermyDesktopNotification {
    pub id: TermyStr,
    pub title: TermyStr,
    pub body: TermyStr,
    pub app_name: TermyStr,
    pub types: TermyStr,
    pub icon_names: TermyStr,
    pub icon_id: TermyStr,
    pub buttons: TermyStr,
    pub sound: TermyStr,
    pub urgency: TermyUrgency,
    pub occasion: TermyOccasion,
    pub expires_ms: i64,
    pub focus: bool,
    pub report: bool,
    pub report_close: bool,
}

/// The notification event's lists, each joined by '\n' for C (no entry holds a newline).
pub(crate) struct Joined {
    types: String,
    icon_names: String,
    buttons: String,
}

impl Joined {
    pub(crate) fn of(n: &DesktopNotification) -> Joined {
        Joined {
            types: n.types.join("\n"),
            icon_names: n.icon_names.join("\n"),
            buttons: n.buttons.join("\n"),
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_event_notification(
    t: *const TermyTerminal,
    out: *mut TermyDesktopNotification,
) -> TermyResult {
    call(|| {
        let t = unsafe { as_ref(t) }?;
        let (Some(Event::DesktopNotification(n)), Some(joined)) = (&t.event, &t.joined) else {
            return Err(Error::NOT_FOUND);
        };
        let list = |s: &str| TermyStr::of((!s.is_empty()).then_some(s));
        let notification = TermyDesktopNotification {
            id: TermyStr::of(n.id.as_deref()),
            title: TermyStr::of(Some(&n.title)),
            body: TermyStr::of(Some(&n.body)),
            app_name: TermyStr::of(n.app_name.as_deref()),
            types: list(&joined.types),
            icon_names: list(&joined.icon_names),
            icon_id: TermyStr::of(n.icon_id.as_deref()),
            buttons: list(&joined.buttons),
            sound: TermyStr::of(n.sound.as_deref()),
            urgency: match n.urgency {
                Urgency::Low => TERMY_URGENCY_LOW,
                Urgency::Normal => TERMY_URGENCY_NORMAL,
                Urgency::Critical => TERMY_URGENCY_CRITICAL,
            },
            occasion: match n.occasion {
                Occasion::Always => TERMY_OCCASION_ALWAYS,
                Occasion::Unfocused => TERMY_OCCASION_UNFOCUSED,
                Occasion::Invisible => TERMY_OCCASION_INVISIBLE,
            },
            expires_ms: n.expires_ms.map_or(-1, i64::from),
            focus: n.focus,
            report: n.report,
            report_close: n.report_close,
        };
        unsafe { write(out, notification) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_notification_activated(
    t: *mut TermyTerminal,
    id: *const c_char,
    id_len: usize,
    button: i32,
) -> TermyResult {
    call(|| {
        let id = unsafe { utf8(id, id_len) }?;
        let button = u16::try_from(button).ok().filter(|&b| b > 0);
        unsafe { as_mut(t) }?
            .get_mut()?
            .notification_activated(id, button);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_notification_closed(
    t: *mut TermyTerminal,
    id: *const c_char,
    id_len: usize,
    untracked: bool,
) -> TermyResult {
    call(|| {
        let id = unsafe { utf8(id, id_len) }?;
        unsafe { as_mut(t) }?
            .get_mut()?
            .notification_closed(id, untracked);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_answer_notifications_alive(
    t: *mut TermyTerminal,
    query_id: *const c_char,
    query_id_len: usize,
    alive: *const c_char,
    alive_len: usize,
) -> TermyResult {
    call(|| {
        let query_id = unsafe { utf8(query_id, query_id_len) }?;
        let alive = unsafe { utf8(alive, alive_len) }?;
        let ids: Vec<&str> = alive.split(',').filter(|id| !id.is_empty()).collect();
        unsafe { as_mut(t) }?
            .get_mut()?
            .answer_notifications_alive(query_id, &ids);
        Ok(())
    })
}
