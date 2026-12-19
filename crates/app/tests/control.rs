#![cfg(unix)]

use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use termy_engine::{Case, Direction, Event, Query, SelectionMode};
use termy_server::{Client, DisplayEvent, Launch, View};

#[path = "control/lifecycle.rs"]
mod lifecycle;
#[path = "control/reattach.rs"]
mod reattach;
#[path = "control/recovery.rs"]
mod recovery;
#[path = "control/tabs.rs"]
mod tabs;

struct Runtime(PathBuf);

impl Runtime {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = PathBuf::from(format!(
            "/tmp/termy-control-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        Self(dir)
    }

    fn isolated(&self, mut cmd: Command) -> Command {
        cmd.env("TERMY_RUNTIME_DIR", &self.0)
            .env("XDG_CONFIG_HOME", &self.0)
            .env("HOME", &self.0)
            .env("SHELL", "/bin/sh")
            .env_remove("XDG_STATE_HOME")
            .env_remove("TERMY_PANE")
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY");
        cmd
    }

    fn ctl(&self) -> Command {
        let mut cmd = self.isolated(Command::new(env!("CARGO_BIN_EXE_termy")));
        cmd.arg("ctl");
        cmd
    }

    fn run(&self, args: &[&str]) -> Output {
        self.ctl().args(args).output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap().trim_end().to_owned()
    }

    fn until(&self, args: &[&str], check: impl Fn(&str) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let text = self.ok(args);
            if check(&text) {
                break;
            }
            assert!(Instant::now() < deadline, "{args:?}: {text}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn config(&self, config: &str) {
        fs::create_dir_all(self.0.join("termy")).unwrap();
        fs::write(self.0.join("termy/config.toml"), config).unwrap();
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        let _ = self.ctl().arg("shutdown").output();
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn control_is_headless_and_only_creation_starts_the_server() {
    let rt = Runtime::new();
    assert!(rt.ok(&["status", "--json"]).contains("\"running\":false"));
    assert_eq!(rt.run(&["ls", "--bad"]).status.code(), Some(2));
    assert_eq!(rt.run(&["bogus"]).status.code(), Some(2));
    assert_eq!(rt.ok(&["status"]), "stopped");
    assert_eq!(rt.ok(&["ls"]), "");
    assert_eq!(rt.ok(&["status"]), "running");
    rt.ok(&["shutdown"]);
    let id = rt.ok(&["session", "new", "work"]);
    assert!(id.starts_with('s'), "{id}");
    let listing = rt.ok(&["ls", "--json"]);
    assert!(listing.contains(&id) && listing.contains("\"name\":\"work\""));
    assert_eq!(
        fs::metadata(&rt.0).unwrap().permissions().mode() & 0o777,
        0o700
    );
}

#[test]
fn a_caller_inside_a_pane_can_target_itself_or_the_active_view() {
    let rt = Runtime::new();
    rt.ok(&["session", "new"]);
    let original = rt.ok(&["whoami"]);
    let first = original.split_whitespace().last().unwrap();
    let second = rt.ok(&["split", "left"]);
    let inside = |args: &[&str]| {
        let output = rt
            .ctl()
            .env("TERMY_PANE", first)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout)
            .unwrap()
            .trim_end()
            .to_owned()
    };
    assert_eq!(inside(&["whoami"]), original);
    assert!(inside(&["whoami", "--current"]).ends_with(&second));
    assert!(inside(&["whoami", "-p", &second]).ends_with(&second));
    let invalid = rt.run(&["send", "-p", first, "-p", &second, "ignored", "--json"]);
    assert_eq!(invalid.status.code(), Some(2));
    assert!(invalid.stdout.is_empty());
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("invalid_argument"));
    let listing = rt.ok(&["ls", "--json"]);
    let failed = rt.run(&["split", "--", "/no/such/program"]);
    assert_eq!(failed.status.code(), Some(1));
    assert_eq!(rt.ok(&["ls", "--json"]), listing);
}

#[test]
fn an_in_pane_job_returns_to_its_shell_when_done() {
    let rt = Runtime::new();
    rt.ok(&["session", "new"]);
    let original = rt.ok(&["whoami"]);
    let first = original.split_whitespace().last().unwrap();
    let job = rt
        .ctl()
        .env("TERMY_PANE", first)
        .args(["run", "--wait", "--", "/bin/echo", "complete"])
        .output()
        .unwrap();
    assert!(job.status.success());
    assert_eq!(rt.ok(&["whoami"]), original);
    let id = String::from_utf8(job.stdout).unwrap();
    assert_eq!(rt.ok(&["capture", "-p", id.trim()]), "complete");
}

#[test]
fn a_new_program_uses_the_launchers_command_path_not_a_stale_server_path() {
    let rt = Runtime::new();
    rt.ok(&["session", "new"]);
    std::os::unix::fs::symlink("/bin/echo", rt.0.join("local-command")).unwrap();
    let job = rt
        .ctl()
        .env("PATH", &rt.0)
        .args(["run", "--wait", "--", "local-command", "found"])
        .output()
        .unwrap();
    assert!(job.status.success(), "{job:?}");
    let id = String::from_utf8(job.stdout).unwrap();
    assert_eq!(rt.ok(&["capture", "-p", id.trim()]), "found");
}

#[test]
fn shifted_punctuation_is_encoded_as_text_in_legacy_mode() {
    let rt = Runtime::new();
    rt.ok(&["session", "new", "--", "/bin/cat"]);
    rt.ok(&["key", "shift+1", "shift+/"]);
    assert_eq!(rt.ok(&["wait", "!?", "--timeout-ms", "1000"]), "matched");
}

#[test]
fn temporary_descriptor_exhaustion_does_not_destroy_running_panes() {
    let rt = Runtime::new();
    let startup = rt
        .isolated(Command::new("/bin/sh"))
        .args([
            "-c",
            "ulimit -n 40; exec \"$@\"",
            "sh",
            env!("CARGO_BIN_EXE_termy"),
            "ctl",
            "start",
        ])
        .output()
        .unwrap();
    assert!(startup.status.success(), "{startup:?}");
    rt.ok(&["session", "new", "--", "/bin/cat"]);
    let initial = rt.ok(&["ls", "--json"]);
    let clients: Vec<_> = (0..50)
        .filter_map(|_| UnixStream::connect(rt.0.join("server.sock")).ok())
        .collect();
    assert!(clients.len() >= 30);
    std::thread::sleep(Duration::from_millis(150));
    drop(clients);
    assert_eq!(rt.ok(&["ls", "--json"]), initial);
    rt.ok(&["send", "still alive"]);
    rt.ok(&["wait", "still alive"]);
}

#[test]
fn stable_targets_reach_the_same_shell_after_layout_changes() {
    let rt = Runtime::new();
    let s1 = rt.ok(&["session", "new", "work"]);
    let id = rt.ok(&["whoami"]);
    let [_, t1, left] = id.split_whitespace().collect::<Vec<_>>()[..] else {
        panic!("{id}")
    };
    let right = rt.ok(&["split", "right"]);
    let lower = rt.ok(&["split", "below", "--percent", "40"]);
    rt.ok(&["resize", "65", "--axis", "horizontal"]);
    rt.ok(&["focus", "up"]);
    assert!(rt.ok(&["whoami"]).ends_with(&right));
    rt.ok(&[
        "send",
        "--pane",
        left,
        "--enter",
        "printf 'left:%s\\n' \"$TERMY_PANE\"",
    ]);
    rt.ok(&["wait", "-p", left, &format!("left:{left}")]);
    assert!(!rt.ok(&["capture", "-p", &right]).contains("left:"));
    let second = rt.ok(&["tab", "new", "tests"]);
    rt.ok(&["tab", "rename", t1, "editor"]);
    let s2 = rt.ok(&["session", "new", "away"]);
    rt.ok(&["session", "rename", &s1, "build"]);
    rt.ok(&["send", "-p", &lower, "printf 'lower:%s\\n' \"$TERMY_PANE\""]);
    rt.ok(&["key", "-p", &lower, "enter"]);
    rt.ok(&["wait", "-p", &lower, &format!("lower:{lower}")]);
    assert!(rt.ok(&["whoami"]).starts_with(&s2));
    rt.ok(&["session", "switch", &s1]);
    assert!(rt.ok(&["whoami"]).contains(&second));
    rt.ok(&["tab", "switch", t1]);
    assert!(rt.ok(&["whoami"]).ends_with(&right));
    assert!(rt.ok(&["ls"]).contains("editor"));
    rt.ok(&["pane", "close", &right]);
    rt.ok(&["tab", "close", &second]);
    rt.ok(&["session", "close", &s2]);
    let error = rt.run(&["capture", "-p", &right, "--json"]);
    assert_eq!(error.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&error.stderr).contains("not_found"));
    assert!(
        rt.ok(&["capture", "-p", left])
            .contains(&format!("left:{left}"))
    );
}

#[test]
fn running_a_program_retains_wrapped_unicode_output_and_propagates_exit() {
    let rt = Runtime::new();
    rt.ok(&["session", "new"]);
    let original = rt.ok(&["whoami"]);
    let out = rt.run(&[
        "run",
        "--no-focus",
        "--wait",
        "--",
        "/bin/sh",
        "-c",
        "printf '%s\\n' \"$1\"; exit 17",
        "sh",
        "æøå 名字 🐚 a 'quoted' argument",
    ]);
    assert_eq!(out.status.code(), Some(17), "{out:?}");
    assert_eq!(rt.ok(&["whoami"]), original);
    let id = String::from_utf8(out.stdout).unwrap();
    assert_eq!(
        rt.ok(&["capture", "--pane", id.trim()]),
        "æøå 名字 🐚 a 'quoted' argument"
    );
    assert_eq!(
        rt.run(&["send", "-p", id.trim(), "ignored"]).status.code(),
        Some(6)
    );
    assert_eq!(
        rt.run(&["wait", "missing", "--timeout-ms", "10"])
            .status
            .code(),
        Some(5)
    );
}

#[test]
fn shutdown_waits_for_children_and_immediate_restart() {
    let rt = Runtime::new();
    rt.ok(&[
        "session",
        "new",
        "--",
        "/bin/sh",
        "-c",
        "trap '' HUP; echo $$; exec sleep 10",
    ]);
    let deadline = Instant::now() + Duration::from_secs(5);
    let child = loop {
        if let Ok(pid) = rt.ok(&["capture"]).parse::<u32>() {
            break pid;
        }
        assert!(Instant::now() < deadline, "child did not print pid");
        std::thread::sleep(Duration::from_millis(10));
    };
    rt.ok(&["shutdown"]);
    let status = Command::new("kill")
        .args(["-0", &child.to_string()])
        .output()
        .unwrap();
    assert!(!status.status.success(), "child {child} outlived shutdown");
    rt.ok(&["session", "new", "replacement"]);
    assert!(rt.ok(&["ls"]).contains("replacement"));
}

#[test]
fn waiting_observes_the_final_output_before_an_interactive_shell_is_removed() {
    let rt = Runtime::new();
    rt.ok(&["session", "new"]);
    for _ in 0..5 {
        let tab = rt.ok(&[
            "tab",
            "new",
            "--",
            "/bin/sh",
            "-c",
            "sleep 0.2; printf 'OUTPUT:OK\\n'",
        ]);
        assert_eq!(rt.ok(&["wait", "-t", &tab, "OUTPUT:OK"]), "matched");
    }
}

#[test]
fn literal_help_is_data_and_an_invalid_key_rejects_the_batch() {
    let rt = Runtime::new();
    rt.ok(&["session", "new", "help", "--", "/bin/cat"]);
    assert_eq!(rt.ok(&["whoami"]).split_whitespace().count(), 3);
    rt.ok(&["send", "help"]);
    rt.ok(&["wait", "help"]);
    rt.ok(&["send", "--", "-h"]);
    rt.ok(&["wait", "--", "-h"]);
    assert_eq!(rt.run(&["key", "x", "F25"]).status.code(), Some(2));
    assert!(!rt.ok(&["capture"]).contains('x'));
}

#[test]
fn a_tiny_split_does_not_grow_the_parent_tab_on_every_resize() {
    let rt = Runtime::new();
    rt.ok(&["session", "new"]);
    let pane = rt.ok(&["split", "below", "--percent", "1"]);
    for _ in 0..4 {
        rt.ok(&["resize", "1"]);
    }
    rt.ok(&["close", &pane]);
    assert!(rt.ok(&["capture", "--json"]).contains("\"rows\":24"));
}

#[test]
fn deeply_nested_splits_do_not_change_a_detached_sessions_grid() {
    let rt = Runtime::new();
    rt.ok(&["session", "new"]);
    let p = rt
        .ok(&["whoami"])
        .split_whitespace()
        .last()
        .unwrap()
        .to_owned();
    let panes: Vec<_> = (0..7)
        .map(|_| rt.ok(&["split", "-p", &p, "below"]))
        .collect();
    for pane in panes {
        rt.ok(&["close", &pane]);
    }
    assert!(
        rt.ok(&["capture", "--json"])
            .contains("\"cols\":80,\"rows\":24")
    );
}

#[test]
fn concurrent_cold_start_uses_one_private_server_and_survives_bad_frames() {
    let rt = Runtime::new();
    let launchers: Vec<_> = (0..8)
        .map(|_| {
            rt.ctl()
                .args(["start", "--json"])
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    let expected = rt.ok(&["start", "--json"]);
    for launcher in launchers {
        let result = launcher.wait_with_output().unwrap();
        assert!(result.status.success(), "{result:?}");
        assert_eq!(String::from_utf8_lossy(&result.stdout).trim(), expected);
    }
    let endpoint = rt.0.join("server.sock");
    assert_eq!(
        fs::metadata(&endpoint).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let mut conn = UnixStream::connect(endpoint).unwrap();
    conn.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let mut hello = [0; 6];
    conn.read_exact(&mut hello).unwrap();
    conn.write_all(&hello).unwrap();
    conn.write_all(&u32::MAX.to_le_bytes()).unwrap();
    assert!(matches!(conn.read(&mut hello), Ok(0)));
    assert_eq!(rt.ok(&["status", "--json"]), expected);
}

#[test]
fn an_unsafe_directory_or_non_socket_is_not_used_or_replaced() {
    let rt = Runtime::new();
    fs::set_permissions(&rt.0, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(rt.run(&["start"]).status.code(), Some(3));
    fs::set_permissions(&rt.0, fs::Permissions::from_mode(0o700)).unwrap();
    let path = rt.0.join("server.sock");
    fs::write(&path, "not a socket").unwrap();
    assert_eq!(rt.run(&["session", "new"]).status.code(), Some(3));
    assert_eq!(fs::read_to_string(path).unwrap(), "not a socket");
}

#[test]
fn stale_sockets_are_recovered_but_incompatible_listeners_are_not_replaced() {
    let rt = Runtime::new();
    let path = rt.0.join("server.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let child = rt
        .ctl()
        .arg("start")
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let (mut stream, _) = listener.accept().unwrap();
    stream.write_all(b"TERMY\x7f").unwrap();
    assert_eq!(child.wait_with_output().unwrap().status.code(), Some(3));
    drop(listener);
    rt.ok(&["session", "new"]);
    assert_eq!(rt.ok(&["status"]), "running");
}

#[test]
fn history_limits_follow_tab_switches_even_while_detached() {
    let rt = Runtime::new();
    rt.config("[scrollback]\nlines = 200\ninactive_tab_lines = 2\n");
    rt.ok(&["session", "new"]);
    let first = rt
        .ok(&["whoami"])
        .split_whitespace()
        .nth(1)
        .unwrap()
        .to_owned();
    rt.ok(&[
        "send",
        "--enter",
        "i=0; while [ $i -lt 60 ]; do echo row=$i; i=$((i+1)); done",
    ]);
    rt.ok(&["wait", "row=59"]);
    assert!(rt.ok(&["capture", "--history", "200"]).contains("row=12"));
    rt.ok(&["tab", "new"]);
    assert!(
        !rt.ok(&["capture", "-t", &first, "--history", "200"])
            .contains("row=12")
    );
}

#[test]
fn keys_use_the_target_programs_modes_and_user_defined_functions() {
    let rt = Runtime::new();
    rt.config("[security]\nallow_udk = true\n");
    rt.ok(&["session", "new", "--", "/bin/sh", "-c",
        r#"stty raw -echo; printf '\033[?1h\033P0;1|17/414243\033\\READY'; dd bs=1 count=6 2>/dev/null | od -An -tx1; read unused"#]);
    rt.ok(&["wait", "READY"]);
    rt.ok(&["key", "up", "shift+f6"]);
    assert_eq!(
        rt.ok(&["wait", "1b 4f 41 41 42 43", "--timeout-ms", "1000"]),
        "matched"
    );
}

#[test]
fn an_unattended_resize_request_does_not_desynchronize_the_screen_and_pty() {
    let rt = Runtime::new();
    rt.ok(&[
        "session",
        "new",
        "--",
        "/bin/sh",
        "-c",
        r#"printf '\033[?40h\033[8;42;120t'; stty size; read unused"#,
    ]);
    rt.ok(&["wait", "24 80"]);
    rt.until(&["capture", "--json"], |s| {
        s.contains("\"cols\":80,\"rows\":24")
    });
}

struct Display {
    client: Client,
    wakes: mpsc::Receiver<()>,
    view: Option<View>,
}

impl Display {
    fn open(launch: Launch) -> Self {
        let (wake, wakes) = mpsc::channel();
        let client = Client::attach(launch, move || {
            let _ = wake.send(());
        })
        .unwrap();
        Self {
            client,
            wakes,
            view: None,
        }
    }

    fn until(&mut self, check: impl Fn(&View) -> bool) -> &View {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            for event in self.client.poll() {
                match event {
                    DisplayEvent::Layout(view) => self.view = Some(view),
                    DisplayEvent::Error(e) | DisplayEvent::Disconnected(e) => panic!("{e}"),
                    DisplayEvent::Closed => panic!("unexpected window close"),
                    DisplayEvent::Type(_, _) => panic!("unexpected input"),
                }
            }
            if self.view.as_ref().is_some_and(&check) {
                return self.view.as_ref().unwrap();
            }
            self.wakes
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("timed out waiting for display update");
        }
    }

    fn closed(&self) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            for event in self.client.poll() {
                match event {
                    DisplayEvent::Closed => return,
                    DisplayEvent::Error(e) | DisplayEvent::Disconnected(e) => panic!("{e}"),
                    DisplayEvent::Layout(view) => {
                        assert_eq!(view.session, self.view.as_ref().unwrap().session);
                    }
                    DisplayEvent::Type(_, _) => panic!("unexpected input"),
                }
            }
            self.wakes
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
        }
    }
}

fn shows(view: &View, id: u32, text: &str) -> bool {
    let query = Query::new(text, Case::Sensitive).unwrap();
    view.panes
        .get(&id)
        .is_some_and(|p| p.with_terminal(|t| t.search(&query, None, Direction::Forward).is_some()))
}

fn has_red_pixel(view: &View, id: u32) -> bool {
    view.panes[&id].with_terminal(|terminal| {
        let mut placements = Vec::new();
        terminal.image_placements(&mut placements);
        placements.iter().any(|p| {
            terminal
                .image(p.image)
                .is_some_and(|img| img.rgba == [255, 0, 0, 255])
        })
    })
}

#[test]
fn desktop_views_follow_the_cli_and_reattach_to_the_same_pty() {
    let Some(path) = std::env::var_os("TERMY_TEST_DISPLAY") else {
        let rt = Runtime::new();
        rt.config("[scrollback]\nlines = 200\ninactive_tab_lines = 2");
        rt.ok(&["start"]);
        let result = rt
            .isolated(Command::new(std::env::current_exe().unwrap()))
            .args([
                "--exact",
                "desktop_views_follow_the_cli_and_reattach_to_the_same_pty",
                "--nocapture",
            ])
            .env("TERMY_TEST_DISPLAY", &rt.0)
            .status()
            .unwrap();
        assert!(result.success());
        return;
    };
    let rt = std::mem::ManuallyDrop::new(Runtime(path.into()));
    let mut display = Display::open(Launch::default());
    let view = display.until(|v| v.panes.len() == 1);
    let session = format!("s{}", view.session);
    let tab = format!("t{}", view.tabs[0].id);
    let left = view.tabs[0].focus;
    let left_id = format!("p{left}");
    view.panes[&left].write(b"printf '\\033]2;app-title\\007\\007'; echo shell=$$\r");
    let view = display.until(|v| v.panes[&left].with_terminal(|t| t.title() == "app-title"));
    let bells = view.panes[&left].with_terminal(|t| {
        t.drain_events()
            .filter(|e| matches!(e, Event::Bell))
            .count()
    });
    assert_eq!(bells, 1);
    view.panes[&left].write(b"i=0; while [ $i -lt 60 ]; do echo line=$i; i=$((i+1)); done\r");
    display.until(|v| shows(v, left, "line=59"));
    let temp = rt.ok(&["tab", "new"]);
    rt.ok(&["tab", "switch", &tab]);
    rt.ok(&["tab", "close", &temp]);
    let view = display.until(|v| v.tabs.len() == 1 && !shows(v, left, "line=14"));
    view.panes[&left].with_terminal(|t| {
        let query = Query::new("line=59", Case::Sensitive).unwrap();
        let found = t.search(&query, None, Direction::Forward).unwrap();
        t.select(found.start, SelectionMode::Simple);
        t.select_to(found.end);
        assert_eq!(t.selection_text(), "line=59");
    });
    view.panes[&left].clear_history();
    let view = display.until(|v| v.panes[&left].with_terminal(|t| t.history_len() == 0));
    assert_eq!(
        view.panes[&left].with_terminal(|t| t.selection_text()),
        "line=59"
    );
    let right = rt.ok(&["split", "right"]);
    let right_id = right[1..].parse().unwrap();
    let side = display.until(|v| v.panes.len() == 2 && v.tabs[v.active].focus == right_id);
    side.panes[&right_id].resize(43, 17, (430, 340));
    let side =
        display.until(|v| v.panes[&right_id].with_terminal(|t| (t.cols(), t.rows()) == (43, 17)));
    side.panes[&right_id].write(b"stty size; echo source=$TERMY_PANE\r");
    let marker = format!("source={right}");
    let side = display.until(|v| shows(v, right_id, &marker));
    assert!(shows(side, right_id, "17 43"));
    assert!(!shows(side, left, &marker));
    rt.ok(&["focus", &left_id]);
    display.until(|v| v.tabs[0].focus == left);
    let detached = rt.ok(&["session", "new", "away", "--no-focus"]);
    let new_tab = rt.ok(&["tab", "new", "-s", &detached, "another"]);
    assert!(rt.ok(&["ls", "--json"]).contains(&format!(
        "\"name\":\"away\",\"active\":true,\"attached\":true,\"tab\":\"{new_tab}\""
    )));
    display.until(|v| format!("s{}", v.session) == detached && v.tabs.len() == 2);
    let switch = rt
        .ctl()
        .env("TERMY_PANE", &left_id)
        .args(["session", "switch", &session])
        .output()
        .unwrap();
    assert!(switch.status.success());
    assert!(
        rt.ok(&["ls", "--json"])
            .contains("\"active\":true,\"attached\":true")
    );
    let view = display.until(|v| v.tabs[0].focus == left);
    view.panes[&left].write(b"printf '\\033_Ga=T,q=2,i=1,f=24,s=1,v=1;/wAA\\033\\\\'\r");
    display.until(|v| has_red_pixel(v, left));
    drop(display);
    rt.until(&["ls", "--json"], |s| !s.contains("\"attached\":true"));
    rt.ok(&[
        "send",
        "-p",
        &right,
        "--enter",
        "printf '\\033]52;c;?\\007'; echo detached=$TERMY_PANE",
    ]);
    let marker = format!("detached={right}");
    rt.ok(&["wait", "-p", &right, &marker]);
    let mut display = Display::open(Launch::default());
    let view = display.until(|v| v.panes.len() == 2 && shows(v, right_id, &marker));
    assert_eq!(view.tabs[0].focus, left);
    assert!(has_red_pixel(view, left));
    view.panes[&right_id].with_terminal(|t| {
        assert_eq!(t.pending_clipboard_read(), None);
        assert!(
            !t.drain_events()
                .any(|e| matches!(e, Event::ClipboardReadRequest { .. }))
        );
    });
    view.panes[&right_id].clear_screen();
    display.until(|v| !shows(v, right_id, &marker));
    assert!(!rt.ok(&["capture", "-p", &right]).contains(&marker));
    drop(display);
    rt.until(&["ls", "--json"], |s| !s.contains("\"attached\":true"));
    let mut explicit = Display::open(Launch {
        grid: Some((98, 37)),
        command: vec![
            "/bin/sh".into(),
            "-c".into(),
            "stty size; read unused".into(),
        ],
        ..Default::default()
    });
    let view = explicit.until(|v| shows(v, v.tabs[0].focus, "37 98"));
    view.panes[&view.tabs[0].focus].write(b"\r");
    explicit.closed();
    assert!(!rt.ok(&["ls", "--json"]).contains("\"attached\":true"));
}
