use super::tabs::isolated;
use super::*;
use termy_engine::config::Side;
use termy_server::TabAction;

fn detached(rt: &Runtime) -> usize {
    rt.ok(&["ls", "--json"])
        .matches("\"attached\":false")
        .count()
}

#[test]
fn a_plain_launch_reattaches_the_session_that_lost_its_window_last() {
    isolated(|rt| {
        let mut first = Display::open(Launch::default());
        let view = first.until(|v| v.tabs.len() == 1);
        let kept = view.session;
        let pane = view.tabs[0].focus;
        first.client.tab(TabAction::Split(pane, Side::Right));
        first.until(|v| v.tabs[0].panes().len() == 2);
        rt.ok(&["tab", "new"]);
        let view = first.until(|v| v.tabs.len() == 2);
        let layout: Vec<_> = view.tabs.iter().map(|t| (t.id, t.root.clone())).collect();
        view.panes[&pane].write(b"echo kept=$TERMY_PANE\r");
        let marker = format!("kept=p{pane}");
        first.until(|v| shows(v, pane, &marker));

        let older = rt.ok(&["session", "new", "older", "--no-focus"]);
        let mut second = Display::open(Launch {
            new_window: true,
            ..Default::default()
        });
        let other = second.until(|v| v.tabs.len() == 1).session;
        assert_ne!(other, kept, "a new window starts a session of its own");
        drop(second);
        rt.until(&["ls", "--json"], |_| detached(rt) == 2);
        drop(first);
        rt.until(&["ls", "--json"], |_| detached(rt) == 3);

        let mut back = Display::open(Launch::default());
        let view = back.until(|v| v.session == kept && v.tabs.len() == 2);
        let reopened: Vec<_> = view.tabs.iter().map(|t| (t.id, t.root.clone())).collect();
        assert_eq!(reopened, layout, "every tab and split comes back");
        assert!(
            shows(view, pane, &marker),
            "the same shells, scrollback and all"
        );

        let mut next = Display::open(Launch::default());
        assert_eq!(next.until(|_| true).session, other, "then the next newest");
        let mut last = Display::open(Launch::default());
        assert_eq!(format!("s{}", last.until(|_| true).session), older);
        assert_eq!(detached(rt), 0);

        let mut fresh = Display::open(Launch::default());
        let new = fresh.until(|_| true).session;
        assert!(![kept, other].contains(&new) && format!("s{new}") != older);
        drop(fresh);
        rt.until(&["ls", "--json"], |_| detached(rt) == 1);
        let mut explicit = Display::open(Launch {
            new_window: true,
            ..Default::default()
        });
        assert_ne!(
            explicit.until(|_| true).session,
            new,
            "a new window never reattaches"
        );
        assert_eq!(detached(rt), 1);
    });
}

#[test]
fn a_new_session_starts_where_the_launch_came_from_and_a_reattached_one_stays() {
    isolated(|rt| {
        rt.config("[shell]\nworking_dir_fallback = \"process\"\n");
        let here = rt.0.join("here");
        fs::create_dir(&here).unwrap();
        let mut window = Display::open(Launch {
            caller: Some(here.clone()),
            ..Default::default()
        });
        let view = window.until(|v| v.tabs.len() == 1);
        let (session, pane) = (view.session, view.tabs[0].focus);
        view.panes[&pane].write(b"echo at=$PWD\r");
        let marker = format!("at={}", here.display());
        window.until(|v| shows(v, pane, &marker));
        drop(window);
        rt.until(&["ls", "--json"], |_| detached(rt) == 1);

        let mut again = Display::open(Launch {
            caller: Some(rt.0.clone()),
            ..Default::default()
        });
        let view = again.until(|v| v.session == session);
        view.panes[&pane].write(b"echo still=$PWD\r");
        again.until(|v| shows(v, pane, &format!("still={}", here.display())));
    });
}
