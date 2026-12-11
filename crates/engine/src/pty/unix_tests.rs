use super::unix_sys as sys;
use super::*;
use std::ffi::c_int;
use std::os::unix::process::ExitStatusExt;
use std::thread;

fn sh(script: &str, cols: u16, rows: u16) -> Pty {
    let opts = PtyOptions {
        program: Some("/bin/sh".into()),
        args: vec!["-c".into(), script.into()],
        cols,
        rows,
        ..PtyOptions::default()
    };
    Pty::spawn(&opts).expect("spawn")
}

fn read_to_end(pty: &Pty) -> String {
    let mut out = Vec::new();
    let mut buf = [0; 4096];
    loop {
        match pty.read(&mut buf).expect("read") {
            0 => return String::from_utf8_lossy(&out).into_owned(),
            n => out.extend_from_slice(&buf[..n]),
        }
    }
}

fn read_until(pty: &Pty, needle: &str) -> String {
    let mut out = Vec::new();
    let mut buf = [0; 4096];
    while !String::from_utf8_lossy(&out).contains(needle) {
        let n = pty.read(&mut buf).expect("read");
        assert!(
            n > 0,
            "EOF before {needle:?}: {:?}",
            String::from_utf8_lossy(&out)
        );
        out.extend_from_slice(&buf[..n]);
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[test]
fn echoes_output_and_reports_initial_size() {
    let pty = sh("echo hi; stty size", 100, 30);
    let out = read_to_end(&pty);
    assert!(out.contains("hi\r\n"), "{out:?}");
    assert!(out.contains("30 100"), "{out:?}");
    assert_eq!(pty.wait().unwrap().code(), Some(0));
}

#[test]
fn resize_reaches_the_child() {
    let pty = sh("echo ready; read _; stty size", 80, 24);
    read_until(&pty, "ready");
    pty.resize(132, 43, 0, 0).unwrap();
    pty.write_all(b"\n").unwrap();
    assert!(read_to_end(&pty).contains("43 132"));
}

#[test]
fn sets_terminal_environment_and_cwd() {
    let opts = PtyOptions {
        program: Some("/bin/sh".into()),
        args: vec![
            "-c".into(),
            "echo $TERM $COLORTERM $TERMY $EXTRA; pwd".into(),
        ],
        env: vec![("EXTRA".into(), "x".into())],
        cwd: Some("/".into()),
        ..PtyOptions::default()
    };
    let pty = Pty::spawn(&opts).unwrap();
    let out = read_to_end(&pty);
    assert!(
        out.contains("xterm-256color truecolor 1 x\r\n/\r\n"),
        "{out:?}"
    );
}

#[test]
fn shell_identity_comes_from_the_running_build() {
    let pty = sh(
        r#"printf "%s|%s|%s" "$TERM_PROGRAM" "$TERM_PROGRAM_VERSION" "$TERM""#,
        80,
        24,
    );
    assert_eq!(
        read_to_end(&pty),
        format!("Termy|{}|xterm-256color", env!("CARGO_PKG_VERSION"))
    );
    assert!(pty.wait().unwrap().success());
    let (config, warnings) = crate::Config::from_toml_str(
        r#"[shell]
program = "/bin/sh"
args = ["-c", 'printf "%s|%s|%s" "$TERM_PROGRAM" "$TERM_PROGRAM_VERSION" "$TERM"']
integration = "none"
term_program = "previous-terminal"
term = "xterm-termy"
env = { TERM_PROGRAM = "another-terminal", TERM_PROGRAM_VERSION = "9.9.9" }
"#,
    )
    .unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let opts = crate::SessionOptions::from_config(&config, 80, 24);
    let pty = Pty::spawn(&opts.pty).unwrap();
    assert_eq!(
        read_to_end(&pty),
        format!("Termy|{}|xterm-termy", env!("CARGO_PKG_VERSION"))
    );
    assert!(pty.wait().unwrap().success());
}

#[test]
fn child_has_a_controlling_terminal() {
    let pty = sh("tty; ps -o tty= -p $$", 80, 24);
    let out = read_to_end(&pty);
    assert!(out.contains("/dev/"), "{out:?}");
    assert!(!out.contains("?"), "no controlling tty: {out:?}");
}

#[test]
fn exit_status_is_reported() {
    let pty = sh("exit 3", 80, 24);
    read_to_end(&pty);
    assert_eq!(pty.wait().unwrap().code(), Some(3));
    assert_eq!(pty.try_wait().unwrap().and_then(|s| s.code()), Some(3));
}

#[test]
fn try_wait_is_none_while_running_and_kill_terminates() {
    let pty = sh("echo up; sleep 30", 80, 24);
    read_until(&pty, "up");
    assert!(pty.try_wait().unwrap().is_none());
    pty.kill().unwrap();
    assert_eq!(pty.wait().unwrap().signal(), Some(9));
    pty.kill().unwrap();
}

#[test]
fn spawn_failure_is_an_error() {
    let opts = PtyOptions {
        program: Some("/nonexistent/termy-test".into()),
        ..PtyOptions::default()
    };
    assert!(Pty::spawn(&opts).is_err());
}

#[test]
fn default_program_is_a_login_shell() {
    let opts = PtyOptions {
        env: vec![("SHELL".into(), "/bin/sh".into())],
        ..PtyOptions::default()
    };
    // `$0` of a login shell starts with '-'.
    let pty = Pty::spawn(&opts).unwrap();
    pty.write_all(b"echo \"zero=$0\"; exit\n").unwrap();
    let out = read_to_end(&pty);
    assert!(out.contains("zero=-"), "{out:?}");
}

#[test]
fn drop_hangs_up_the_child() {
    let pty = sh("echo up; sleep 30", 80, 24);
    read_until(&pty, "up");
    let pid = pty.pid() as c_int;
    drop(pty);
    // The reaper thread collects the child; the pid stops existing shortly after SIGHUP.
    let start = std::time::Instant::now();
    // SAFETY: signal 0 only checks for existence.
    while unsafe { sys::kill(pid, 0) } == 0 {
        assert!(
            start.elapsed() < std::time::Duration::from_secs(5),
            "child survived drop"
        );
        thread::yield_now();
    }
}

/// Whether `pid` and its process group are gone within `limit`.
pub(crate) fn gone_within(pid: c_int, limit: std::time::Duration) -> bool {
    let start = std::time::Instant::now();
    // SAFETY: signal 0 only checks for existence.
    while unsafe { sys::kill(pid, 0) } == 0 || unsafe { sys::kill(-pid, 0) } == 0 {
        if start.elapsed() > limit {
            return false;
        }
        thread::sleep(std::time::Duration::from_millis(20));
    }
    true
}

fn drop_kills_a_child_that_ignores_sighup_check() {
    let pty = sh("trap '' HUP; echo ready; sleep 100", 80, 24);
    read_until(&pty, "ready");
    let pid = pty.pid() as c_int;
    let start = std::time::Instant::now();
    drop(pty);
    assert!(
        start.elapsed() < std::time::Duration::from_millis(200),
        "drop blocked"
    );
    thread::sleep(std::time::Duration::from_secs(1));
    // SAFETY: signal 0 only checks for existence.
    assert_eq!(
        unsafe { sys::kill(pid, 0) },
        0,
        "SIGHUP should have been ignored"
    );
    assert!(
        gone_within(pid, std::time::Duration::from_millis(2500)),
        "child survived the escalation"
    );
}

#[test]
fn drop_kills_a_child_that_ignores_sighup() {
    drop_kills_a_child_that_ignores_sighup_check();
}

#[test]
fn drop_kills_a_child_that_ignores_sighup_without_kernel_exit_fd() {
    super::without_kernel_exit_fd(drop_kills_a_child_that_ignores_sighup_check);
}

#[test]
fn helper_exit_fd_reports_status_and_kill() {
    super::without_kernel_exit_fd(|| {
        let pty = sh("exit 4", 80, 24);
        read_to_end(&pty);
        assert_eq!(pty.wait().unwrap().code(), Some(4));
        assert_eq!(pty.try_wait().unwrap().and_then(|s| s.code()), Some(4));

        let pty = sh("echo up; sleep 30", 80, 24);
        read_until(&pty, "up");
        assert!(pty.try_wait().unwrap().is_none());
        pty.kill().unwrap();
        assert_eq!(pty.wait().unwrap().signal(), Some(9));
    });
}

#[test]
fn process_names_come_from_the_system() {
    // Command::spawn returns once the child has exec'd, so it is already `sleep`.
    let opts = PtyOptions {
        program: Some("sleep".into()),
        args: vec!["5".into()],
        cols: 80,
        rows: 24,
        ..PtyOptions::default()
    };
    let pty = Pty::spawn(&opts).expect("spawn");
    assert_eq!(process_name(pty.pid()).as_deref(), Some("sleep"));
    assert_eq!(process_name(u32::MAX), None);
}
