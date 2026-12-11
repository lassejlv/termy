use super::*;
use crate::backend::Backend;
use crate::layout::Axis;
use std::fs;
use std::time::{Duration, SystemTime};

fn sample() -> Term {
    let mut term = Term::with_defaults();
    term.config.general.native_tab_persistence = true;
    term.tab_mut().name = Some("work — café".into());
    term.split(Axis::Row);
    term.split(Axis::Column);
    term.set_ratio(0, 0.35);
    term.set_ratio(1, 0.75);
    term.set_focus(2);
    term.toggle_zoom();
    term.pane_mut().user_zoom = 3.0;
    term.pane_mut().zoom = 16.0;
    term.pane_mut().title = "secret title".into();
    term.pane_mut().command = vec!["secret executable".into()];
    term.pane_mut().command_line = Some("secret arguments".into());
    term.new_tab();
    term.pane_mut().backend = Backend::Pending;
    term.pane_mut().cwd = std::env::current_dir().ok();
    term
}

#[test]
fn multiple_windows_round_trip_only_the_layout() {
    let term = sample();
    let mut writer = format::Writer::default();
    writer.window(&term).unwrap();
    writer.window(&Term::with_defaults()).unwrap();
    let text = writer.finish().unwrap();
    assert!(!text.contains("secret"));
    let mut windows = format::parse(&text).unwrap();
    assert_eq!(windows.len(), 2);
    let mut restored = Term::with_defaults();
    windows.remove(0).apply(&mut restored);
    assert_eq!(restored.active, 1);
    assert_eq!(restored.tabs.len(), 2);
    let first = &restored.tabs[0];
    assert_eq!(first.name, term.tabs[0].name);
    assert_eq!(first.root, term.tabs[0].root);
    assert_eq!(first.focus, 2);
    assert!(first.zoomed());
    assert_eq!(first.focused().zoom, 3.0);
    assert_eq!(
        first.focused().metrics.style.size,
        restored.config.font.size + 3.0
    );
    assert_eq!(restored.pane().cwd, std::env::current_dir().ok());
    assert_eq!(restored.next_id, 5);
    for pane in restored.tabs.iter().flat_map(|t| &t.panes) {
        assert!(pane.command.is_empty() && pane.command_line.is_none() && pane.title.is_empty());
        assert!(matches!(pane.backend, Backend::Pending));
    }
    windows.remove(0).apply(&mut restored);
    assert_eq!(restored.tabs.len(), 1);
    assert_eq!(restored.next_id, 2);
}

const START: &str = "termy-layout 1\nwindow\t0\t1\ntab\tfalse\tname\n";
const LEAF: &str = "pane\ttrue\t0\t\n";

#[test]
fn rejects_malformed_unbounded_or_ambiguous_trees() {
    let valid = format!("{START}{LEAF}");
    for bad in [
        String::new(),
        valid.replace("layout 1", "layout 2"),
        valid.replace("window\t0", "window\t1"),
        valid.replace("true", "false"),
        valid.replace("true\t0", "true\tNaN"),
        valid.replace("true\t0", "true\t201"),
        valid.replace("pane", "command"),
        format!("{START}row\t0.5\n{LEAF}{LEAF}"),
        format!("{START}column\tNaN\n{LEAF}pane\tfalse\t0\t\n"),
        format!("{START}row\t1\n{LEAF}pane\tfalse\t0\t\n"),
        format!("{START}row\t0.5\n{LEAF}"),
        format!(
            "{START}{}{LEAF}{}",
            "row\t0.5\n".repeat(17),
            "pane\tfalse\t0\t\n".repeat(17)
        ),
        format!(
            "termy-layout 1\n{}",
            format!("window\t0\t1\ntab\tfalse\t\n{LEAF}").repeat(MAX_WINDOWS + 1)
        ),
        format!(
            "termy-layout 1\nwindow\t0\t65\n{}",
            format!("tab\tfalse\t\n{LEAF}").repeat(65)
        ),
        format!("{valid}command\trun\n"),
        "x".repeat(MAX_BYTES + 1),
    ] {
        assert!(
            format::parse(&bad).is_none(),
            "{:?}",
            bad.get(..100).unwrap_or(&bad)
        );
    }
}

#[test]
fn stale_and_remote_paths_never_become_launch_inputs() {
    for path in [
        "relative",
        "/tmp/../etc",
        "ssh://user:password@server/path",
        "file://server/tmp",
        "//server/share",
        r"\\host\share",
        r"\\?\UNC\host\share",
        "/no/such/termy-directory-d2a34526",
    ] {
        let windows = format::parse(&format!("{START}pane\ttrue\t0\t{path}\n")).unwrap();
        assert!(windows[0].tabs[0].panes[0].cwd.is_none());
    }
}

#[test]
fn no_uris_or_control_characters_in_manual_names() {
    for name in ["ssh://user:secret@host", "title\npane\ttrue\t0\t"] {
        let mut term = Term::with_defaults();
        term.tab_mut().name = Some(name.into());
        let mut writer = format::Writer::default();
        writer.window(&term).unwrap();
        let text = writer.finish().unwrap();
        assert!(!text.contains(name));
        assert!(format::parse(&text).unwrap()[0].tabs[0].name.is_none());
    }
}

fn scratch(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!("termy-restore-{label}-{}", std::process::id()))
}

#[test]
fn quit_saves_only_open_windows_and_consumes_once() {
    let dir = scratch("quit");
    let path = dir.join("layout");
    RESTORE.set(Some(Restore {
        path: path.clone(),
        others: vec![],
        output: Some(format::Writer::default()),
    }));
    let mut term = sample();
    capture(&term);
    term.closed = true;
    capture(&term);
    finish();
    let text = file::consume(&path).unwrap();
    assert_eq!(format::parse(&text).unwrap().len(), 1);
    assert!(file::consume(&path).is_none());
    assert!(!path.exists());
    fs::remove_dir(dir).unwrap();
}

#[test]
fn disabled_headless_and_explicit_launches_skip_restore() {
    let mut config = Config::default();
    assert!(begin(&config, false, &[]).is_none());
    config.general.native_tab_persistence = true;
    assert!(begin(&config, true, &[]).is_none());
    for arg in ["--new-tab", "-e", "/tmp", "termy://new"] {
        assert!(begin(&config, false, &[arg.into()]).is_none());
    }
    assert!(RESTORE.take().is_none());
}

#[test]
fn storage_replaces_whole_files_and_skips_stale_or_oversized_data() {
    let dir = scratch("state");
    let path = dir.join("layout");
    file::write(&path, "old").unwrap();
    file::write(&path, "new").unwrap();
    assert_eq!(file::consume(&path).as_deref(), Some("new"));
    file::write(&path, "expired").unwrap();
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(31 * 86400))
        .unwrap();
    assert!(file::consume(&path).is_none());
    file::write(&path, &"x".repeat(MAX_BYTES + 1)).unwrap();
    assert!(file::consume(&path).is_none());
    fs::remove_dir(dir).unwrap();
}

#[cfg(unix)]
#[test]
fn private_storage_does_not_follow_links_or_trust_public_files() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = scratch("links");
    let path = dir.join("layout");
    file::write(&path, "original").unwrap();
    assert_eq!(
        fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(file::consume(&path).is_none());
    let link = dir.join("link");
    symlink(&path, &link).unwrap();
    assert!(file::consume(&link).is_none());
    file::write(&link, "replacement").unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "original");
    assert_eq!(file::consume(&link).as_deref(), Some("replacement"));
    fs::remove_file(path).unwrap();
    fs::remove_dir(dir).unwrap();
}
