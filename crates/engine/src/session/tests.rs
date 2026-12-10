use super::*;
use std::sync::mpsc::{self, Receiver};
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

/// Consumes wakes until `done` holds for the terminal text, re-arming the wake each time.
fn wait_for(
    session: &Session,
    wakes: &Receiver<()>,
    done: impl Fn(&str, &Session) -> bool,
) -> String {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let text = session.with_terminal(|t| t.text());
        if done(&text, session) {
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
    let text = wait_for(&session, &wakes, |_, s| !s.is_alive());
    assert!(
        text.lines()
            .any(|l| l.ends_with("hello") && !l.contains("printf")),
        "{text}"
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
    // Never touching the terminal leaves the first wake unconsumed: only it and the exit wake fire.
    let deadline = Instant::now() + TIMEOUT;
    while session.is_alive() {
        assert!(Instant::now() < deadline, "child did not exit");
        thread::yield_now();
    }
    // The exit status is published just before the final wake is sent.
    let mut count = wakes.try_iter().count();
    if count < 2 {
        count += usize::from(wakes.recv_timeout(TIMEOUT).is_ok());
    }
    count += wakes
        .recv_timeout(Duration::from_millis(50))
        .into_iter()
        .count();
    assert_eq!(count, 2, "expected one output wake and one exit wake");
    assert!(session.with_terminal(|t| t.text()).contains("line 2999"));
}

#[test]
fn resize_updates_terminal_and_child() {
    let (session, wakes) = sh("read _; stty size; read _", 80, 24);
    session.resize(100, 40, 0, 0).unwrap();
    assert_eq!(session.with_terminal(|t| (t.cols(), t.rows())), (100, 40));
    session.write(b"\n");
    wait_for(&session, &wakes, |text, _| text.contains("40 100"));
    session.write(b"\n");
    wait_for(&session, &wakes, |_, s| !s.is_alive());
}

#[test]
fn terminal_replies_reach_the_child() {
    let script = "stty raw -echo; printf '\\033[6n'; r=$(dd bs=1 count=6 2>/dev/null); stty sane; printf '%s' \"$r\" | od -An -c";
    let (session, wakes) = sh(script, 80, 24);
    let text = wait_for(&session, &wakes, |_, s| !s.is_alive());
    assert!(text.contains("[   1   ;   1   R"), "{text}");
}

#[test]
fn large_writes_do_not_block_the_caller() {
    const LEN: usize = 256 * 1024;
    let (session, wakes) = sh(
        &format!("stty -echo; head -c {LEN} >/dev/null; echo done"),
        80,
        24,
    );
    let line = [b'a'; 99];
    let start = Instant::now();
    for _ in 0..LEN / 100 {
        session.write(&line);
        session.write(b"\n");
    }
    session.write(&[b'\n'; LEN % 100]);
    assert!(start.elapsed() < Duration::from_secs(1), "write blocked");
    let text = wait_for(&session, &wakes, |_, s| !s.is_alive());
    assert!(text.contains("done"), "{text}");
}

#[test]
fn drop_stops_a_running_session() {
    let (session, wakes) = sh("echo up; sleep 30", 80, 24);
    wait_for(&session, &wakes, |text, _| text.contains("up"));
    let start = Instant::now();
    drop(session);
    assert!(start.elapsed() < Duration::from_secs(1));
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
    wait_for(&session, &wakes, |text, _| text.contains("ready"));
    let mut clock = 0;
    let thread = session.io.as_ref().unwrap().as_pthread_t() as usize;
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
