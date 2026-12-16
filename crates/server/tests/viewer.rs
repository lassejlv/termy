#![cfg(target_os = "linux")]

use std::io;
use std::process::Command;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use termy_server::{Client, DisplayEvent, Launch, Remote, TabAction, View};

#[test]
#[ignore = "needs user/network/mount namespaces, iproute2, util-linux, Python 3 and /usr/bin/tailscale"]
fn isolated_remote_window() {
    if std::env::var_os("TERMY_VIEW_FIXTURE").is_some() {
        assert_eq!(std::env::var("HOME").unwrap(), "/tmp/client");
        return exercise();
    }
    let status = Command::new("unshare")
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/bin")
        .args([
            "--user",
            "--map-user=65534",
            "--map-group=65534",
            "--keep-caps",
            "--mount",
            "--net",
            "--pid",
            "--fork",
            "--mount-proc",
            "--kill-child",
            "--",
            "python3",
            "-B",
            concat!(env!("CARGO_MANIFEST_DIR"), "/tests/viewer.py"),
            env!("CARGO_BIN_EXE_termy-headless"),
        ])
        .arg(std::env::current_exe().unwrap())
        .status()
        .unwrap();
    assert!(status.success());
}

fn host(action: &str) {
    println!("fixture:{action}");
    let mut ack = String::new();
    io::stdin().read_line(&mut ack).unwrap();
    assert_eq!(ack, "ok\n");
}

fn ctl(args: &[&str]) -> String {
    let result = Command::new("/tmp/termy")
        .args(["ctl", "--server", "fixture"])
        .args(args)
        .output()
        .unwrap();
    assert!(result.status.success(), "{args:?}: {result:?}");
    String::from_utf8(result.stdout).unwrap().trim().to_owned()
}

struct Window {
    client: Client,
    wake: mpsc::Receiver<()>,
    view: Option<View>,
}

impl Window {
    fn new(session: Option<&str>) -> Self {
        let (wake, rx) = mpsc::channel();
        let launch = Launch {
            remote: Some(Remote::new("fixture", session).unwrap()),
            grid: Some((80, 24)),
            cwd: Some("/client-only".into()),
            input: Some("touch /tmp/host/startup-leak".into()),
            command: vec!["/host-must-not-run-this".into()],
            ..Default::default()
        };
        let client = Client::attach(launch, move || {
            let _ = wake.send(());
        })
        .unwrap();
        Self {
            client,
            wake: rx,
            view: None,
        }
    }

    #[track_caller]
    fn wait(&mut self, ready: impl Fn(&View) -> bool) -> std::result::Result<(), String> {
        let end = Instant::now() + Duration::from_secs(15);
        loop {
            for event in self.client.poll() {
                match event {
                    DisplayEvent::Layout(view) => {
                        assert!(view.tab_controls && !view.raise);
                        self.view = Some(view);
                    }
                    DisplayEvent::Disconnected(e) => return Err(e),
                    DisplayEvent::Error(e) => return Err(format!("action: {e}")),
                    DisplayEvent::Closed => panic!("unexpected close"),
                    DisplayEvent::Type(..) => panic!("unexpected startup input"),
                }
            }
            if self.view.as_ref().is_some_and(&ready) {
                return Ok(());
            }
            self.wake
                .recv_timeout(end.saturating_duration_since(Instant::now()))
                .expect("no matching display update");
        }
    }

    #[track_caller]
    fn until(&mut self, ready: impl Fn(&View) -> bool) -> &View {
        self.wait(ready).unwrap();
        self.view.as_ref().unwrap()
    }

    #[track_caller]
    fn disconnect(&mut self) -> String {
        self.wait(|_| false).unwrap_err()
    }
}

fn exercise() {
    let mut missing = Window::new(Some("s999"));
    assert!(missing.disconnect().contains("not found"));
    assert_eq!(ctl(&["session", "list"]).lines().count(), 1);
    let mut window = Window::new(Some("s1"));
    let view = window.until(|v| v.session == 1);
    let original = view.tabs[0].id;
    let left = view.tabs[0].focus;
    let pane = &view.panes[&left];
    assert!(pane.cwd().is_none());
    pane.resize(105, 36, (840, 576));
    pane.write(b"printf 'x%s\\n' y; printf '\\033]52;c;SGVsbG8=\\007\\033]52;c;?\\007\\033]7;file:///tmp/client-only\\007\\033_Ga=T,f=24,s=1,v=1,c=2,r=1;AQID\\033\\\\'\r");
    let displayed = |v: &View| {
        v.panes[&left].with_terminal(|t| {
            t.cols() == 105 && t.rows() == 36 && t.text().contains("xy") && t.image_count() == 1
        })
    };
    window.until(displayed).panes[&left].with_terminal(|t| {
        assert!(t.drain_events().next().is_none());
        assert!(t.pending_clipboard_read().is_none() && t.cwd().is_none());
        assert!(t.take_output().is_none());
    });
    assert!(
        Window::new(Some("s1"))
            .disconnect()
            .contains("already open")
    );
    assert!(!window.client.open_tab(Launch {
        cwd: Some("/client-only".into()),
        ..Launch::default()
    }));
    assert!(
        window
            .client
            .poll()
            .any(|e| matches!(e, DisplayEvent::Error(_)))
    );
    assert!(window.client.open_tab(Launch::default()));
    let second = window.until(|v| v.tabs.len() == 2 && v.active == 1).tabs[1].id;
    assert!(
        window
            .client
            .tab(TabAction::Rename(second, "scratch".into()))
    );
    window.until(|v| v.tabs[1].name.as_deref() == Some("scratch"));
    assert!(ctl(&["tab", "list", "-s", "s1"]).contains("scratch"));
    assert!(window.client.tab(TabAction::Select(original)));
    window.until(|v| v.active == 0);
    assert!(window.client.tab(TabAction::Close(second)));
    window.until(|v| v.tabs.len() == 1);
    let right = ctl(&["split", "-s", "s1", "right", "--percent", "30"]);
    let rid = right[1..].parse::<u32>().unwrap();
    window.until(|v| v.panes.len() == 2 && v.tabs[0].focus == rid);
    ctl(&["focus", &format!("p{left}")]);
    window.until(|v| v.tabs[0].focus == left);
    host("unshare");
    assert!(window.disconnect().contains("Reconnecting"));
    let stale = window.view.take().unwrap();
    stale.panes[&left].write(b"echo never-replay\r");
    assert!(!window.client.open_tab(Launch::default()));
    host("share");
    let resumed =
        window.until(|v| v.panes[&left].with_terminal(|t| t.text().contains("detached-output")));
    assert!(displayed(resumed));
    stale.panes[&left].write(b"echo stale-generation\r");
    resumed.panes[&left].write("printf '界é:%s\\n' ok\r".as_bytes());
    window.until(|v| v.panes[&left].with_terminal(|t| t.text().contains("界é:ok")));
    let captured = ctl(&["capture", "-p", &format!("p{left}")]);
    assert!(!captured.contains("never-replay") && !captured.contains("stale-generation"));
    host("revoke");
    assert!(window.disconnect().contains("Reconnecting"));
    assert!(
        !window.view.take().unwrap().panes[&left]
            .with_terminal(|t| t.text().contains("denied-output"))
    );
    host("permit");
    window.until(|v| v.panes[&left].with_terminal(|t| t.text().contains("denied-output")));
    drop(window);
    let mut fresh = Window::new(None);
    let view = fresh.until(|v| v.session != 1);
    let id = view.tabs[0].focus;
    view.panes[&id].write(b"printf 'home:%s:%s\\n' \"$PWD\" \"$PATH\"\r");
    fresh.until(|v| {
        v.panes[&id].with_terminal(|t| t.text().contains("home:/tmp/host:/usr/bin:/bin"))
    });
    for count in 2..=16 {
        assert!(fresh.client.open_tab(Launch::default()));
        fresh.until(|v| v.tabs.len() == count);
    }
    assert!(fresh.client.open_tab(Launch::default()));
    assert!(fresh.wait(|_| false).unwrap_err().starts_with("action:"));
    let limited = fresh.view.as_ref().unwrap();
    assert_eq!((limited.tabs.len(), limited.tab_target), (16, Some(0)));
    assert!(fresh.client.tab(TabAction::Select(limited.tabs[0].id)));
    fresh.until(|v| v.active == 0 && v.tabs.len() == 16);
    drop(fresh);
    let mut others = Vec::new();
    for _ in 0..6 {
        let mut viewer = Window::new(None);
        viewer.until(|_| true);
        others.push(viewer);
    }
    let sessions = ctl(&["session", "list"]);
    assert!(Window::new(None).disconnect().contains("window limit"));
    assert_eq!(ctl(&["session", "list"]), sessions);
    drop(others);
    let mut window = Window::new(Some("s1"));
    window.until(displayed);
    host("restart");
    assert!(window.disconnect().contains("Reconnecting"));
    assert!(window.disconnect().contains("restarted"));
    assert!(ctl(&["ls", "--json"]).contains("\"attached\":false"));
    let mut replacement = Window::new(Some("s1"));
    replacement.until(|v| v.session == 1);
    host("change-profile");
    assert!(replacement.disconnect().contains("Reconnecting"));
    assert!(replacement.disconnect().contains("profile changed"));
}
