//! The terminal handle: lifecycle, feeding, cursor, title, replies, events and modes.

use std::collections::VecDeque;
use std::ffi::c_char;
use std::ptr::NonNull;

use termy_engine::{
    Attention, ClipboardPolicy, ClipboardRead, ColorScheme, Config, CursorShape, Event,
    FontRequest, Terminal, TerminalOptions,
};

use crate::abi::{
    Error, TERMY_ERR_INVALID, TermyResult, as_mut, as_ref, call, copy_out, query, slice, write,
};
use crate::config::TermyConfig;
use crate::input::TermyInputModes;

pub type TermyCursorShape = u32;
pub const TERMY_CURSOR_BLOCK: TermyCursorShape = 0;
pub const TERMY_CURSOR_UNDERLINE: TermyCursorShape = 1;
pub const TERMY_CURSOR_BAR: TermyCursorShape = 2;

pub type TermyEventKind = u32;
pub const TERMY_EVENT_TITLE: TermyEventKind = 1;
pub const TERMY_EVENT_BELL: TermyEventKind = 2;
pub const TERMY_EVENT_CLIPBOARD_STORE: TermyEventKind = 3;
pub const TERMY_EVENT_CLIPBOARD_LOAD: TermyEventKind = 4;
pub const TERMY_EVENT_CWD: TermyEventKind = 5;
pub const TERMY_EVENT_NOTIFICATION: TermyEventKind = 6;
pub const TERMY_EVENT_RESIZE_REQUEST: TermyEventKind = 7;
pub const TERMY_EVENT_CLIPBOARD_READ_REQUEST: TermyEventKind = 8;
pub const TERMY_EVENT_PROGRAM_STATUS: TermyEventKind = 9;
pub const TERMY_EVENT_PROGRESS: TermyEventKind = 10;
pub const TERMY_EVENT_POINTER_SHAPE: TermyEventKind = 11;
pub const TERMY_EVENT_DESKTOP_NOTIFICATION: TermyEventKind = 12;
pub const TERMY_EVENT_CLOSE_NOTIFICATION: TermyEventKind = 13;
pub const TERMY_EVENT_NOTIFICATIONS_ALIVE: TermyEventKind = 14;
pub const TERMY_EVENT_WINDOW_OP: TermyEventKind = 15;
pub const TERMY_EVENT_USER_VAR: TermyEventKind = 16;
pub const TERMY_EVENT_REMOTE_HOST: TermyEventKind = 17;
pub const TERMY_EVENT_ATTENTION: TermyEventKind = 18;
pub const TERMY_EVENT_BADGE: TermyEventKind = 19;
pub const TERMY_EVENT_FONT_CHANGE: TermyEventKind = 20;
pub const TERMY_EVENT_LOG_FILE: TermyEventKind = 21;
pub const TERMY_EVENT_LOGGING: TermyEventKind = 22;
pub const TERMY_EVENT_APP_ID: TermyEventKind = 23;
pub const TERMY_EVENT_CLIPBOARD_WRITE: TermyEventKind = 24;
pub const TERMY_EVENT_CLIPBOARD_MIME_READ: TermyEventKind = 25;
pub const TERMY_EVENT_FILE_DOWNLOAD: TermyEventKind = 26;
pub const TERMY_EVENT_TAB_COLOR: TermyEventKind = 27;
pub const TERMY_EVENT_CONTEXTS: TermyEventKind = 28;

pub type TermyClipboardRead = u32;
pub const TERMY_CLIPBOARD_READ_ALLOW: TermyClipboardRead = 0;
pub const TERMY_CLIPBOARD_READ_ASK: TermyClipboardRead = 1;
pub const TERMY_CLIPBOARD_READ_DENY: TermyClipboardRead = 2;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TermyClipboardPolicy {
    pub read: TermyClipboardRead,
    pub write: bool,
}

impl From<ClipboardPolicy> for TermyClipboardPolicy {
    fn from(policy: ClipboardPolicy) -> Self {
        let read = match policy.read {
            ClipboardRead::Allow => TERMY_CLIPBOARD_READ_ALLOW,
            ClipboardRead::Ask => TERMY_CLIPBOARD_READ_ASK,
            ClipboardRead::Deny => TERMY_CLIPBOARD_READ_DENY,
        };
        TermyClipboardPolicy {
            read,
            write: policy.write,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct TermyCursor {
    pub x: u16,
    pub y: u16,
    pub shape: TermyCursorShape,
    pub visible: bool,
    pub blinking: bool,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TermyEvent {
    pub kind: TermyEventKind,
    pub selection: u8,
    pub cols: u16,
    pub rows: u16,
    pub data: *const u8,
    pub len: usize,
}

/// What a `termy_terminal_t *` points to: a terminal (owned, or the one a session lent for
/// the duration of a callback) plus the FFI-side queues that make one-at-a-time polling and
/// partial reads possible.
pub struct TermyTerminal {
    backing: Backing,
    /// Events drained from the engine, not yet handed out.
    events: VecDeque<Event>,
    /// The event last handed out; `termy_event_t` borrows its payload.
    pub(crate) event: Option<Event>,
    /// The lists of a desktop notification event, joined for C.
    pub(crate) joined: Option<crate::notify::Joined>,
    /// OSC 5522 data C borrows.
    pub(crate) clipboard: crate::kitty_clipboard::Held,
    /// Replies taken from the engine and not yet read.
    output: Vec<u8>,
}

enum Backing {
    Owned(Box<Terminal>),
    /// Valid only while the session's lock is held by `termy_session_with_terminal`.
    Borrowed(NonNull<Terminal>),
    /// A session's handle outside its callback: every call on it fails.
    Detached,
}

impl TermyTerminal {
    pub(crate) fn restore(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let Backing::Owned(t) = &mut self.backing else {
            return Err(Error::msg(
                TERMY_ERR_INVALID,
                "cannot restore a session terminal",
            ));
        };
        t.restore(bytes)
            .map_err(|e| Error::msg(TERMY_ERR_INVALID, e.to_string()))?;
        self.events.clear();
        self.event = None;
        self.joined = None;
        self.clipboard = Default::default();
        self.output.clear();
        Ok(())
    }

    pub(crate) fn owned(terminal: Terminal) -> TermyTerminal {
        TermyTerminal::new(Backing::Owned(Box::new(terminal)))
    }

    /// A handle for a session's terminal; `attach` it before every use.
    pub(crate) fn detached() -> TermyTerminal {
        TermyTerminal::new(Backing::Detached)
    }

    fn new(backing: Backing) -> TermyTerminal {
        TermyTerminal {
            backing,
            events: VecDeque::new(),
            event: None,
            joined: None,
            clipboard: Default::default(),
            output: Vec::new(),
        }
    }

    pub(crate) fn attach(&mut self, terminal: &mut Terminal) {
        self.backing = Backing::Borrowed(NonNull::from(terminal));
    }

    pub(crate) fn detach(&mut self) {
        self.backing = Backing::Detached;
    }

    pub(crate) fn get(&self) -> Result<&Terminal, Error> {
        self.backing.get()
    }

    pub(crate) fn get_mut(&mut self) -> Result<&mut Terminal, Error> {
        self.backing.get_mut()
    }
}

impl Backing {
    fn get(&self) -> Result<&Terminal, Error> {
        match self {
            Backing::Owned(t) => Ok(t),
            // SAFETY: a borrowed handle exists only between `attach` and `detach`, while
            // the session lock keeps the terminal alive and exclusively ours.
            Backing::Borrowed(p) => Ok(unsafe { p.as_ref() }),
            Backing::Detached => Err(detached_error()),
        }
    }

    fn get_mut(&mut self) -> Result<&mut Terminal, Error> {
        match self {
            Backing::Owned(t) => Ok(t),
            // SAFETY: as in `get`.
            Backing::Borrowed(p) => Ok(unsafe { p.as_mut() }),
            Backing::Detached => Err(detached_error()),
        }
    }
}

fn detached_error() -> Error {
    Error::msg(
        TERMY_ERR_INVALID,
        "a session's terminal is only usable inside termy_session_with_terminal",
    )
}

pub(crate) unsafe fn terminal<'a>(t: *const TermyTerminal) -> Result<&'a Terminal, Error> {
    unsafe { as_ref(t) }?.get()
}

fn new_handle(opts: TerminalOptions) -> *mut TermyTerminal {
    Box::into_raw(Box::new(TermyTerminal::owned(Terminal::new(opts))))
}

pub(crate) fn shape(shape: CursorShape) -> TermyCursorShape {
    match shape {
        CursorShape::Block => TERMY_CURSOR_BLOCK,
        CursorShape::Underline => TERMY_CURSOR_UNDERLINE,
        CursorShape::Bar => TERMY_CURSOR_BAR,
    }
}

pub(crate) fn check_size(cols: u16, rows: u16) -> Result<(), Error> {
    let size = 1..=Terminal::MAX_SIZE;
    if !size.contains(&cols) || !size.contains(&rows) {
        return Err(Error::msg(
            TERMY_ERR_INVALID,
            "cols and rows must be 1 to 4096",
        ));
    }
    Ok(())
}

#[unsafe(no_mangle)]
pub extern "C" fn termy_terminal_new(
    cols: u16,
    rows: u16,
    scrollback: usize,
) -> *mut TermyTerminal {
    query(std::ptr::null_mut(), || {
        check_size(cols, rows).ok()?;
        Some(new_handle(TerminalOptions {
            cols,
            rows,
            scrollback_lines: scrollback,
            ..TerminalOptions::default()
        }))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_new_with_config(
    config: *const TermyConfig,
    cols: u16,
    rows: u16,
) -> *mut TermyTerminal {
    query(std::ptr::null_mut(), || {
        check_size(cols, rows).ok()?;
        let config = match unsafe { config.as_ref() } {
            Some(c) => &c.config,
            None => &Config::default(),
        };
        Some(new_handle(config.terminal_options(cols, rows)))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_free(t: *mut TermyTerminal) {
    query((), || {
        if t.is_null() {
            return None;
        }
        // SAFETY: `t` came from `termy_terminal_new*`; session terminals are never owned here
        // and are refused below, before `Box::from_raw` could take them.
        if !matches!(unsafe { &(*t).backing }, Backing::Owned(_)) {
            return None;
        }
        drop(unsafe { Box::from_raw(t) });
        Some(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_feed(
    t: *mut TermyTerminal,
    bytes: *const u8,
    len: usize,
) -> TermyResult {
    call(|| {
        let t = unsafe { as_mut(t) }?;
        let bytes = unsafe { slice(bytes, len) }?;
        t.get_mut()?.feed(bytes);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_resize(
    t: *mut TermyTerminal,
    cols: u16,
    rows: u16,
) -> TermyResult {
    call(|| {
        let t = unsafe { as_mut(t) }?;
        check_size(cols, rows)?;
        t.get_mut()?.resize(cols, rows);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_set_cell_pixel_size(
    t: *mut TermyTerminal,
    width: u16,
    height: u16,
) -> TermyResult {
    call(|| {
        unsafe { as_mut(t) }?
            .get_mut()?
            .set_cell_pixel_size(width, height);
        Ok(())
    })
}

pub type TermyColorScheme = u32;
pub const TERMY_COLOR_SCHEME_DARK: TermyColorScheme = 1;
pub const TERMY_COLOR_SCHEME_LIGHT: TermyColorScheme = 2;

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_set_color_scheme(
    t: *mut TermyTerminal,
    scheme: TermyColorScheme,
) -> TermyResult {
    call(|| {
        let scheme = match scheme {
            TERMY_COLOR_SCHEME_DARK => ColorScheme::Dark,
            TERMY_COLOR_SCHEME_LIGHT => ColorScheme::Light,
            _ => return Err(Error::INVALID),
        };
        unsafe { as_mut(t) }?.get_mut()?.set_color_scheme(scheme);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_color_scheme(t: *const TermyTerminal) -> TermyColorScheme {
    query(0, || {
        Some(match unsafe { terminal(t) }.ok()?.color_scheme() {
            ColorScheme::Dark => TERMY_COLOR_SCHEME_DARK,
            ColorScheme::Light => TERMY_COLOR_SCHEME_LIGHT,
        })
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_cols(t: *const TermyTerminal) -> u16 {
    query(0, || Some(unsafe { terminal(t) }.ok()?.cols()))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_rows(t: *const TermyTerminal) -> u16 {
    query(0, || Some(unsafe { terminal(t) }.ok()?.rows()))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_cursor(
    t: *const TermyTerminal,
    out: *mut TermyCursor,
) -> TermyResult {
    call(|| {
        let c = unsafe { terminal(t) }?.cursor();
        let cursor = TermyCursor {
            x: c.x,
            y: c.y,
            shape: shape(c.shape),
            visible: c.visible,
            blinking: c.blinking,
        };
        unsafe { write(out, cursor) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_title(
    t: *const TermyTerminal,
    len: *mut usize,
) -> *const c_char {
    query(std::ptr::null(), || {
        let title = unsafe { terminal(t) }.ok()?.title();
        unsafe { write(len, title.len()) }.ok()?;
        Some(title.as_ptr().cast())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_read_output(
    t: *mut TermyTerminal,
    buf: *mut u8,
    cap: usize,
    len: *mut usize,
) -> TermyResult {
    call(|| {
        let t = unsafe { as_mut(t) }?;
        if t.output.is_empty() {
            t.output = t.get_mut()?.take_output().unwrap_or_default();
        }
        let n = t.output.len().min(cap);
        unsafe { copy_out(&t.output[..n], buf, n, len) }?;
        t.output.drain(..n);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_next_event(
    t: *mut TermyTerminal,
    out: *mut TermyEvent,
) -> bool {
    query(false, || {
        let t = unsafe { as_mut(t) }.ok()?;
        if out.is_null() {
            return None;
        }
        if t.events.is_empty() {
            t.events.extend(t.backing.get_mut().ok()?.drain_events());
        }
        t.event = Some(match t.events.pop_front()? {
            // One buffer for C: the title, a NUL byte, then the body.
            Event::Notification { title, body } => Event::Notification {
                title: String::new(),
                body: format!("{title}\0{body}"),
            },
            // Likewise the file name, a NUL byte, then the file.
            Event::FileDownload { name, data } => Event::FileDownload {
                name: String::new(),
                data: [name.as_bytes(), &[0], &data].concat(),
            },
            event => event,
        });
        t.joined = match &t.event {
            Some(Event::DesktopNotification(n)) => Some(crate::notify::Joined::of(n)),
            _ => None,
        };
        let mut size = (0, 0);
        let ev = match t.event.as_ref()? {
            Event::Title(s) => (TERMY_EVENT_TITLE, 0, s.as_bytes()),
            Event::Bell => (TERMY_EVENT_BELL, 0, &[][..]),
            Event::ClipboardStore { selection, data } => {
                (TERMY_EVENT_CLIPBOARD_STORE, *selection, &data[..])
            }
            Event::ClipboardLoad { selection } => (TERMY_EVENT_CLIPBOARD_LOAD, *selection, &[][..]),
            Event::ClipboardReadRequest { selection } => {
                (TERMY_EVENT_CLIPBOARD_READ_REQUEST, *selection, &[][..])
            }
            Event::Cwd(s) => (TERMY_EVENT_CWD, 0, s.as_bytes()),
            Event::Notification { body, .. } => (TERMY_EVENT_NOTIFICATION, 0, body.as_bytes()),
            Event::ResizeRequest { cols, rows } => {
                size = (*cols, *rows);
                (TERMY_EVENT_RESIZE_REQUEST, 0, &[][..])
            }
            Event::ProgramStatus => (TERMY_EVENT_PROGRAM_STATUS, 0, &[][..]),
            Event::Progress(_) => (TERMY_EVENT_PROGRESS, 0, &[][..]),
            Event::PointerShape(shape) => (
                TERMY_EVENT_POINTER_SHAPE,
                0,
                shape.map_or(&[][..], |s| s.name().as_bytes()),
            ),
            Event::DesktopNotification(n) => {
                (TERMY_EVENT_DESKTOP_NOTIFICATION, 0, n.title.as_bytes())
            }
            Event::CloseNotification { id } => (TERMY_EVENT_CLOSE_NOTIFICATION, 0, id.as_bytes()),
            Event::NotificationsAliveQuery { id } => {
                (TERMY_EVENT_NOTIFICATIONS_ALIVE, 0, id.as_bytes())
            }
            Event::WindowOp(_) => (TERMY_EVENT_WINDOW_OP, 0, &[][..]),
            Event::UserVar { name } => (TERMY_EVENT_USER_VAR, 0, name.as_bytes()),
            Event::RemoteHost(host) => (TERMY_EVENT_REMOTE_HOST, 0, host.as_bytes()),
            Event::Attention(a) => (
                TERMY_EVENT_ATTENTION,
                0,
                match a {
                    Attention::Once => &b"once"[..],
                    Attention::Continuous => b"continuous",
                    Attention::Stop => b"stop",
                },
            ),
            Event::Badge(badge) => (TERMY_EVENT_BADGE, 0, badge.as_bytes()),
            Event::FontChange(request) => (
                TERMY_EVENT_FONT_CHANGE,
                0,
                match request {
                    FontRequest::Set { family, .. } => family.as_bytes(),
                    _ => &[][..],
                },
            ),
            Event::LogFile(path) => (
                TERMY_EVENT_LOG_FILE,
                0,
                path.as_deref().map_or(&[][..], str::as_bytes),
            ),
            Event::Logging(on) => (
                TERMY_EVENT_LOGGING,
                0,
                if *on { &b"start"[..] } else { b"stop" },
            ),
            Event::AppId(id) => (TERMY_EVENT_APP_ID, 0, id.as_bytes()),
            Event::ClipboardWrite => (TERMY_EVENT_CLIPBOARD_WRITE, 0, &[][..]),
            Event::ClipboardMimeRead => (TERMY_EVENT_CLIPBOARD_MIME_READ, 0, &[][..]),
            Event::FileDownload { data, .. } => (TERMY_EVENT_FILE_DOWNLOAD, 0, &data[..]),
            Event::TabColor(_) => (TERMY_EVENT_TAB_COLOR, 0, &[][..]),
            Event::Contexts => (TERMY_EVENT_CONTEXTS, 0, &[][..]),
        };
        let event = TermyEvent {
            kind: ev.0,
            selection: ev.1,
            cols: size.0,
            rows: size.1,
            data: if ev.2.is_empty() {
                std::ptr::null()
            } else {
                ev.2.as_ptr()
            },
            len: ev.2.len(),
        };
        unsafe { write(out, event) }.ok()?;
        Some(true)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_input_modes(
    t: *const TermyTerminal,
    out: *mut TermyInputModes,
) -> TermyResult {
    call(|| {
        let modes = unsafe { terminal(t) }?.input_modes();
        unsafe { write(out, TermyInputModes::from_engine(&modes)) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_clipboard_policy(
    t: *const TermyTerminal,
    out: *mut TermyClipboardPolicy,
) -> TermyResult {
    call(|| {
        let policy = unsafe { terminal(t) }?.clipboard_policy();
        unsafe { write(out, policy.into()) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_set_clipboard_policy(
    t: *mut TermyTerminal,
    policy: *const TermyClipboardPolicy,
) -> TermyResult {
    call(|| {
        let t = unsafe { as_mut(t) }?;
        let policy = unsafe { as_ref(policy) }?;
        let read = match policy.read {
            TERMY_CLIPBOARD_READ_ALLOW => ClipboardRead::Allow,
            TERMY_CLIPBOARD_READ_ASK => ClipboardRead::Ask,
            TERMY_CLIPBOARD_READ_DENY => ClipboardRead::Deny,
            _ => {
                return Err(Error::msg(
                    TERMY_ERR_INVALID,
                    "unknown clipboard read policy",
                ));
            }
        };
        t.get_mut()?.set_clipboard_policy(ClipboardPolicy {
            read,
            write: policy.write,
        });
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_pending_clipboard_read(
    t: *const TermyTerminal,
    selection: *mut u8,
) -> bool {
    query(false, || {
        let pending = unsafe { terminal(t) }.ok()?.pending_clipboard_read()?;
        if !selection.is_null() {
            unsafe { write(selection, pending) }.ok()?;
        }
        Some(true)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_answer_clipboard_read(
    t: *mut TermyTerminal,
    allow: bool,
    data: *const u8,
    len: usize,
) -> TermyResult {
    call(|| {
        let t = unsafe { as_mut(t) }?;
        let data = if allow {
            Some(unsafe { slice(data, len) }?)
        } else {
            None
        };
        if t.get_mut()?.answer_clipboard_read(data) {
            Ok(())
        } else {
            Err(Error::NOT_FOUND)
        }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_is_alt_screen(t: *const TermyTerminal) -> bool {
    query(false, || Some(unsafe { terminal(t) }.ok()?.is_alt_screen()))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_reverse_video(t: *const TermyTerminal) -> bool {
    query(false, || Some(unsafe { terminal(t) }.ok()?.reverse_video()))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_synchronized_output(t: *const TermyTerminal) -> bool {
    query(false, || {
        Some(unsafe { terminal(t) }.ok()?.synchronized_output())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_text(
    t: *const TermyTerminal,
    buf: *mut u8,
    cap: usize,
    len: *mut usize,
) -> TermyResult {
    call(|| {
        let text = unsafe { terminal(t) }?.text();
        unsafe { copy_out(text.as_bytes(), buf, cap, len) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_scroll_display(
    t: *mut TermyTerminal,
    delta: i32,
) -> TermyResult {
    call(|| {
        let t = unsafe { as_mut(t) }?;
        t.get_mut()?.scroll_display(delta as isize);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_display_offset(t: *const TermyTerminal) -> usize {
    query(0, || Some(unsafe { terminal(t) }.ok()?.display_offset()))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_history_len(t: *const TermyTerminal) -> usize {
    query(0, || Some(unsafe { terminal(t) }.ok()?.history_len()))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_compact(t: *mut TermyTerminal, max_lines: usize) -> bool {
    query(false, || {
        let t = unsafe { as_mut(t) }.ok()?;
        Some(t.get_mut().ok()?.compact(max_lines))
    })
}
