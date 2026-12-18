use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::*;

/// A fresh directory under the system temp dir.
fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("termy-watch-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn changes(path: &Path) -> (Watch, mpsc::Receiver<()>) {
    let (tx, rx) = mpsc::channel();
    let watch = watch(path, move || {
        let _ = tx.send(());
    })
    .expect("watches");
    (watch, rx)
}

/// Waits for one report, then for the channel to stay quiet: a burst reports once.
fn reported_once(rx: &mpsc::Receiver<()>) -> bool {
    if rx.recv_timeout(Duration::from_secs(5)).is_err() {
        return false;
    }
    rx.recv_timeout(SETTLE * 4).is_err()
}

#[test]
fn writes_renames_creation_and_removal_are_reported() {
    let dir = temp_dir("events");
    let path = dir.join("config.toml");
    let (_watch, rx) = changes(&path);
    std::fs::write(&path, "a = 1").unwrap();
    assert!(reported_once(&rx), "creation");
    std::fs::write(&path, "a = 2").unwrap();
    assert!(reported_once(&rx), "a write");
    let tmp = dir.join("config.toml.tmp");
    std::fs::write(&tmp, "a = 3").unwrap();
    std::fs::rename(&tmp, &path).unwrap();
    assert!(
        reported_once(&rx),
        "a rename over the file, as editors save"
    );
    std::fs::write(&path, "a = 4").unwrap();
    assert!(reported_once(&rx), "a write to the renamed-in file");
    std::fs::remove_file(&path).unwrap();
    assert!(reported_once(&rx), "removal");
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(target_os = "linux")]
#[test]
fn other_files_in_the_directory_are_not_reported() {
    let dir = temp_dir("others");
    let path = dir.join("config.toml");
    let (_watch, rx) = changes(&path);
    std::fs::write(dir.join("notes.txt"), "x").unwrap();
    assert!(rx.recv_timeout(SETTLE * 4).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dropping_the_watch_stops_it_at_once() {
    let dir = temp_dir("drop");
    let (watch, rx) = changes(&dir.join("config.toml"));
    let start = Instant::now();
    drop(watch);
    assert!(start.elapsed() < Duration::from_secs(1));
    std::fs::write(dir.join("config.toml"), "a = 1").unwrap();
    assert!(
        rx.recv_timeout(SETTLE * 4).is_err(),
        "no report after the drop"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_missing_directory_is_an_error() {
    let missing = std::env::temp_dir().join("termy-watch-missing-dir/none/config.toml");
    assert!(watch(&missing, || {}).is_err());
    assert!(
        watch(Path::new("config.toml"), || {}).is_err(),
        "no directory"
    );
}

/// Inotify watches on inodes other than `dir`, read from the fdinfo of the inotify instance
/// that watches `dir` (other tests run their own watchers in this process).
#[cfg(target_os = "linux")]
fn file_watches(dir: &Path) -> usize {
    use std::os::unix::fs::MetadataExt;
    let dir_ino = format!("ino:{:x} ", std::fs::metadata(dir).unwrap().ino());
    for entry in std::fs::read_dir("/proc/self/fdinfo").unwrap() {
        let Ok(info) = std::fs::read_to_string(entry.unwrap().path()) else {
            continue;
        };
        let watches: Vec<&str> = info
            .lines()
            .filter(|l| l.starts_with("inotify wd:"))
            .collect();
        if watches.iter().any(|l| l.contains(&dir_ino)) {
            return watches.iter().filter(|l| !l.contains(&dir_ino)).count();
        }
    }
    panic!("no inotify instance watches {}", dir.display());
}

#[cfg(target_os = "linux")]
#[test]
fn rename_saves_keep_one_file_watch() {
    let dir = temp_dir("rewatch");
    let path = dir.join("config.toml");
    std::fs::write(&path, "a = 0").unwrap();
    let (_watch, rx) = changes(&path);
    assert_eq!(file_watches(&dir), 1);
    for i in 1..=100 {
        // An editor that keeps a backup: the old inode lives on under another name.
        let tmp = dir.join("config.toml.tmp");
        std::fs::write(&tmp, format!("a = {i}")).unwrap();
        std::fs::rename(&path, dir.join(format!("config.toml.{i}~"))).unwrap();
        std::fs::rename(&tmp, &path).unwrap();
        assert!(
            rx.recv_timeout(Duration::from_secs(5)).is_ok(),
            "save {i} reported"
        );
    }
    assert_eq!(file_watches(&dir), 1);
    let _ = std::fs::remove_dir_all(&dir);
}
