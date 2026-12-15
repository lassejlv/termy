use super::*;

fn server(rt: &Runtime, args: &[&str]) -> Command {
    let mut cmd = rt.isolated(Command::new(env!("CARGO_BIN_EXE_termy")));
    cmd.arg("server").args(args);
    cmd
}

#[test]
fn server_help_and_invalid_commands_never_start_a_host() {
    let rt = Runtime::new();
    for args in [&["--help"][..], &["start", "-h"]] {
        let out = server(&rt, args).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        assert!(String::from_utf8_lossy(&out.stdout).contains("termy server start"));
    }
    for args in [
        &["unknown"][..],
        &["start", "--unknown"],
        &["start", "extra"],
    ] {
        let out = server(&rt, args).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("termy server start"));
    }
    assert_eq!(rt.ok(&["status"]), "stopped");
}

#[test]
fn simultaneous_explicit_starts_reuse_the_same_empty_host() {
    let rt = Runtime::new();
    let starts: Vec<_> = (0..8)
        .map(|_| {
            server(&rt, &["start"])
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    let expected = rt.ok(&["start", "--json"]);
    for child in starts {
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{out:?}");
        assert_eq!(out.stdout, b"running\n");
    }
    assert_eq!(rt.ok(&["status", "--json"]), expected);
    assert_eq!(rt.ok(&["ls"]), "");
    rt.ok(&["shutdown"]);
    assert_eq!(rt.ok(&["status"]), "stopped");
}

#[test]
fn start_keeps_only_a_new_host_running_when_empty() {
    let kept = Runtime::new();
    let out = server(&kept, &["start"]).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let persistent = kept.ok(&["status", "--json"]);
    assert!(persistent.contains("\"running\":true"));

    let auto = Runtime::new();
    let session = auto.ok(&["session", "new", "--", "/bin/cat"]);
    let original = auto.ok(&["status", "--json"]);
    auto.ok(&["session", "close", &session]);
    let out = server(&auto, &["start"]).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(auto.ok(&["start", "--json"]), original);

    let empty = Instant::now();
    let endpoint = auto.0.join("server.sock");
    while endpoint.exists() {
        assert!(empty.elapsed() < Duration::from_secs(15), "host stayed up");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        empty.elapsed() >= Duration::from_secs(9),
        "host stopped early"
    );
    assert_eq!(kept.ok(&["status", "--json"]), persistent);
    assert_ne!(auto.ok(&["start", "--json"]), original);
}

fn during_handshake(rt: &Runtime, cmd: &mut Command) -> (std::process::Child, UnixStream) {
    let endpoint = rt.0.join("server.sock");
    let listener = UnixListener::bind(&endpoint).unwrap();
    let child = cmd
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let (mut pending, _) = listener.accept().unwrap();
    pending
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    pending.read_exact(&mut [0; 6]).unwrap();
    drop(listener);
    fs::remove_file(endpoint).unwrap();
    (child, pending)
}

#[test]
fn a_start_can_cross_idle_shutdown_before_the_handshake() {
    let rt = Runtime::new();
    let lock = fs::File::create(rt.0.join("server.lock")).unwrap();
    lock.lock().unwrap();
    let (child, pending) = during_handshake(&rt, &mut server(&rt, &["start"]));
    drop(pending);
    std::thread::sleep(Duration::from_millis(75));
    drop(lock);
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(rt.ok(&["status"]), "running");
}

#[test]
fn a_partial_incompatible_greeting_does_not_start_a_replacement() {
    let rt = Runtime::new();
    let (child, mut pending) = during_handshake(&rt, &mut server(&rt, &["start"]));
    pending.write_all(b"NO").unwrap();
    drop(pending);
    assert_eq!(child.wait_with_output().unwrap().status.code(), Some(3));
    assert_eq!(rt.ok(&["status"]), "stopped");
}

#[test]
fn a_lost_handshake_does_not_redirect_shutdown_to_a_new_host() {
    let rt = Runtime::new();
    let (child, pending) = during_handshake(&rt, rt.ctl().arg("shutdown"));
    let replacement = rt.ok(&["start", "--json"]);
    drop(pending);
    assert_eq!(child.wait_with_output().unwrap().status.code(), Some(3));
    assert_eq!(rt.ok(&["status", "--json"]), replacement);
}
