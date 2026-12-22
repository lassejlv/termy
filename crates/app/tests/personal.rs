#![cfg(unix)]

use std::fs;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Home(PathBuf);

struct OwnedChild(Child);

impl Drop for OwnedChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Home {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(1);
        let path = PathBuf::from(format!(
            "/tmp/termy-personal-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }

    fn command(&self) -> Command {
        self.isolated(env!("CARGO_BIN_EXE_termy"))
    }

    fn isolated(&self, program: &str) -> Command {
        let mut cmd = Command::new(program);
        cmd.env_clear()
            .env("HOME", &self.0)
            .env("PATH", "/usr/bin:/bin")
            .env("SHELL", "/bin/sh")
            .env("TERMY_RUNTIME_DIR", self.0.join("runtime"));
        cmd
    }

    fn run(&self, args: &[&str], code: i32) -> Output {
        let out = self.command().args(args).output().unwrap();
        assert_eq!(out.status.code(), Some(code), "{args:?}: {out:?}");
        out
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args, 0);
        String::from_utf8(out.stdout).unwrap().trim_end().to_owned()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = self.command().args(["ctl", "shutdown"]).output();
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn only_valid_local_work_starts_a_missing_host() {
    let home = Home::new();
    for args in [
        &["--version"][..],
        &["--help"],
        &["server", "--help"],
        &["ctl", "new", "--help"],
        &["ctl", "status"],
    ] {
        home.run(args, 0);
    }
    for args in [
        &["ctl", "ls", "--wait"][..],
        &["ctl", "session", "new", "--cwd", "/no/such/directory"],
        &["ctl", "run"],
        &["server", "start", "--bad"],
    ] {
        home.run(args, 2);
    }
    home.run(&["ctl", "shutdown"], 3);
    home.run(&["ctl", "whoami"], 3);
    assert_eq!(home.ok(&["ctl", "status"]), "stopped");
    assert!(home.ok(&["ctl", "ls", "--json"]).contains("\"result\":[]"));
    assert_eq!(home.ok(&["ctl", "status"]), "running");
    home.ok(&["ctl", "shutdown"]);
    home.run(&["ctl", "send", "-p", "p1", "hello"], 4);
    assert_eq!(home.ok(&["ctl", "status"]), "running");
}

#[test]
fn status_counts_other_connections_and_detached_sessions_without_promoting_the_host() {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;

    let home = Home::new();
    let status = || home.ok(&["server", "status", "--json"]);
    let cold = status();
    assert!(cold.contains(r#""running":false,"pid":null"#), "{cold}");
    assert!(cold.contains(r#""mode":null"#), "{cold}");
    home.ok(&["ctl", "ls"]);
    let empty = status();
    assert!(empty.contains(r#""mode":"auto""#), "{empty}");
    assert!(empty.contains(r#""clients":0"#), "{empty}");
    let version = format!(r#""version":"{}","build":""#, env!("CARGO_PKG_VERSION"));
    assert!(empty.contains(&version), "{empty}");
    assert!(
        home.ok(&["server", "status"])
            .contains(&format!("version: {}", env!("CARGO_PKG_VERSION")))
    );
    home.ok(&["server", "start", "--json"]);
    assert_eq!(status(), empty);

    let mut other = UnixStream::connect(home.0.join("runtime/server.sock")).unwrap();
    let mut hello = [0; 6];
    other.read_exact(&mut hello).unwrap();
    other.write_all(&hello).unwrap();
    home.ok(&["ctl", "new", "--", "/bin/cat"]);
    let busy = status();
    for field in [r#""sessions":1"#, r#""detached":1"#, r#""clients":1"#] {
        assert!(busy.contains(field), "{busy}");
    }
    drop(other);
    home.ok(&["ctl", "shutdown"]);
    assert_eq!(status(), cold);
    home.ok(&["server", "start"]);
    let text = home.ok(&["server", "status"]);
    assert!(text.contains("kept"), "{text}");
}

/// an update replacing the executable under a running host
#[test]
fn status_warns_when_the_host_runs_another_build() {
    let home = Home::new();
    assert!(!home.ok(&["server", "status"]).contains("warning"));
    let copy = home.0.join("termy");
    fs::copy(env!("CARGO_BIN_EXE_termy"), &copy).unwrap();
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
    let file = fs::File::options().write(true).open(&copy).unwrap();
    file.set_modified(later).unwrap();
    drop(file);
    let started = home
        .isolated(copy.to_str().unwrap())
        .args(["server", "start"])
        .output()
        .unwrap();
    assert!(started.status.success(), "{started:?}");
    let text = home.ok(&["server", "status"]);
    assert!(
        text.contains("warning: ") && text.contains("another build"),
        "{text}"
    );
    let json = home.ok(&["server", "status", "--json"]);
    assert!(!json.contains("warning"), "{json}");
}

#[test]
fn stop_requires_deliberate_confirmation_for_even_one_detached_session() {
    let home = Home::new();
    home.run(&["server", "stop"], 3);
    home.run(&["server", "stop", "--yes"], 3);
    assert_eq!(home.ok(&["ctl", "status"]), "stopped");
    home.ok(&["ctl", "new", "--", "/bin/cat"]);
    let before = home.ok(&["ctl", "ls", "--json"]);
    for args in [&["server", "stop"][..], &["server", "stop", "--json"]] {
        let out = home.run(args, 1);
        let warning = String::from_utf8(out.stderr).unwrap();
        assert!(out.stdout.is_empty());
        assert!(
            warning.contains("detached") && warning.contains("--yes"),
            "{warning}"
        );
        if args.contains(&"--json") {
            assert!(
                warning.contains(r#""code":"confirmation_required""#),
                "{warning}"
            );
        }
    }
    assert_eq!(home.ok(&["ctl", "ls", "--json"]), before);
    home.ok(&["server", "stop", "--yes", "--json"]);
    assert_eq!(home.ok(&["ctl", "status"]), "stopped");
    home.ok(&["server", "start"]);
    home.ok(&["server", "stop"]);
    assert_eq!(home.ok(&["ctl", "status"]), "stopped");
}

#[test]
fn a_server_does_not_follow_symlinks_or_share_its_runtime() {
    use std::os::unix::fs::symlink;

    let home = Home::new();
    let runtime = home.0.join("runtime");
    let target = home.0.join("other");
    fs::DirBuilder::new().mode(0o700).create(&target).unwrap();
    symlink(&target, &runtime).unwrap();
    home.run(&["ctl", "ls"], 3);
    assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
    fs::remove_file(&runtime).unwrap();
    fs::DirBuilder::new().mode(0o700).create(&runtime).unwrap();
    let other = target.join("record");
    fs::write(&other, b"untouched").unwrap();
    for file in ["server.lock", "server.sock"] {
        let link = runtime.join(file);
        symlink(&other, &link).unwrap();
        home.run(&["server", "start"], 3);
        assert_eq!(fs::read(&other).unwrap(), b"untouched");
        fs::remove_file(link).unwrap();
    }
    assert_eq!(home.ok(&["ctl", "status"]), "stopped");
}

#[test]
fn default_clients_find_the_private_xdg_or_state_socket() {
    let home = Home::new();
    for (name, suffix) in [
        ("XDG_RUNTIME_DIR", "termy"),
        ("XDG_STATE_HOME", "termy/run"),
        ("HOME", ".local/state/termy/run"),
    ] {
        let base = home.0.join(name);
        let runtime = base.join(suffix);
        let isolated = |args: &[&str]| {
            let out = home
                .command()
                .env("TERMY_RUNTIME_DIR", &runtime)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            out.stdout
        };
        let initial = isolated(&["ctl", "start", "--json"]);
        let status = home
            .command()
            .env_remove("TERMY_RUNTIME_DIR")
            .env(name, base)
            .args(["ctl", "status", "--json"])
            .output()
            .unwrap();
        isolated(&["ctl", "shutdown"]);
        assert_eq!(status.stdout, initial, "{name}: {status:?}");
    }
}

#[test]
fn a_live_registration_crosses_runtime_environments_but_never_redirects_to_a_replacement() {
    use std::io::Read;
    use std::os::unix::net::UnixListener;

    let home = Home::new();
    let uid = fs::metadata(&home.0).unwrap().uid();
    if [
        format!("/tmp/termy-{uid}/server.sock"),
        format!("/run/user/{uid}/termy/server.sock"),
    ]
    .iter()
    .any(|path| fs::symlink_metadata(path).is_ok())
    {
        eprintln!("skipping default discovery with a real endpoint present");
        return;
    }
    let mut host = OwnedChild(
        home.command()
            .env_remove("TERMY_RUNTIME_DIR")
            .env("XDG_RUNTIME_DIR", &home.0)
            .arg("--termy-server")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut ready = [0; 6];
    host.0
        .stdout
        .take()
        .unwrap()
        .read_exact(&mut ready)
        .unwrap();
    assert_eq!(&ready, b"ready\n");
    let status = || {
        home.command()
            .env_remove("TERMY_RUNTIME_DIR")
            .args(["server", "status", "--json"])
            .output()
            .unwrap()
    };
    let initial = status();
    assert!(initial.status.success(), "{initial:?}");
    let no_home = home
        .command()
        .env_remove("TERMY_RUNTIME_DIR")
        .env_remove("HOME")
        .env("XDG_RUNTIME_DIR", &home.0)
        .args(["server", "status", "--json"])
        .output()
        .unwrap();
    assert_eq!(no_home.stdout, initial.stdout, "{no_home:?}");
    assert!(
        String::from_utf8_lossy(&initial.stdout).contains(&format!(r#""pid":{}"#, host.0.id()))
    );
    let original = home.0.join("termy/server.sock");
    fs::remove_file(&original).unwrap();
    let other = UnixListener::bind(original).unwrap();
    other.set_nonblocking(true).unwrap();
    let changed = status();
    assert_eq!(changed.status.code(), Some(3), "{changed:?}");
    assert_eq!(
        other.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn private_logs_follow_host_events_but_never_record_shell_or_control_data() {
    use std::io::{BufRead, BufReader};
    use std::os::unix::fs::PermissionsExt;
    use std::sync::mpsc;
    use std::time::Duration;

    let home = Home::new();
    let logs = || home.ok(&["server", "logs"]);
    assert_eq!(logs(), "");
    home.run(&["server", "logs", "--unknown"], 2);
    assert_eq!(home.ok(&["ctl", "status"]), "stopped");

    home.ok(&["server", "start"]);
    let mut follow = OwnedChild(
        home.command()
            .args(["server", "logs", "--follow"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let (send, lines) = mpsc::channel();
    let stdout = follow.0.stdout.take().unwrap();
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            send.send(line.unwrap()).unwrap();
        }
    });
    let next = || lines.recv_timeout(Duration::from_secs(5)).unwrap();
    let first = next();
    assert!(first.contains("started mode=kept"), "{first}");
    home.ok(&[
        "ctl",
        "new",
        "private-name",
        "--",
        "sh",
        "-c",
        "echo private-output; exec cat",
    ]);
    home.ok(&["ctl", "send", "--enter", "private-input"]);
    home.ok(&["ctl", "wait", "private-output"]);
    home.ok(&["ctl", "wait", "private-input"]);
    let second = next();
    home.ok(&["server", "stop", "--yes"]);
    let last = next();
    drop(follow);
    reader.join().unwrap();
    assert!(second.contains("sessions=1"), "{second}");
    assert!(last.contains("stopped reason=requested"), "{last}");
    let text = logs();
    assert_eq!(text, format!("{first}\n{second}\n{last}"));
    assert!(!text.contains("private-"), "{text}");
    assert!(
        home.ok(&["server", "logs", "--json"])
            .contains(r#""result":{"text":"#)
    );
    assert_eq!(home.ok(&["ctl", "status"]), "stopped");

    let state = home.0.join(".local/state/termy");
    assert_eq!(
        fs::metadata(&state).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let log = fs::read_dir(&state)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(
        fs::metadata(&log).unwrap().permissions().mode() & 0o777,
        0o600
    );
    fs::rename(&log, state.join("unrelated")).unwrap();
    std::os::unix::fs::symlink("unrelated", &log).unwrap();
    home.run(&["server", "logs"], 3);
    home.ok(&["server", "start"]);
    home.ok(&["server", "stop"]);
    assert_eq!(
        fs::read_to_string(state.join("unrelated"))
            .unwrap()
            .trim_end(),
        text
    );
}

#[test]
fn a_low_file_size_limit_cannot_kill_the_session_host() {
    let home = Home::new();
    home.ok(&["server", "start"]);
    home.ok(&["server", "stop"]);
    let state = home.0.join(".local/state/termy");
    let log = fs::read_dir(state).unwrap().next().unwrap().unwrap().path();
    let file = fs::OpenOptions::new().write(true).open(&log).unwrap();
    file.set_len((1 << 20) + 1).unwrap();
    home.run(&["server", "logs"], 1);
    file.set_len(8192).unwrap();
    let limited = home
        .isolated("/bin/sh")
        .args([
            "-c",
            "ulimit -f 1; exec \"$@\"",
            "sh",
            env!("CARGO_BIN_EXE_termy"),
            "server",
            "start",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(limited.status.success(), "{limited:?}");
    home.ok(&["ctl", "new", "--", "/bin/cat"]);
    assert_eq!(
        home.run(&["ctl", "status", "--json"], 0).stdout,
        limited.stdout
    );
}
