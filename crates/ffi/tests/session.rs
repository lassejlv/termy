//! Session entry points: spawning, the wake callback, locked access, writes and exit.
#![cfg(unix)]

use std::ffi::{CStr, CString, c_char, c_void};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicPtr, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use termy::*;

#[derive(Default)]
struct Waker {
    wakes: Mutex<usize>,
    cond: Condvar,
    /// When set, the wake callback tries to free this session (which must be ignored).
    free_me: AtomicPtr<TermySession>,
}

unsafe extern "C" fn on_wake(userdata: *mut c_void) {
    let w = unsafe { &*userdata.cast::<Waker>() };
    let s = w.free_me.load(Ordering::Acquire);
    if !s.is_null() {
        unsafe { termy_session_free(s) };
    }
    *w.wakes.lock().unwrap() += 1;
    w.cond.notify_all();
}

impl Waker {
    fn userdata(&self) -> *mut c_void {
        (self as *const Waker).cast_mut().cast()
    }
}

struct Spawned {
    session: *mut TermySession,
    _strings: Vec<CString>,
    _ptrs: Vec<*const c_char>,
}

fn spawn(argv: &[&str], env: &[&str], waker: Option<&Waker>) -> Result<Spawned, TermyResult> {
    let strings: Vec<CString> = argv
        .iter()
        .chain(env)
        .map(|s| CString::new(*s).unwrap())
        .collect();
    let ptrs: Vec<*const c_char> = strings.iter().map(|s| s.as_ptr()).collect();
    let opts = TermySessionOptions {
        cols: 40,
        rows: 5,
        program: ptrs[0],
        args: ptrs[1..argv.len()].as_ptr(),
        args_len: argv.len() - 1,
        env: ptrs[argv.len()..].as_ptr(),
        env_len: env.len(),
        cwd: c"/".as_ptr(),
    };
    let mut session = null_mut();
    let (wake, userdata): (TermyWakeFn, _) = match waker {
        Some(w) => (Some(on_wake), w.userdata()),
        None => (None, null_mut()),
    };
    let rc = unsafe { termy_session_new(null(), &opts, wake, userdata, &mut session) };
    if rc != TERMY_OK {
        assert!(session.is_null());
        return Err(rc);
    }
    Ok(Spawned {
        session,
        _strings: strings,
        _ptrs: ptrs,
    })
}

fn wait_until(mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "timed out");
        std::thread::sleep(Duration::from_millis(5));
    }
}

unsafe extern "C" fn read_text(t: *mut TermyTerminal, userdata: *mut c_void) {
    let out = unsafe { &mut *userdata.cast::<String>() };
    let mut len = 0;
    unsafe { termy_terminal_text(t, null_mut(), 0, &mut len) };
    let mut buf = vec![0u8; len];
    assert_eq!(
        unsafe { termy_terminal_text(t, buf.as_mut_ptr(), len, &mut len) },
        TERMY_OK
    );
    *out = String::from_utf8(buf).unwrap();
}

fn text(s: *const TermySession) -> String {
    let mut out = String::new();
    let ud = (&mut out as *mut String).cast();
    assert_eq!(
        unsafe { termy_session_with_terminal(s, Some(read_text), ud) },
        TERMY_OK
    );
    out
}

#[test]
fn runs_a_program_and_wakes() {
    let waker = Waker::default();
    let s = spawn(
        &["/bin/sh", "-c", "printf \"hi $FOO\""],
        &["FOO=bar"],
        Some(&waker),
    )
    .unwrap();
    let s = s.session;
    {
        let wakes = waker.wakes.lock().unwrap();
        let (wakes, timeout) = waker
            .cond
            .wait_timeout_while(wakes, Duration::from_secs(10), |n| *n == 0)
            .unwrap();
        assert!(!timeout.timed_out() && *wakes > 0);
    }
    wait_until(|| unsafe { !termy_session_is_alive(s) });
    assert_eq!(text(s), "hi bar");
    let mut st = TermyExitStatus::default();
    unsafe {
        assert_eq!(termy_session_exit_status(s, &mut st), TERMY_OK);
        assert!(st.exited);
        assert_eq!((st.code, st.signal), (0, 0));
        assert!(termy_session_pid(s) > 0);
        assert_eq!(termy_session_write(s, b"late".as_ptr(), 4), TERMY_OK);
        termy_session_free(s);
    }
}

#[test]
fn reports_signals() {
    let s = spawn(&["/bin/sh", "-c", "kill -9 $$"], &[], None)
        .unwrap()
        .session;
    wait_until(|| unsafe { !termy_session_is_alive(s) });
    let mut st = TermyExitStatus::default();
    unsafe {
        assert_eq!(termy_session_exit_status(s, &mut st), TERMY_OK);
        assert_eq!((st.exited, st.code, st.signal), (true, -1, 9));
        termy_session_free(s);
    }
}

#[test]
fn writes_reach_the_program_and_resize_reflows() {
    let s = spawn(&["/bin/cat"], &[], None).unwrap().session;
    let mut st = TermyExitStatus {
        exited: true,
        code: 5,
        signal: 5,
    };
    unsafe {
        assert!(termy_session_is_alive(s));
        assert_eq!(termy_session_exit_status(s, &mut st), TERMY_OK);
        assert_eq!((st.exited, st.code, st.signal), (false, 0, 0));
        assert_eq!(termy_session_write(s, b"abc\n".as_ptr(), 4), TERMY_OK);
        wait_until(|| text(s).contains("abc\nabc"));
        assert_eq!(termy_session_resize(s, 0, 5, 0, 0), TERMY_ERR_INVALID);
        assert_eq!(termy_session_resize(s, 20, 3, 200, 60), TERMY_OK);
        assert_eq!(termy_session_write(s, b"stty size\n".as_ptr(), 0), TERMY_OK);
        termy_session_free(s);
    }
}

struct Reentry {
    session: *mut TermySession,
    results: Vec<TermyResult>,
    events: Vec<(TermyEventKind, Vec<u8>)>,
    cols: u16,
}

unsafe extern "C" fn nop(_: *mut TermyTerminal, _: *mut c_void) {}

unsafe extern "C" fn reenter(t: *mut TermyTerminal, userdata: *mut c_void) {
    let r = unsafe { &mut *userdata.cast::<Reentry>() };
    let s = r.session;
    unsafe {
        r.results
            .push(termy_session_with_terminal(s, Some(nop), null_mut()));
        r.results.push(termy_session_resize(s, 10, 10, 0, 0));
        r.results.push(termy_session_write(s, b"x".as_ptr(), 0));
        termy_session_free(s);
        termy_terminal_free(t);
        r.cols = termy_terminal_cols(t);
        let mut ev = std::mem::zeroed::<TermyEvent>();
        while termy_terminal_next_event(t, &mut ev) {
            let data = if ev.len == 0 {
                vec![]
            } else {
                std::slice::from_raw_parts(ev.data, ev.len).to_vec()
            };
            r.events.push((ev.kind, data));
        }
    }
}

#[test]
fn callbacks_cannot_deadlock_or_free_their_session() {
    let waker = Waker::default();
    let s = spawn(
        &["/bin/sh", "-c", "printf '\\033]2;t1\\007\\007'"],
        &[],
        Some(&waker),
    )
    .unwrap();
    let s = s.session;
    waker.free_me.store(s, Ordering::Release);
    wait_until(|| unsafe { !termy_session_is_alive(s) });
    wait_until(|| *waker.wakes.lock().unwrap() > 0);
    let mut r = Reentry {
        session: s,
        results: vec![],
        events: vec![],
        cols: 0,
    };
    unsafe {
        let ud = (&mut r as *mut Reentry).cast();
        assert_eq!(termy_session_with_terminal(s, Some(reenter), ud), TERMY_OK);
        assert_eq!(r.results, [TERMY_ERR_BUSY, TERMY_ERR_BUSY, TERMY_OK]);
        assert_eq!(r.cols, 40, "the handle survived termy_terminal_free");
        assert_eq!(
            r.events,
            [
                (TERMY_EVENT_TITLE, b"t1".to_vec()),
                (TERMY_EVENT_BELL, vec![])
            ]
        );
        assert_eq!(
            termy_session_with_terminal(s, None, null_mut()),
            TERMY_ERR_NULL
        );
        waker.free_me.store(null_mut(), Ordering::Release);
        termy_session_free(s);
    }
}

unsafe extern "C" fn keep(t: *mut TermyTerminal, userdata: *mut c_void) {
    unsafe { *userdata.cast::<*mut TermyTerminal>() = t };
}

#[test]
fn a_kept_session_terminal_fails_outside_the_callback() {
    let s = spawn(&["/bin/sh", "-c", "printf hi; sleep 5"], &[], None)
        .unwrap()
        .session;
    let mut kept: *mut TermyTerminal = null_mut();
    unsafe {
        let ud = (&mut kept as *mut *mut TermyTerminal).cast();
        assert_eq!(termy_session_with_terminal(s, Some(keep), ud), TERMY_OK);
        assert!(!kept.is_null());
        let t = kept;
        assert_eq!(termy_terminal_feed(t, b"x".as_ptr(), 1), TERMY_ERR_INVALID);
        assert!(
            CStr::from_ptr(termy_last_error_message())
                .to_str()
                .unwrap()
                .contains("termy_session_with_terminal")
        );
        assert_eq!(termy_terminal_resize(t, 5, 5), TERMY_ERR_INVALID);
        assert_eq!(termy_terminal_cols(t), 0);
        let mut row = std::mem::zeroed::<TermyRow>();
        assert_eq!(termy_terminal_row(t, 0, &mut row), TERMY_ERR_INVALID);
        let mut ev = std::mem::zeroed::<TermyEvent>();
        assert!(!termy_terminal_next_event(t, &mut ev));
        let (mut buf, mut len) = ([0u8; 8], 0);
        assert_eq!(
            termy_terminal_read_output(t, buf.as_mut_ptr(), buf.len(), &mut len),
            TERMY_ERR_INVALID
        );
        assert_eq!(termy_terminal_clear_damage(t), TERMY_ERR_INVALID);
        termy_terminal_free(t);
        assert_eq!(termy_session_with_terminal(s, Some(keep), ud), TERMY_OK);
        termy_session_free(s);
    }
}

#[test]
fn bad_arguments() {
    let mut s = null_mut();
    let mut st = TermyExitStatus::default();
    unsafe {
        assert_eq!(
            termy_session_new(null(), null(), None, null_mut(), null_mut()),
            TERMY_ERR_NULL
        );
        let mut opts = std::mem::zeroed::<TermySessionOptions>();
        assert_eq!(
            termy_session_new(null(), &opts, None, null_mut(), &mut s),
            TERMY_ERR_INVALID
        );
        opts.cols = 10;
        opts.rows = 2;
        opts.env_len = 1;
        assert_eq!(
            termy_session_new(null(), &opts, None, null_mut(), &mut s),
            TERMY_ERR_NULL
        );
        let env = [c"NOEQUALS".as_ptr()];
        opts.env = env.as_ptr();
        assert_eq!(
            termy_session_new(null(), &opts, None, null_mut(), &mut s),
            TERMY_ERR_INVALID
        );
        opts.env_len = 0;
        opts.program = c"\xff".as_ptr();
        assert_eq!(
            termy_session_new(null(), &opts, None, null_mut(), &mut s),
            TERMY_ERR_INVALID
        );
        assert!(s.is_null());

        assert_eq!(
            termy_session_with_terminal(null(), Some(nop), null_mut()),
            TERMY_ERR_NULL
        );
        assert_eq!(termy_session_write(null(), null(), 0), TERMY_ERR_NULL);
        assert_eq!(termy_session_resize(null(), 1, 1, 0, 0), TERMY_ERR_NULL);
        assert!(!termy_session_is_alive(null()));
        assert_eq!(termy_session_pid(null()), 0);
        assert_eq!(termy_session_exit_status(null(), &mut st), TERMY_ERR_NULL);
        termy_session_free(null_mut());

        let live = spawn(&["/bin/cat"], &[], None).unwrap().session;
        assert_eq!(termy_session_write(live, null(), 1), TERMY_ERR_NULL);
        assert_eq!(termy_session_exit_status(live, null_mut()), TERMY_ERR_NULL);
        termy_session_free(live);
    }
}

#[test]
fn default_options_spawn_the_configured_shell() {
    static WAKES: AtomicUsize = AtomicUsize::new(0);
    unsafe extern "C" fn count(_: *mut c_void) {
        WAKES.fetch_add(1, Ordering::Relaxed);
    }
    let src = "[shell]\nprogram = \"/bin/sh\"\nargs = [\"-c\", \"printf cfg\"]\n";
    let mut config = null_mut();
    let mut s = null_mut();
    unsafe {
        assert_eq!(
            termy_config_parse(src.as_ptr().cast(), src.len(), &mut config),
            TERMY_OK
        );
        assert_eq!(
            termy_session_new(config, null(), Some(count), null_mut(), &mut s),
            TERMY_OK
        );
        termy_config_free(config);
        wait_until(|| !termy_session_is_alive(s));
        assert_eq!(text(s), "cfg");
        assert!(WAKES.load(Ordering::Relaxed) > 0);
        termy_session_free(s);
    }
}

struct Output {
    session: *mut TermySession,
    raw: Vec<u8>,
    reentry: TermyResult,
}

unsafe extern "C" fn on_output(userdata: *mut c_void, bytes: *const u8, len: usize) {
    let out = unsafe { &mut *userdata.cast::<Output>() };
    out.raw
        .extend_from_slice(unsafe { std::slice::from_raw_parts(bytes, len) });
    out.reentry = unsafe { termy_session_set_output_tap(out.session, None, null_mut()) };
    unsafe { termy_session_free(out.session) };
}

#[test]
fn the_output_tap_sees_raw_bytes() {
    let s = spawn(
        &["/bin/sh", "-c", "read _; printf '\\033[1mraw\\033[m'"],
        &[],
        None,
    )
    .unwrap();
    let s = s.session;
    let seen = Box::into_raw(Box::new(Output {
        session: s,
        raw: vec![],
        reentry: TERMY_OK,
    }));
    assert_eq!(
        unsafe { termy_session_set_output_tap(s, Some(on_output), seen.cast()) },
        TERMY_OK
    );
    unsafe { termy_session_write(s, b"\n".as_ptr(), 1) };
    wait_until(|| unsafe { !termy_session_is_alive(s) });
    assert_eq!(
        unsafe { termy_session_set_output_tap(s, None, null_mut()) },
        TERMY_OK
    );
    unsafe { termy_session_free(s) };
    let seen = unsafe { Box::from_raw(seen) };
    assert_eq!(seen.reentry, TERMY_ERR_BUSY);
    let expected = b"\x1b[1mraw\x1b[m";
    assert!(seen.raw.windows(expected.len()).any(|w| w == expected));
}
