use super::*;
use termy_server::TabAction;

pub(super) fn isolated(test: impl FnOnce(&Runtime)) {
    if let Some(path) = std::env::var_os("TERMY_TEST_TABS") {
        let rt = std::mem::ManuallyDrop::new(Runtime(path.into()));
        test(&rt);
        return;
    }
    let rt = Runtime::new();
    rt.ok(&["start"]);
    let result = rt
        .isolated(Command::new(std::env::current_exe().unwrap()))
        .args([
            "--exact",
            std::thread::current().name().unwrap(),
            "--nocapture",
        ])
        .env("TERMY_TEST_TABS", &rt.0)
        .status()
        .unwrap();
    assert!(result.success());
}

#[test]
fn a_new_tab_falls_back_to_a_window_if_the_host_retires_before_greeting() {
    isolated(|rt| {
        rt.ok(&["shutdown"]);
        let listener = UnixListener::bind(rt.0.join("server.sock")).unwrap();
        let host = std::thread::spawn(move || {
            listener.accept().unwrap();
        });
        assert!(!Launch::default().forward_tab().unwrap());
        host.join().unwrap();
    });
}

#[test]
fn desktop_tab_actions_edit_only_the_attached_session() {
    isolated(|rt| {
        let mut display = Display::open(Launch::default());
        let view = display.until(|v| v.tabs.len() == 1);
        let first = view.tabs[0].id;
        let left = view.tabs[0].focus;
        let original = rt.ok(&["whoami"]);
        display.client.open_tab(Launch::default());
        let view = display.until(|v| v.tabs.len() == 2 && v.active == 1);
        let second = view.tabs[1].id;
        let right = view.tabs[1].focus;
        assert_eq!(view.tab_target, Some(right));
        view.panes[&right].write(b"echo new=$TERMY_PANE\r");
        let marker = format!("new=p{right}");
        display.until(|v| shows(v, right, &marker));
        assert!(
            !rt.ok(&["capture", "-p", &format!("p{left}")])
                .contains("new=")
        );
        let other = rt.ok(&["tab", "new", "Logs", "--no-focus"]);
        let view = display.until(|v| v.tabs.len() == 3);
        assert_eq!(view.tabs[2].name.as_deref(), Some("Logs"));
        display.client.tab(TabAction::Select(first));
        display.until(|v| v.active == 0);
        assert_eq!(rt.ok(&["whoami"]), original);
        display.client.tab(TabAction::Select(second));
        display.until(|v| v.active == 1);
        display
            .client
            .tab(TabAction::Select(other[1..].parse().unwrap()));
        display.until(|v| v.active == 2);
        assert!(rt.ok(&["whoami"]).contains(&other));
        display.client.tab(TabAction::Select(second));
        display.until(|v| v.active == 1);
        display
            .client
            .tab(TabAction::Rename(second, "Build".into()));
        display.client.tab(TabAction::Move(second, first));
        let view = display.until(|v| v.active == 0 && v.tabs[0].id == second);
        assert_eq!(view.tabs[0].name.as_deref(), Some("Build"));
        assert!(
            rt.ok(&["tab", "list"])
                .starts_with(&format!("t{second} * Build"))
        );
        view.panes[&right].write(b"echo selected=$TERMY_PANE\r");
        let marker = format!("selected=p{right}");
        display.until(|v| shows(v, right, &marker));
        assert!(rt.ok(&["capture"]).contains(&marker));
        assert!(
            !rt.ok(&["capture", "-p", &format!("p{left}")])
                .contains(&marker)
        );
        display.client.tab(TabAction::Rename(second, String::new()));
        display.client.tab(TabAction::Move(second, first));
        display.until(|v| v.active == 1 && v.tabs[1].name.is_none());
        display.client.tab(TabAction::Close(first));
        display.until(|v| v.tabs.len() == 2 && v.active == 0);
        assert_eq!(
            rt.ok(&["whoami"]).split_whitespace().last(),
            Some(format!("p{right}").as_str())
        );
        let mut another = Display::open(Launch::default());
        let foreign = another.until(|v| v.tabs.len() == 1).tabs[0].id;
        display.client.tab(TabAction::Close(foreign));
        display.client.tab(TabAction::Select(second));
        display
            .client
            .tab(TabAction::Rename(second, "Still here".into()));
        display.until(|v| v.tabs[0].name.as_deref() == Some("Still here"));
        assert!(rt.ok(&["ls"]).contains(&format!("t{foreign}")));
        assert!(
            rt.ok(&["capture", "-p", &format!("p{right}")])
                .contains(&marker)
        );
        display.client.open_tab(Launch::default());
        let view = display.until(|v| v.tabs.len() == 3 && v.active == 1);
        let temp = view.tabs[1].id;
        display.client.tab(TabAction::CloseSingle(temp));
        display.until(|v| v.tabs.len() == 2);
        display
            .client
            .tab(TabAction::Rename(second, "Original".into()));
        let view =
            display.until(|v| v.tabs.len() == 2 && v.tabs[0].name.as_deref() == Some("Original"));
        assert_eq!(view.tabs[0].focus, right);
        assert!(shows(view, right, &marker));
    });
}

#[test]
fn a_later_launch_reaches_the_selected_view_even_after_the_first_window_closed() {
    isolated(|rt| {
        let mut first = Display::open(Launch::default());
        let sid = first.until(|v| v.tabs.len() == 1).session;
        let mut another = Display::open(Launch::default());
        let other = another.until(|v| v.tabs.len() == 1).session;
        drop(first);
        rt.until(&["session", "list", "--json"], |s| {
            s.contains("\"attached\":false")
        });
        let launch = rt
            .isolated(Command::new(env!("CARGO_BIN_EXE_termy")))
            .args([
                "--new-tab",
                "-e",
                "/bin/sh",
                "-c",
                "echo forwarded=$TERMY_TAB; read a",
            ])
            .output()
            .unwrap();
        assert!(launch.status.success(), "{launch:?}");
        let view = another.until(|v| v.tabs.len() == 2 && v.active == 1);
        let launched = view.tabs[1].focus;
        let line = format!("forwarded=t{}", view.tabs[1].id);
        another.until(|v| shows(v, launched, &line));
        assert_eq!(rt.ok(&["capture"]).trim(), line);

        assert_eq!(
            rt.ok(&["tab", "list", "-s", &format!("s{sid}")])
                .lines()
                .count(),
            1
        );
        assert_eq!(
            rt.ok(&["tab", "list", "-s", &format!("s{other}")])
                .lines()
                .count(),
            2
        );
    });
}

#[test]
fn a_stale_session_or_tab_rejects_following_input() {
    isolated(|rt| {
        let mut display = Display::open(Launch::default());
        let view = display.until(|v| v.tabs.len() == 1);
        let session = view.session;
        let first = view.tabs[0].id;
        let missing = rt.ok(&["tab", "new", "--no-focus"]);
        rt.ok(&["tab", "close", &missing]);
        display
            .client
            .tab(TabAction::Select(missing[1..].parse().unwrap()));
        let rejected = display.until(|v| v.tab_target == Some(0));
        assert_eq!(rejected.tabs[0].id, first);
        let away = rt.ok(&["session", "new", "other"]);
        display.client.open_tab(Launch::default());
        let switched = display.until(|v| v.session != session && v.tab_target == Some(0));
        assert_eq!(format!("s{}", switched.session), away);
        assert_eq!(switched.tabs.len(), 1);
        assert_eq!(rt.ok(&["tab", "list"]).lines().count(), 1);
    });
}

#[test]
fn a_close_confirmation_cannot_include_a_later_split() {
    isolated(|rt| {
        let mut display = Display::open(Launch::default());
        display.until(|v| v.tabs.len() == 1);
        let tab = rt.ok(&[
            "tab",
            "new",
            "Busy",
            "--",
            "/bin/sh",
            "-c",
            "echo waiting; read a",
        ]);
        let id = tab[1..].parse::<u32>().unwrap();
        display.until(|v| v.tabs[v.active].id == id && shows(v, v.tabs[v.active].focus, "waiting"));
        display.client.tab(TabAction::CloseSingle(id));
        let view = display.until(|v| v.confirm_close.as_ref().is_some_and(|(t, _)| *t == id));
        assert_eq!(view.tab_target, Some(0));
        let extra = rt.ok(&["split", "--no-focus"]);
        display.until(|v| v.tabs[v.active].panes().len() == 2);
        display.client.tab(TabAction::ConfirmClose(id));
        let deadline = Instant::now() + Duration::from_secs(5);
        'wait: loop {
            for event in display.client.poll() {
                if let DisplayEvent::Error(message) = event {
                    assert!(message.contains("changed"));
                    break 'wait;
                }
            }
            display
                .wakes
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
        }
        assert!(rt.ok(&["pane", "list"]).contains(&extra));
        assert!(rt.ok(&["capture", "-t", &tab]).contains("waiting"));
    });
}

#[test]
fn desktop_pane_actions_split_focus_resize_and_close_by_id() {
    use termy_engine::config::Side;
    use termy_server::layout::{Axis, Node};

    fn ratios(view: &View) -> Vec<f32> {
        let mut out = Vec::new();
        view.tabs[view.active].root.ratios(&mut out);
        out
    }

    isolated(|rt| {
        let mut display = Display::open(Launch::default());
        let view = display.until(|v| v.tabs.len() == 1);
        let tab = view.tabs[0].id;
        let first = view.tabs[0].focus;

        display.client.tab(TabAction::Split(first, Side::Right));
        let view = display.until(|v| v.tabs[0].panes().len() == 2);
        let right = view.tabs[0].focus;
        assert_ne!(right, first);
        assert_eq!(view.tab_target, Some(right));
        assert!(matches!(
            view.tabs[0].root,
            Node::Split {
                axis: Axis::Row,
                ..
            }
        ));
        view.panes[&right].write(b"echo right=$TERMY_PANE\r");
        display.until(|v| shows(v, right, &format!("right=p{right}")));
        assert!(
            !rt.ok(&["capture", "-p", &format!("p{first}")])
                .contains("right=")
        );

        display.client.tab(TabAction::Split(right, Side::Down));
        let view = display.until(|v| v.tabs[0].panes().len() == 3);
        let below = view.tabs[0].focus;
        assert_eq!(view.tabs[0].panes(), [first, right, below]);

        display.client.tab(TabAction::Focus(first));
        display.until(|v| v.tabs[0].focus == first && v.tab_target == Some(first));
        assert!(rt.ok(&["whoami"]).ends_with(&format!("p{first}")));

        display.client.tab(TabAction::Ratios(tab, vec![0.3, 0.75]));
        display.until(|v| ratios(v) == [0.3, 0.75]);
        display.client.tab(TabAction::Ratios(tab, vec![0.5]));
        display.until(|v| v.tab_target == Some(0));
        assert_eq!(ratios(display.view.as_ref().unwrap()), [0.3, 0.75]);

        display.view.as_ref().unwrap().panes[&below].write(b"exit\r");
        display.until(|v| v.tabs[0].panes() == [first, right]);

        let busy = rt.ok(&[
            "split",
            "-p",
            &format!("p{right}"),
            "--",
            "/bin/sh",
            "-c",
            "echo waiting; read a",
        ]);
        let busy = busy[1..].parse::<u32>().unwrap();
        display.until(|v| shows(v, busy, "waiting"));
        display.client.tab(TabAction::ClosePane(busy));
        let view = display.until(|v| v.confirm_close.as_ref().is_some_and(|(p, _)| *p == busy));
        assert_eq!(view.tab_target, Some(0));
        assert_eq!(view.tabs[0].panes().len(), 3);
        display.client.tab(TabAction::ConfirmClosePane(busy));
        display.until(|v| v.tabs[0].panes() == [first, right]);

        display.client.tab(TabAction::ClosePane(right));
        display.until(|v| v.tabs[0].root == Node::Pane(first));
        rt.ok(&["tab", "new"]);
        display.until(|v| v.tabs.len() == 2);
        let last = display.view.as_ref().unwrap().tabs[1].focus;
        display.client.tab(TabAction::ClosePane(last));
        display.until(|v| v.tabs.len() == 1 && v.tabs[0].id == tab);
    });
}
