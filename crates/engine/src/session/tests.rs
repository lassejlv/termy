use super::*;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(10);

fn sh(script: &str, cols: u16, rows: u16) -> (Session, Receiver<()>) {
    let opts = SessionOptions {
        pty: PtyOptions {
            program: Some("/bin/sh".into()),
            args: vec!["-c".into(), script.into()],
            cols,
            rows,
            ..PtyOptions::default()
        },
        terminal: TerminalOptions {
            cols,
            rows,
            scrollback_lines: 1000,
            ..TerminalOptions::default()
        },
    };
    let (tx, rx) = mpsc::channel();
    let session = Session::spawn(opts, move || {
        let _ = tx.send(());
    })
    .expect("spawn");
    (session, rx)
}

/// Consumes wakes until the screen contains `needle`, re-arming the wake each time.
fn wait_for(session: &Session, wakes: &Receiver<()>, needle: &str) -> String {
    wait_until(session, wakes, |text, _| text.contains(needle))
}

/// Consumes wakes until the child has exited; returns the final screen.
fn wait_for_exit(session: &Session, wakes: &Receiver<()>) -> String {
    wait_until(session, wakes, |_, exited| exited)
}

fn wait_until(
    session: &Session,
    wakes: &Receiver<()>,
    done: impl Fn(&str, bool) -> bool,
) -> String {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        // Exit is published only after all output is fed, so reading it before the screen
        // guarantees the screen is final when `exited` is true.
        let exited = !session.is_alive();
        let text = session.with_terminal(|t| t.text());
        if done(&text, exited) {
            return text;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(
            wakes.recv_timeout(left).is_ok(),
            "timed out; screen:\n{text}"
        );
    }
}

#[test]
fn runs_a_shell_and_sees_it_exit() {
    let (session, wakes) = sh("exec /bin/sh", 80, 24);
    session.write(b"printf 'hello\\n'; exit 7\n");
    let text = wait_for_exit(&session, &wakes);
    assert!(
        text.lines()
            .any(|l| l.ends_with("hello") && !l.contains("printf")),
        "{text:?} exit={:?}",
        session.exit_status()
    );
    assert_eq!(session.exit_status().and_then(|s| s.code()), Some(7));
    session.write(b"ignored after exit");
}

#[test]
fn wakes_are_coalesced_until_consumed() {
    let (session, wakes) = sh(
        "i=0; while [ $i -lt 3000 ]; do echo line $i; i=$((i+1)); done",
        80,
        24,
    );
    // Never touching the terminal leaves the first wake unconsumed: only it and the exit wake
    // fire, and the exit status is published before the exit wake.
    for _ in 0..2 {
        wakes.recv_timeout(TIMEOUT).expect("wake");
    }
    assert!(!session.is_alive());
    assert!(
        wakes.recv_timeout(Duration::from_millis(50)).is_err(),
        "extra wake"
    );
    assert!(session.with_terminal(|t| t.text()).contains("line 2999"));
}

#[test]
fn an_unfinished_update_is_visible_when_exit_is_published() {
    let (session, wakes) = sh("printf '\\033[?2026hfinished'", 80, 24);
    assert!(wait_for_exit(&session, &wakes).contains("finished"));
    assert!(!session.with_terminal(|t| t.synchronized_output()));
}

#[test]
fn concurrent_resizes_leave_the_child_and_screen_at_the_same_size() {
    let (session, wakes) = sh("read _; stty size", 80, 24);
    thread::scope(|scope| {
        let session = &session;
        for n in 0..4 {
            scope.spawn(move || {
                for i in 0..12 {
                    session.resize(80 + n, 24 + i, 0, 0).unwrap();
                }
            });
        }
    });
    let expected = session.with_terminal(|t| format!("{} {}", t.rows(), t.cols()));
    session.write(b"\n");
    assert!(wait_for_exit(&session, &wakes).contains(&expected));
}

#[test]
fn resize_updates_terminal_and_child() {
    let (session, wakes) = sh("read _; stty size; read _", 80, 24);
    session.resize(100, 40, 0, 0).unwrap();
    assert_eq!(session.with_terminal(|t| (t.cols(), t.rows())), (100, 40));
    session.write(b"\n");
    wait_for(&session, &wakes, "40 100");
    session.write(b"\n");
    wait_for_exit(&session, &wakes);
}

#[test]
fn terminal_replies_reach_the_child() {
    let script = "stty raw -echo; printf '\\033[6n'; r=$(dd bs=1 count=6 2>/dev/null); stty sane; printf '%s' \"$r\" | od -An -c";
    let (session, wakes) = sh(script, 80, 24);
    let text = wait_for_exit(&session, &wakes);
    assert!(text.contains("[   1   ;   1   R"), "{text}");
}

#[test]
fn large_writes_do_not_block_the_caller() {
    const LEN: usize = 256 * 1024;
    let fifo = std::env::temp_dir().join(format!("termy-session-gate-{}", std::process::id()));
    let script = format!(
        "mkfifo '{}' && stty -echo && echo ready && cat '{}' && head -c {LEN} >/dev/null && echo done",
        fifo.display(),
        fifo.display()
    );
    let (session, wakes) = sh(&script, 80, 24);
    wait_for(&session, &wakes, "ready");

    // The child reads nothing until the gate opens, so the pty buffer (a few KiB) fills up
    // and the rest of the 256 KiB has to be queued without blocking the writer.
    let session = Arc::new(session);
    let (done_tx, done_rx) = mpsc::channel();
    let writer = Arc::clone(&session);
    thread::spawn(move || {
        let line = [b'a'; 99];
        for _ in 0..LEN / 100 {
            writer.write(&line);
            writer.write(b"\n");
        }
        writer.write(&[b'\n'; LEN % 100]);
        let _ = done_tx.send(());
    });
    assert!(
        done_rx.recv_timeout(TIMEOUT).is_ok(),
        "write blocked on a child that is not reading"
    );
    assert!(
        !lock(&session.shared.pending).is_empty(),
        "input should be queued, not written"
    );

    drop(
        std::fs::OpenOptions::new()
            .write(true)
            .open(&fifo)
            .expect("open gate"),
    );
    let text = wait_for_exit(&session, &wakes);
    let _ = std::fs::remove_file(&fifo);
    assert!(text.contains("done"), "{text}");
    assert_eq!(session.exit_status().and_then(|s| s.code()), Some(0));
}

#[test]
fn drop_stops_a_running_session() {
    let (session, wakes) = sh("echo up; sleep 30", 80, 24);
    wait_for(&session, &wakes, "up");
    let start = Instant::now();
    drop(session);
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "drop waited for the child"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn idle_io_thread_uses_no_cpu() {
    use std::os::unix::thread::JoinHandleExt;

    #[repr(C)]
    struct Timespec {
        sec: i64,
        nsec: i64,
    }
    unsafe extern "C" {
        fn pthread_getcpuclockid(thread: usize, clock: *mut i32) -> i32;
        fn clock_gettime(clock: i32, ts: *mut Timespec) -> i32;
    }
    let cpu_time = |clock: i32| {
        let mut ts = Timespec { sec: 0, nsec: 0 };
        // SAFETY: valid clock id and out-pointer.
        assert_eq!(unsafe { clock_gettime(clock, &mut ts) }, 0);
        Duration::new(ts.sec as u64, ts.nsec as u32)
    };

    let (session, wakes) = sh("echo ready; sleep 30", 80, 24);
    wait_for(&session, &wakes, "ready");
    let mut clock = 0;
    let thread = session.io.thread().as_pthread_t() as usize;
    // SAFETY: the IO thread is alive and joinable; `clock` is a valid out-pointer.
    assert_eq!(unsafe { pthread_getcpuclockid(thread, &mut clock) }, 0);
    let before = cpu_time(clock);
    thread::sleep(Duration::from_millis(500));
    let used = cpu_time(clock) - before;
    assert!(
        used < Duration::from_millis(2),
        "IO thread used {used:?} of CPU while idle"
    );
}

#[test]
fn replies_to_a_child_that_never_reads_are_bounded() {
    let shared = Shared {
        terminal: Mutex::new(Terminal::new(TerminalOptions::default())),
        pending: Mutex::default(),
        woken: AtomicBool::new(false),
        exit: OnceLock::new(),
        shutdown: AtomicBool::new(false),
        compaction: Default::default(),
        tap: Mutex::new(None),
        tapped: AtomicBool::new(false),
        observer: None,
    };
    let queries = b"\x1b[6n".repeat(16 * 1024);
    for _ in 0..300 {
        feed(&shared, &queries, &|| {});
    }
    let pending = lock(&shared.pending).len();
    assert!(
        (MAX_PENDING_REPLIES - 200 * 1024..=MAX_PENDING_REPLIES).contains(&pending),
        "{pending} bytes queued"
    );
}

fn drop_returns_and_the_child_is_killed(script: &str) {
    let (session, wakes) = sh(script, 80, 24);
    wait_for(&session, &wakes, "ready");
    thread::sleep(Duration::from_millis(200));
    assert!(session.is_alive());
    let pid = session.pid() as std::ffi::c_int;
    let start = Instant::now();
    drop(session);
    assert!(
        start.elapsed() < Duration::from_millis(200),
        "drop blocked on the child"
    );
    let gone = crate::pty::unix_tests::gone_within(pid, Duration::from_millis(3500));
    assert!(gone, "child survived the drop");
}

#[test]
fn drop_kills_a_child_that_ignores_sighup() {
    drop_returns_and_the_child_is_killed("trap '' HUP; echo ready; sleep 100");
}

#[test]
fn drop_kills_a_child_that_ignores_sighup_without_kernel_exit_fd() {
    crate::pty::without_kernel_exit_fd(|| {
        drop_returns_and_the_child_is_killed("trap '' HUP; echo ready; sleep 100")
    });
}

/// A child that closes its tty but keeps running is still alive: master EOF is not exit, and
/// dropping the session does not wait for it.
#[test]
fn child_that_closes_its_tty_without_kernel_exit_fd() {
    crate::pty::without_kernel_exit_fd(|| {
        drop_returns_and_the_child_is_killed(
            "trap '' HUP; echo ready; exec 0<&- 1>&- 2>&-; sleep 100",
        )
    });
}

#[test]
fn spawn_clamps_the_size_and_the_pty_follows_the_grid() {
    let opts = SessionOptions {
        pty: PtyOptions {
            program: Some("/bin/sh".into()),
            args: vec!["-c".into(), "stty size".into()],
            cols: 80,
            rows: 24,
            ..PtyOptions::default()
        },
        terminal: TerminalOptions {
            cols: 10_000,
            rows: 3,
            ..TerminalOptions::default()
        },
    };
    let (tx, wakes) = mpsc::channel();
    let session = Session::spawn(opts, move || {
        let _ = tx.send(());
    })
    .unwrap();
    let max = Terminal::MAX_SIZE;
    assert_eq!(session.with_terminal(|t| (t.cols(), t.rows())), (max, 3));
    let text = wait_for_exit(&session, &wakes);
    assert!(text.contains(&format!("3 {max}")), "{text}");
}

#[test]
fn clipboard_read_answered_through_with_terminal_reaches_the_child() {
    let script = "stty raw -echo; printf '\\033]52;c;?\\007'; r=$(dd bs=1 count=12 2>/dev/null); stty sane; printf '%s' \"$r\" | od -An -c";
    let opts = SessionOptions {
        pty: PtyOptions {
            program: Some("/bin/sh".into()),
            args: vec!["-c".into(), script.into()],
            ..PtyOptions::default()
        },
        terminal: TerminalOptions {
            clipboard: crate::ClipboardPolicy {
                read: crate::ClipboardRead::Ask,
                write: true,
            },
            ..TerminalOptions::default()
        },
    };
    let (tx, wakes) = mpsc::channel();
    let session = Session::spawn(opts, move || {
        let _ = tx.send(());
    })
    .unwrap();
    let deadline = Instant::now() + TIMEOUT;
    while session
        .with_terminal(|t| t.pending_clipboard_read())
        .is_none()
    {
        assert!(
            wakes.recv_timeout(deadline - Instant::now()).is_ok(),
            "no read request"
        );
    }
    assert!(session.with_terminal(|t| t.answer_clipboard_read(Some(b"hi"))));
    let text = wait_for_exit(&session, &wakes);
    assert!(text.contains("a   G   k   ="), "{text}");
}

#[test]
fn exit_drops_working_status_records() {
    let (session, wakes) = sh(
        r"printf '\033]7501;state=working\033\\\033]7501;state=done:id=x\033\\ok'",
        20,
        3,
    );
    wait_for_exit(&session, &wakes);
    let ids: Vec<String> = session.with_terminal(|t| {
        t.program_status()
            .records()
            .iter()
            .map(|r| r.id().to_owned())
            .collect()
    });
    assert_eq!(ids, ["x"]);
}

#[test]
fn resize_sends_the_in_band_size_report() {
    let script = "stty raw -echo; printf '\\033[?2048h'; a=$(dd bs=1 count=15 2>/dev/null); printf ready; b=$(dd bs=1 count=16 2>/dev/null); stty sane; printf '%s' \"$b\" | od -An -c";
    let (session, wakes) = sh(script, 80, 24);
    wait_for(&session, &wakes, "ready");
    session.resize(100, 30, 0, 0).unwrap();
    let text = wait_for_exit(&session, &wakes);
    assert!(
        text.contains("4   8   ;   3   0   ;   1   0   0   ;   0   ;   0   t"),
        "{text}"
    );
}

#[test]
fn a_held_update_shows_after_its_timeout_without_more_output() {
    // The program begins a synchronized update and goes quiet: the IO thread must wake on
    // the update's deadline and show it.
    let (session, wakes) = sh("printf 'before\\033[?2026hheld'; sleep 3", 80, 5);
    let started = Instant::now();
    let text = wait_for(&session, &wakes, "held");
    assert!(text.contains("beforeheld"), "{text:?}");
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "shown by the timeout, not the exit"
    );
    assert!(session.with_terminal(|t| !t.synchronized_output()));
}

#[test]
fn quiet_output_gets_its_scrollback_packed_then_the_io_thread_sleeps() {
    let (session, wakes) = sh("seq 1 500; printf 'done\\n'; exec sleep 30", 20, 5);
    wait_for(&session, &wakes, "done");
    let deadline = Instant::now() + TIMEOUT;
    while session.with_terminal(|t| t.needs_compaction()) {
        assert!(Instant::now() < deadline, "the scrollback was never packed");
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(session.shared.compaction.timeout(), None);
    session.with_terminal(|t| {
        assert!(t.cold_lines() > 400, "{}", t.cold_lines());
        let text = |line| -> String {
            let row = t.line_row(line).unwrap();
            row.cells().iter().filter_map(|c| c.char()).collect()
        };
        assert_eq!(text(t.lines().start), "1");
        assert_eq!(text(t.lines().start + 249), "250");
    });
}

#[test]
fn an_exited_child_leaves_its_scrollback_packed() {
    let (session, wakes) = sh("seq 1 500", 20, 5);
    wait_for_exit(&session, &wakes);
    session.with_terminal(|t| {
        assert!(!t.needs_compaction());
        assert!(t.cold_lines() > 400, "{}", t.cold_lines());
    });
}

#[test]
fn an_output_tap_sees_the_raw_bytes() {
    let (session, wakes) = sh(
        "read _; printf '\\033[1mbold\\033[m tapped\\n'; read _; printf 'second\\n'; read _; printf 'last'",
        40,
        5,
    );
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = seen.clone();
    session.set_output_tap(Some(Box::new(move |bytes: &[u8]| {
        sink.lock().unwrap().extend_from_slice(bytes)
    })));
    session.write(b"\n");
    wait_for(&session, &wakes, "tapped");
    let raw = String::from_utf8_lossy(&seen.lock().unwrap()).into_owned();
    assert!(raw.contains("\x1b[1mbold\x1b[m tapped"), "{raw:?}");
    let before = seen.lock().unwrap().len();
    let next = Arc::new(Mutex::new(Vec::new()));
    let sink = next.clone();
    session.set_output_tap(Some(Box::new(move |bytes| {
        sink.lock().unwrap().extend_from_slice(bytes)
    })));
    session.write(b"\n");
    wait_for(&session, &wakes, "second");
    assert_eq!(seen.lock().unwrap().len(), before, "replaced");
    assert!(String::from_utf8_lossy(&next.lock().unwrap()).contains("second"));
    session.set_output_tap(None);
    let before = next.lock().unwrap().len();
    session.write(b"\n");
    assert!(wait_for_exit(&session, &wakes).contains("last"));
    assert_eq!(next.lock().unwrap().len(), before, "removed");
}
