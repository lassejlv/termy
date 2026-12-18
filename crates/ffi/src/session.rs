//! The session handle: a shell on a pty feeding a terminal on its own IO thread.

use std::cell::RefCell;
use std::ffi::{c_char, c_void};
#[cfg(unix)]
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use termy_engine::{Config, Session, SessionOptions};

use crate::abi::{
    Error, TERMY_ERR_BUSY, TERMY_ERR_INVALID, TERMY_ERR_IO, TermyResult, as_ref, c_str, call,
    query, slice, write,
};
use crate::config::TermyConfig;
use crate::terminal::{TermyTerminal, check_size};

pub type TermyWakeFn = Option<unsafe extern "C" fn(userdata: *mut c_void)>;
pub type TermyOutputFn =
    Option<unsafe extern "C" fn(userdata: *mut c_void, bytes: *const u8, len: usize)>;
pub type TermyTerminalFn =
    Option<unsafe extern "C" fn(terminal: *mut TermyTerminal, userdata: *mut c_void)>;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TermySessionOptions {
    pub cols: u16,
    pub rows: u16,
    pub program: *const c_char,
    pub args: *const *const c_char,
    pub args_len: usize,
    pub env: *const *const c_char,
    pub env_len: usize,
    pub cwd: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct TermyExitStatus {
    pub exited: bool,
    pub code: i32,
    pub signal: i32,
}

/// What a `termy_session_t *` points to.
pub struct TermySession {
    session: Session,
    /// The handle lent to `termy_session_with_terminal` callbacks; it keeps their event queue
    /// between calls. Locked only while the session's terminal lock is held.
    view: Mutex<TermyTerminal>,
    /// Identifies this session's callbacks on its IO thread.
    token: u64,
}

thread_local! {
    /// Sessions whose terminal this thread holds in a `termy_session_with_terminal` callback.
    static HELD: RefCell<Vec<*const TermySession>> = const { RefCell::new(Vec::new()) };
    /// The session whose IO callback is running on this thread, 0 for none.
    static IN_IO: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

fn holds(s: *const TermySession) -> bool {
    HELD.with(|held| held.borrow().contains(&s))
}

struct IoCallback<F> {
    f: F,
    userdata: *mut c_void,
    token: u64,
}

// SAFETY: the header requires the callback and its userdata to be usable from the IO thread.
unsafe impl<F: Send> Send for IoCallback<F> {}

impl<F: Copy> IoCallback<F> {
    fn fire(&self, call: impl FnOnce(F, *mut c_void)) {
        let outer = IN_IO.replace(self.token);
        call(self.f, self.userdata);
        IN_IO.set(outer);
    }
}

unsafe fn strings(p: *const *const c_char, len: usize) -> Result<Vec<String>, Error> {
    let ptrs = unsafe { slice(p, len) }?;
    ptrs.iter()
        .map(|&s| unsafe { c_str(s) }.map(str::to_owned))
        .collect()
}

unsafe fn session_options(
    config: &Config,
    opts: Option<&TermySessionOptions>,
) -> Result<SessionOptions, Error> {
    let Some(o) = opts else {
        return Ok(SessionOptions::from_config(config, 80, 24));
    };
    check_size(o.cols, o.rows)?;
    let mut so = SessionOptions::from_config(config, o.cols, o.rows);
    if !o.program.is_null() {
        so.pty.program = Some(unsafe { c_str(o.program) }?.to_owned());
        so.pty.args = unsafe { strings(o.args, o.args_len) }?;
    }
    for entry in unsafe { strings(o.env, o.env_len) }? {
        let (k, v) = entry
            .split_once('=')
            .filter(|(k, _)| !k.is_empty())
            .ok_or_else(|| Error::msg(TERMY_ERR_INVALID, "env entries must be KEY=VALUE"))?;
        so.pty.env.push((k.to_owned(), v.to_owned()));
    }
    if !o.cwd.is_null() {
        so.pty.cwd = Some(PathBuf::from(unsafe { c_str(o.cwd) }?));
    }
    Ok(so)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_session_new(
    config: *const TermyConfig,
    options: *const TermySessionOptions,
    wake: TermyWakeFn,
    userdata: *mut c_void,
    out: *mut *mut TermySession,
) -> TermyResult {
    call(|| {
        unsafe { write(out, std::ptr::null_mut()) }?;
        let default;
        let config = match unsafe { config.as_ref() } {
            Some(c) => &c.config,
            None => {
                default = Config::default();
                &default
            }
        };
        let opts = unsafe { session_options(config, options.as_ref()) }?;
        let token = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
        let wake = wake.map(|f| IoCallback { f, userdata, token });
        let session = Session::spawn(opts, move || {
            if let Some(wake) = &wake {
                wake.fire(|f, data| unsafe { f(data) });
            }
        })
        .map_err(|e| Error::msg(TERMY_ERR_IO, format!("cannot start session: {e}")))?;
        let handle = Box::new(TermySession {
            session,
            view: Mutex::new(TermyTerminal::detached()),
            token,
        });
        unsafe { write(out, Box::into_raw(handle)) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_session_free(s: *mut TermySession) {
    query((), || {
        // SAFETY: `s` is null or a live session handle.
        let session = unsafe { s.as_ref() }?;
        // Freeing from inside its own callbacks would deadlock or join the IO thread from
        // itself; the header documents those calls as ignored.
        if holds(s) || IN_IO.get() == session.token {
            return None;
        }
        drop(unsafe { Box::from_raw(s) });
        Some(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_session_with_terminal(
    s: *const TermySession,
    f: TermyTerminalFn,
    userdata: *mut c_void,
) -> TermyResult {
    call(|| {
        let session = unsafe { as_ref(s) }?;
        let f = f.ok_or(Error::NULL)?;
        if holds(s) {
            return Err(Error::msg(
                TERMY_ERR_BUSY,
                "terminal already held by this thread",
            ));
        }
        session.session.with_terminal(|terminal| {
            let mut view = session.view.lock().unwrap_or_else(PoisonError::into_inner);
            view.attach(terminal);
            HELD.with(|held| held.borrow_mut().push(s));
            let view_ptr: *mut TermyTerminal = &mut *view;
            // SAFETY: a valid callback, as the header requires; the view stays attached for
            // the whole call and is detached before the terminal lock is released.
            unsafe { f(view_ptr, userdata) };
            HELD.with(|held| held.borrow_mut().retain(|&p| p != s));
            view.detach();
        });
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_session_set_output_tap(
    s: *const TermySession,
    tap: TermyOutputFn,
    userdata: *mut c_void,
) -> TermyResult {
    call(|| {
        let session = unsafe { as_ref(s) }?;
        if holds(s) || IN_IO.get() == session.token {
            return Err(Error::msg(
                TERMY_ERR_BUSY,
                "cannot change output tap from a session callback",
            ));
        }
        session.session.set_output_tap(tap.map(|f| {
            let tap = IoCallback {
                f,
                userdata,
                token: session.token,
            };
            Box::new(move |bytes: &[u8]| {
                tap.fire(|f, data| unsafe { f(data, bytes.as_ptr(), bytes.len()) });
            }) as termy_engine::OutputTap
        }));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_session_write(
    s: *const TermySession,
    bytes: *const u8,
    len: usize,
) -> TermyResult {
    call(|| {
        let session = unsafe { as_ref(s) }?;
        session.session.write(unsafe { slice(bytes, len) }?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_session_resize(
    s: *const TermySession,
    cols: u16,
    rows: u16,
    px_width: u16,
    px_height: u16,
) -> TermyResult {
    call(|| {
        let session = unsafe { as_ref(s) }?;
        check_size(cols, rows)?;
        if holds(s) {
            return Err(Error::msg(
                TERMY_ERR_BUSY,
                "resize from inside with_terminal",
            ));
        }
        session
            .session
            .resize(cols, rows, px_width, px_height)
            .map_err(|e| Error::msg(TERMY_ERR_IO, format!("resize failed: {e}")))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_session_is_alive(s: *const TermySession) -> bool {
    query(false, || Some(unsafe { s.as_ref() }?.session.is_alive()))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_session_pid(s: *const TermySession) -> u32 {
    query(0, || Some(unsafe { s.as_ref() }?.session.pid()))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_session_exit_status(
    s: *const TermySession,
    out: *mut TermyExitStatus,
) -> TermyResult {
    call(|| {
        let session = unsafe { as_ref(s) }?;
        let status = session
            .session
            .exit_status()
            .map_or_else(TermyExitStatus::default, |st| TermyExitStatus {
                exited: true,
                code: st.code().unwrap_or(-1),
                signal: exit_signal(st),
            });
        unsafe { write(out, status) }
    })
}

#[cfg(unix)]
fn exit_signal(status: std::process::ExitStatus) -> i32 {
    status.signal().unwrap_or(0)
}

#[cfg(not(unix))]
fn exit_signal(_: std::process::ExitStatus) -> i32 {
    0
}
