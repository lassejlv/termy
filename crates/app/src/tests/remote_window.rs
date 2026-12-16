use std::process::Command;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use super::*;
use termy_engine::config::Action;
use termy_server::{Launch, Remote};

#[test]
#[ignore = "needs TERMY_TEST_HOST, namespaces, iproute2, util-linux, Python 3 and /usr/bin/tailscale"]
fn rune_viewer() {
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
            concat!(env!("CARGO_MANIFEST_DIR"), "/../server/tests/viewer.py"),
        ])
        .arg(std::env::var_os("TERMY_TEST_HOST").expect("path to the built termy-headless"))
        .arg(std::env::current_exe().unwrap())
        .arg("tests::remote_window::rune_viewer")
        .status()
        .unwrap();
    assert!(status.success());
}

fn ctl(args: &[&str]) -> String {
    let out = Command::new("/tmp/termy")
        .args(["ctl", "--server", "fixture"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn exercise() {
    let (wake, rx) = mpsc::channel();
    let mut rt = runtime_with("", |s| {
        s.remote = Some(crate::remote::Window::connecting("fixture"));
    });
    rt.state.connect(
        Launch {
            remote: Some(Remote::new("fixture", Some("s1")).unwrap()),
            ..Launch::default()
        },
        Arc::new(move || {
            let _ = wake.send(());
        }),
    );
    let until = |rt: &mut Runtime<Term>, ready: fn(&Term) -> bool| {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            rt.frame(FRAME);
            if ready(&rt.state) {
                return;
            }
            rx.recv_timeout(end.saturating_duration_since(Instant::now()))
                .expect("display wake");
        }
    };
    until(&mut rt, |s| {
        s.pane().backend.projected() && !s.input_paused()
    });
    assert_eq!(rt.state.remote.as_ref().unwrap().session, Some(1));
    assert!(rt.find("remote-alias").is_some());
    assert!(rt.find("new-tab").is_none());
    let right = ctl(&["split", "-s", "s1", "right"]);
    ctl(&["resize", "-p", &right, "30", "--axis", "horizontal"]);
    let (width, height) = rt.state.metrics.window_size(127, 38);
    rt.set_viewport((width, height), 2.);
    until(&mut rt, |s| {
        let panes = &s.tab().panes;
        panes.len() == 2 && panes[0].size.0 > 80 && panes[1].size.0 < 40 &&
            panes.iter().all(|p| matches!(&p.backend, Backend::Remote(v) if v.with_terminal(|t| (t.cols(), t.rows()) == p.size)))
    });
    assert!(rt.find("new-tab").is_none());
    let board = rune::clipboard::memory();
    rt.use_clipboard(&board);
    board.set_text("printf 'from:%s\\n' rune");
    rt.update(|s, tx| {
        s.run(Action::NewTab, tx);
        assert!(s.waiting_for_tab());
        s.run(Action::Paste, tx);
        s.tab_input(crate::tab_input::Input::Commit("\r".into()));
    });
    rt.frame(FRAME);
    rt.frame(FRAME);
    board.set_text("changed");
    until(&mut rt, |s| {
        s.tabs.len() == 2
            && matches!(&s.pane().backend, Backend::Remote(v) if v.with_terminal(|t| t.text().contains("from:rune")))
    });
    assert!(rt.find("new-tab").is_some());
    let id = format!("p{}", rt.state.tab().focus);
    assert!(ctl(&["capture", "-p", &id]).contains("from:rune"));
    assert!(!ctl(&["capture", "-p", &right]).contains("from:rune"));
    board.set_text(&"x".repeat((1 << 20) + 1));
    rt.update(|s, tx| {
        s.run(Action::Paste, tx);
        s.tab_input(crate::tab_input::Input::Commit("echo never-send\r".into()));
    });
    rt.frame(FRAME);
    rt.frame(FRAME);
    rt.update(|s, _| s.type_with(|_, out| out.extend(b"printf 'still:%s\\n' live\r")));
    until(
        &mut rt,
        |s| matches!(&s.pane().backend, Backend::Remote(v) if v.with_terminal(|t| t.text().contains("still:live"))),
    );
    assert!(!ctl(&["capture", "-p", &id]).contains("never-send"));
    press(&mut rt, Key::Command('w'), shortcut());
    until(&mut rt, |s| s.tabs.len() == 1 && !s.waiting_for_tab());
    assert!(rt.find("new-tab").is_none());
    let deadline = Instant::now() + Duration::from_secs(5);
    while rx.recv_timeout(Duration::from_millis(200)).is_ok() {
        assert!(
            Instant::now() < deadline,
            "remote display never became idle"
        );
        rt.frame(FRAME);
    }
    assert_eq!(
        rx.recv_timeout(Duration::from_millis(2200)),
        Err(mpsc::RecvTimeoutError::Timeout)
    );
}
