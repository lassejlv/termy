use super::tabs::isolated;
use super::*;
use termy_server::Pin;
use termy_server::TabAction;
use termy_server::layout::{Axis, Node};

const ENABLED: &str =
    "[general]\nrestore_workspace = true\n[shell]\nworking_dir_fallback = 'home'\n";

fn pids(rt: &Runtime) -> Vec<u32> {
    rt.ok(&["ls", "--json"])
        .split("\"pid\":")
        .skip(1)
        .map(|s| s.split(',').next().unwrap().parse().unwrap())
        .collect()
}

#[test]
fn a_live_desktop_reattaches_but_host_shutdown_recovers_only_the_layout() {
    isolated(|rt| {
        rt.config(ENABLED);
        let mut display = Display::open(Launch::default());
        let first = display.until(|_| true).tabs[0].id;
        for dir in ["second", "third", "right", "below"] {
            fs::create_dir(rt.0.join(dir)).unwrap();
        }
        let path = |dir: &str| rt.0.join(dir).to_str().unwrap().to_owned();
        rt.ok(&["tab", "new", "--cwd", &path("second")]);
        rt.ok(&["tab", "new", "--cwd", &path("third")]);
        let third = display.until(|v| v.tabs.len() == 3).tabs[2].id;
        display.client.tab(TabAction::Move(third, first));
        display.until(|v| v.tabs[0].id == third);
        rt.ok(&["tab", "switch", "next"]);
        let right = rt.ok(&["split", "right", "--cwd", &path("right")]);
        rt.ok(&["split", "below", "--cwd", &path("below")]);
        rt.ok(&["pane", "focus", &right]);
        let view = display.until(|v| v.active == 1 && v.panes.len() == 5);
        let middle = view.tabs[1].id;
        display
            .client
            .tab(TabAction::Ratios(middle, vec![0.625, 0.375]));
        let matches = |v: &View| {
            v.active == 1
                && v.tabs[1].panes().get(1) == Some(&v.tabs[1].focus)
                && matches!(&v.tabs[1].root, Node::Split {axis: Axis::Row, ratio: 0.625, children}
                    if matches!(children[1], Node::Split {axis: Axis::Column, ratio: 0.375, ..}))
        };
        let view = display.until(matches);
        let pane = view.tabs[1].focus;
        view.panes[&pane].write(b"echo old-output; touch no-replay\r");
        display.until(|v| shows(v, pane, "old-output"));
        rt.until(&["ls"], |_| rt.0.join("right/no-replay").exists());
        let before = pids(rt);
        drop(display);
        rt.until(&["ls", "--json"], |s| s.contains("\"attached\":false"));
        let mut live = Display::open(Launch::default());
        assert!(shows(live.until(matches), pane, "old-output"));
        assert_eq!(pids(rt), before);
        rt.ok(&["shutdown"]);
        drop(live);
        fs::remove_file(rt.0.join("right/no-replay")).unwrap();
        assert_eq!(rt.ok(&["ls"]), "");
        let mut restored = Display::open(Launch::default());
        let view = restored.until(|_| true);
        assert_eq!(view.tabs.len(), 3);
        assert!(matches(view));
        let ids: Vec<_> = view.tabs.iter().flat_map(|t| t.panes()).collect();
        for (id, dir) in ids.iter().zip(["third", "", "right", "below", "second"]) {
            assert_eq!(
                view.panes[id].cwd().unwrap().canonicalize().unwrap(),
                rt.0.join(dir).canonicalize().unwrap()
            );
            assert!(!shows(view, *id, "old-output"));
        }
        assert_eq!(ids.len(), 5);
        assert!(pids(rt).iter().all(|pid| !before.contains(pid)));
        assert!(!rt.0.join("right/no-replay").exists());
        let mut second = Display::open(Launch::default());
        assert_eq!(second.until(|_| true).panes.len(), 1);
        assert_eq!(pids(rt).len(), 6);
    });
}

fn state(rt: &Runtime) -> Option<PathBuf> {
    fs::read_dir(rt.0.join(".local/state/termy"))
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| path.extension().is_some_and(|s| s == "bin"))
}

#[test]
fn native_recovery_pins_the_selected_tab_and_opens_the_others_inactive() {
    let pinned = |pin| {
        Display::open(Launch {
            pin: Some(pin),
            ..Launch::default()
        })
    };
    isolated(|rt| {
        rt.config(ENABLED);
        let mut first = pinned(Pin::Selected);
        let a = first.until(|v| v.native).tabs[0].id;
        let mut middle = pinned(Pin::After(a));
        let b = middle.until(|v| v.native).tabs[0].id;
        let right = rt.ok(&["split", "right"]);
        rt.ok(&["split", "below"]);
        rt.ok(&["focus", &right]);
        let mut last = pinned(Pin::After(b));
        last.until(|v| v.native);
        last.client.set_focused(false);
        middle.client.set_focused(true);
        rt.until(&["whoami"], |s| s.ends_with(&format!(" t{b} {right}")));
        rt.ok(&["shutdown"]);
        drop((first, middle, last));

        assert_eq!(rt.ok(&["ls"]), "");
        let mut primary = pinned(Pin::Selected);
        let view = primary.until(|v| v.native);
        assert_eq!(view.tabs.len(), 1);
        let selected = &view.tabs[0];
        assert_eq!(selected.panes().len(), 3);
        assert_eq!(selected.focus, selected.panes()[1]);
        let order: Vec<_> = rt
            .ok(&["tab", "list"])
            .lines()
            .map(|line| {
                line.split_whitespace().next().unwrap()[1..]
                    .parse::<u32>()
                    .unwrap()
            })
            .collect();
        assert_eq!(order.len(), 3);
        assert_eq!(order[1], selected.id);
        assert_eq!(
            view.windows,
            [(view.session, order[0]), (view.session, order[2])]
        );
        let mut background = Vec::new();
        for &(_, id) in &view.windows {
            let mut window = pinned(Pin::Tab(id));
            window.client.set_focused(false);
            let tab = window.until(|v| v.native);
            assert_eq!(tab.tabs[0].id, id);
            assert!(!tab.raise && !tab.focus && tab.windows.is_empty());
            background.push(window);
        }
        assert_eq!(
            rt.ok(&["whoami"]),
            format!("s{} t{} p{}", view.session, selected.id, selected.focus)
        );
        assert_eq!(pids(rt).len(), 5);
    });
}

fn two_tabs(rt: &Runtime) -> Display {
    rt.config(ENABLED);
    let mut display = Display::open(Launch::default());
    display.until(|_| true);
    rt.ok(&["tab", "new", "private-label"]);
    display.until(|v| v.tabs.len() == 2);
    display
}

#[test]
fn a_directory_report_triggers_a_private_save_but_is_not_a_local_path() {
    use std::os::unix::fs::MetadataExt;

    isolated(|rt| {
        let mut display = two_tabs(rt);
        rt.until(&["ls"], |_| state(rt).is_some());
        let file = state(rt).unwrap();
        let original = fs::File::open(&file).unwrap();
        assert_eq!(original.metadata().unwrap().mode() & 0o777, 0o600);
        assert_eq!(
            file.parent().unwrap().metadata().unwrap().mode() & 0o777,
            0o700
        );
        let actual = rt.0.join("actual");
        let fake = rt.0.join("remote-only");
        fs::create_dir(&actual).unwrap();
        fs::create_dir(&fake).unwrap();
        let view = display.until(|_| true);
        let pane = view.tabs[1].focus;
        let command = format!(
            "cd actual && printf '\\033]7;file://other{}\\007private-output\\n'\r",
            fake.display()
        );
        view.panes[&pane].write(command.as_bytes());
        display.until(|v| shows(v, pane, "private-output"));
        rt.until(&["ls"], |_| {
            fs::read(&file).is_ok_and(|bytes| String::from_utf8_lossy(&bytes).contains("/actual"))
        });
        assert_ne!(
            original.metadata().unwrap().ino(),
            file.metadata().unwrap().ino()
        );
        let data = fs::read(&file).unwrap();
        let text = String::from_utf8_lossy(&data);
        for forbidden in [
            "private-label",
            "private-output",
            "remote-only",
            "printf",
            "TERMY_PANE",
        ] {
            assert!(!text.contains(forbidden), "saved {forbidden}");
        }
        let host = rt.ok(&["status", "--json"]);
        let pid: u32 = host
            .split_once("\"pid\":")
            .unwrap()
            .1
            .split(',')
            .next()
            .unwrap()
            .parse()
            .unwrap();
        assert!(pid > 1);
        assert!(
            Command::new("kill")
                .args(["-KILL", &pid.to_string()])
                .status()
                .unwrap()
                .success()
        );
        drop(display);
        rt.until(&["status"], |s| s == "stopped");
        assert_eq!(rt.ok(&["ls"]), "");
        let mut restored = Display::open(Launch::default());
        let view = restored.until(|_| true);
        assert_eq!(view.tabs.len(), 2);
        assert_eq!(
            view.panes[&view.tabs[1].focus].cwd(),
            Some(actual.canonicalize().unwrap())
        );
        rt.ok(&["shutdown"]);
        drop(restored);
        fs::remove_dir(actual).unwrap();
        assert_eq!(rt.ok(&["ls"]), "");
        let mut fallback = Display::open(Launch::default());
        let view = fallback.until(|_| true);
        assert_eq!(view.tabs.len(), 2);
        assert_eq!(view.panes[&view.tabs[1].focus].cwd(), Some(rt.0.clone()));
    });
}

#[test]
fn explicit_launches_and_control_clients_do_not_recover() {
    isolated(|rt| {
        for launch in [
            Launch {
                cwd: Some(rt.0.clone()),
                ..Launch::default()
            },
            Launch {
                command: vec!["/bin/cat".into()],
                ..Launch::default()
            },
            Launch {
                new_tab: true,
                ..Launch::default()
            },
            Launch {
                new_window: true,
                ..Launch::default()
            },
        ] {
            let saved = two_tabs(rt);
            rt.ok(&["shutdown"]);
            drop(saved);
            assert_eq!(rt.ok(&["ls"]), "");
            let mut explicit = Display::open(launch);
            assert_eq!(explicit.until(|_| true).panes.len(), 1);
            rt.ok(&["session", "close"]);
            explicit.closed();
        }
        let saved = two_tabs(rt);
        rt.ok(&["shutdown"]);
        drop(saved);
        rt.ok(&["session", "new"]);
        let before = pids(rt);
        let mut live = Display::open(Launch::default());
        assert_eq!(live.until(|_| true).panes.len(), 1);
        assert_eq!(pids(rt), before);
    });
}

#[test]
fn only_the_last_focused_desktop_is_saved_and_its_program_is_not_replayed() {
    isolated(|rt| {
        rt.config(ENABLED);
        let mut first = Display::open(Launch {
            command: vec![
                "/bin/sh".into(),
                "-c".into(),
                "touch program-ran; exec /bin/cat".into(),
            ],
            ..Launch::default()
        });
        first.until(|_| true);
        rt.until(&["ls"], |_| rt.0.join("program-ran").exists());
        rt.ok(&["tab", "new"]);
        let saved = first.until(|v| v.tabs.len() == 2).session;
        let mut other = Display::open(Launch::default());
        other.until(|_| true);
        first.client.set_focused(true);
        rt.until(&["whoami"], |s| s.starts_with(&format!("s{saved} ")));
        drop(other);
        drop(first);
        rt.until(&["ls", "--json"], |s| !s.contains("\"attached\":true"));
        rt.ok(&["session", "new"]);
        rt.ok(&["shutdown"]);
        fs::remove_file(rt.0.join("program-ran")).unwrap();
        let bytes = fs::read(state(rt).unwrap()).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("program-ran"));
        assert_eq!(rt.ok(&["ls"]), "");
        let mut restored = Display::open(Launch::default());
        let view = restored.until(|_| true);
        assert_eq!(view.tabs.len(), 2);
        let pane = view.tabs[0].focus;
        view.panes[&pane].write(b"echo fresh=$TERMY_PANE\r");
        restored.until(|v| shows(v, pane, &format!("fresh=p{pane}")));
        assert!(!rt.0.join("program-ran").exists());
        assert_eq!(pids(rt).len(), 2);
    });
}

#[test]
fn disabling_recovery_or_closing_the_last_tab_forgets_the_layout() {
    isolated(|rt| {
        let display = two_tabs(rt);
        rt.until(&["ls"], |_| state(rt).is_some());
        rt.config("[general]\nrestore_workspace = false\n");
        display
            .client
            .configure(true, termy_engine::ColorScheme::Dark);
        rt.until(&["ls"], |_| state(rt).is_none());
        rt.config(ENABLED);
        display
            .client
            .configure(true, termy_engine::ColorScheme::Dark);
        rt.until(&["ls"], |_| state(rt).is_some());
        rt.ok(&["tab", "close"]);
        rt.ok(&["tab", "close"]);
        display.closed();
        rt.until(&["ls"], |_| state(rt).is_none());
        rt.ok(&["shutdown"]);
        assert!(state(rt).is_none());
    });
}

#[test]
fn the_default_does_not_save_and_clears_a_previous_opt_in_at_startup() {
    isolated(|rt| {
        let mut fresh = Display::open(Launch::default());
        fresh.until(|_| true);
        rt.ok(&["tab", "new"]);
        rt.ok(&["shutdown"]);
        drop(fresh);
        assert!(state(rt).is_none());
        rt.ok(&["start"]);
        let saved = two_tabs(rt);
        rt.ok(&["shutdown"]);
        drop(saved);
        assert!(state(rt).is_some());
        rt.config("");
        assert_eq!(rt.ok(&["ls"]), "");
        assert!(state(rt).is_none());
        let mut next = Display::open(Launch::default());
        assert_eq!(next.until(|_| true).panes.len(), 1);
    });
}

#[test]
fn damaged_oversized_and_public_files_do_not_block_a_fresh_shell() {
    isolated(|rt| {
        let display = two_tabs(rt);
        rt.ok(&["shutdown"]);
        drop(display);
        let file = state(rt).unwrap();
        let valid = fs::read(&file).unwrap();
        let other = rt.0.join("outside");
        fs::rename(&file, &other).unwrap();
        std::os::unix::fs::symlink(&other, &file).unwrap();
        rt.ok(&["start"]);
        let mut fresh = Display::open(Launch::default());
        assert_eq!(fresh.until(|_| true).panes.len(), 1);
        rt.ok(&["shutdown"]);
        drop(fresh);
        assert!(!file.is_symlink());
        assert_eq!(fs::read(other).unwrap(), valid);
        for data in [
            vec![0; (1 << 20) + 1],
            valid[..valid.len() - 1].to_vec(),
            valid.clone(),
        ] {
            fs::write(&file, &data).unwrap();
            if data == valid {
                fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
            }
            assert_eq!(rt.ok(&["ls"]), "");
            let mut fresh = Display::open(Launch::default());
            assert_eq!(fresh.until(|_| true).panes.len(), 1);
            rt.ok(&["shutdown"]);
            assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        }
    });
}
