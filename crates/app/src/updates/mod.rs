//! Updates (`[general] auto_update`, `check_for_updates`).
//!
//! The feed is GitHub's list of Termy's published releases (`feed`), fetched with the system's
//! `curl` on a thread of its own (`fetch`). A release build is offered releases, a prerelease
//! build prereleases too, only versions above its own and only releases that carry the update
//! manifest the release workflow writes, so the old app's releases never are. Drafts aren't in
//! the list until they are published.
//!
//! With `auto_update = true` Termy checks at launch (unless it checked in the last hour) and
//! every six hours. Where it can update itself (`install`: a macOS app bundle, an AppImage) it
//! downloads the newer release's package in the background, checks its size and SHA-256
//! against the manifest (and on macOS the new app's Developer ID signature, team and
//! notarization) and puts it in place of the installed one, then offers "Restart to Update":
//! in the macOS menu bar, a system notification with a Restart button and, off macOS, the
//! notice in the corner. It never restarts on its own; the next launch is the new version
//! either way. A restart detaches from the session host like quitting does, so every session
//! and its programs keep running and the new app reattaches them. Elsewhere (a .deb, a
//! tarball), and with `auto_update = "notify"`, a newer release is only announced, with a link
//! to it. `check_for_updates` asks now and shows the answer, whatever `auto_update` says
//! (installing, unless it is `"notify"`).

mod feed;
mod fetch;
mod install;
mod json;
mod sha256;
mod version;

use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use rune::{AppHandle, Tx};
use termy_engine::config::AutoUpdate;

use crate::app::Term;
use crate::platform::{Dirs, VERSION, unix_now, write_atomic};
pub use feed::Release;
use feed::{Manifest, Package};
use install::Install;
pub use version::Version;

/// How often a running Termy checks.
const EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// A launch checks unless the last check was this recent, in seconds.
const LAUNCH_GAP: u64 = 60 * 60;
/// How long "up to date" and a failed check stay on screen, in seconds.
const LAPSE: f64 = 8.0;
/// Whether an automatic check's news shows in the corner of the window too: everywhere but
/// macOS, whose menu bar carries it.
const NOTICE_UNASKED: bool = !cfg!(target_os = "macos");

/// What a check found.
#[derive(Clone, Debug, PartialEq)]
pub enum Found {
    /// A newer release to download by hand.
    Newer(Release),
    /// A newer release downloading in the background.
    Downloading(Release),
    /// A newer release in place, waiting for a restart.
    Ready(Release),
    Latest,
    Failed(String),
}

/// What the updater has done in this process: an update downloading, or one in place.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Phase {
    #[default]
    Idle,
    Downloading(Release),
    Ready(Release),
}

static PHASE: Mutex<Phase> = Mutex::new(Phase::Idle);
/// `[general] auto_update` as the windows last saw it, for the checking thread.
static MODE: AtomicU8 = AtomicU8::new(0);
/// The first window's app, reached when no window is open (macOS keeps it running hidden).
static APP: Mutex<Option<AppHandle<Term>>> = Mutex::new(None);

pub fn phase() -> Phase {
    PHASE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn set_phase(phase: Phase) {
    *PHASE.lock().unwrap_or_else(|e| e.into_inner()) = phase;
}

pub fn set_mode(mode: AutoUpdate) {
    MODE.store(mode as u8, Ordering::Relaxed);
}

fn mode() -> AutoUpdate {
    match MODE.load(Ordering::Relaxed) {
        m if m == AutoUpdate::Notify as u8 => AutoUpdate::Notify,
        m if m == AutoUpdate::Off as u8 => AutoUpdate::Off,
        _ => AutoUpdate::Install,
    }
}

/// Starts the automatic checks, once per process, on a thread that sleeps between them.
pub fn start(app: AppHandle<Term>) {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        *APP.lock().unwrap_or_else(|e| e.into_inner()) = Some(app);
        let spawned = std::thread::Builder::new()
            .name("termy-updates".into())
            .spawn(|| {
                let mut gap = LAUNCH_GAP;
                loop {
                    let mut memory = Memory::load();
                    let now = unix_now();
                    if mode() != AutoUpdate::Off && memory.due(now, gap) {
                        memory.checked = now;
                        memory.save();
                        let found = check(false, &|found| deliver(found, false));
                        deliver(found, false);
                    }
                    gap = 0;
                    std::thread::sleep(EVERY);
                }
            });
        if let Err(err) = spawned {
            eprintln!("termy: could not start update checks: {err}");
        }
    });
}

/// A window to show an automatic check's news in: the first, else any open one, else the
/// first's hidden app.
fn reach() -> Option<AppHandle<Term>> {
    let windows = crate::platform::system_notify::windows();
    windows
        .iter()
        .find(|(key, _)| key == "main")
        .or(windows.first())
        .map(|(_, handle)| handle.clone())
        .or_else(|| APP.lock().unwrap_or_else(|e| e.into_inner()).clone())
}

fn deliver(found: Found, asked: bool) {
    if let Some(handle) = reach() {
        handle.update(move |s: &mut Term, tx: &mut Tx| s.update_found(found, asked, tx));
    }
}

/// Asks the feed for a newer release and, where this install updates itself and
/// `auto_update` allows (or the person `asked`), downloads it and puts it in place, telling
/// `progress` when the download starts. One check at a time. Blocks.
fn check(asked: bool, progress: &dyn Fn(Found)) -> Found {
    static BUSY: Mutex<()> = Mutex::new(());
    let _busy = BUSY.lock().unwrap_or_else(|e| e.into_inner());
    let ready = match phase() {
        Phase::Ready(release) => Some(release),
        _ => None,
    };
    let running = Version::parse(VERSION).expect("the crate version is semver");
    let floor = ready.as_ref().map_or(running, |r| r.version.clone());
    let releases = match fetch::releases()
        .and_then(|text| feed::parse_releases(&text, std::env::consts::OS, std::env::consts::ARCH))
    {
        Ok(releases) => releases,
        Err(err) => return Found::Failed(err),
    };
    let Some(mut release) = feed::newest(&releases, &floor).cloned() else {
        return ready.map_or(Found::Latest, Found::Ready);
    };
    let install = Install::detect();
    if install.links_to_page() {
        release.download = None;
    }
    let wanted = match mode() {
        AutoUpdate::Install => true,
        AutoUpdate::Notify => false,
        AutoUpdate::Off => asked,
    };
    if !wanted {
        return Found::Newer(release);
    }
    if let Err(why) = install.replaceable() {
        if asked {
            eprintln!("termy: Termy can't update itself here: {why}");
        }
        return Found::Newer(release);
    }
    set_phase(Phase::Downloading(release.clone()));
    progress(Found::Downloading(release.clone()));
    match download_and_apply(&install, &release) {
        Ok(()) => {
            set_phase(Phase::Ready(release.clone()));
            Found::Ready(release)
        }
        Err(err) => {
            set_phase(ready.map_or(Phase::Idle, Phase::Ready));
            Found::Failed(format!("Termy {} didn't install: {err}", release.version))
        }
    }
}

/// Reads `release`'s manifest, downloads this platform's package, checks it and puts it in
/// place. Blocks.
fn download_and_apply(install: &Install, release: &Release) -> Result<(), String> {
    let version = Version::parse(&release.tag).ok_or("the release's tag isn't a version")?;
    let url = release
        .manifest
        .as_deref()
        .ok_or("the release has no manifest")?;
    if !fetch::trusted(url) {
        return Err(format!("won't read {url}: not one of Termy's releases"));
    }
    let manifest = Manifest::parse(&fetch::text(url)?)?;
    if manifest.version != version {
        return Err(format!(
            "its manifest is for {}, not {version}",
            manifest.version
        ));
    }
    let package = manifest
        .package(std::env::consts::OS, std::env::consts::ARCH)
        .ok_or("there's no package for this platform")?;
    let url = release
        .file(&package.name)
        .ok_or_else(|| format!("the release has no {}", package.name))?;
    let state = Dirs::get().ok_or("there's no home folder")?.state;
    let dest = install.download_path(package, &state);
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir).map_err(|err| format!("{}: {err}", dir.display()))?;
    }
    let result = fetch::file(url, &dest, package.size)
        .and_then(|()| verify(&dest, package))
        .and_then(|()| install.apply(&dest, &version));
    let _ = std::fs::remove_file(&dest);
    result
}

/// The downloaded file is the manifest's: its size and SHA-256.
fn verify(path: &std::path::Path, package: &Package) -> Result<(), String> {
    let size = std::fs::metadata(path)
        .map_err(|err| format!("{}: {err}", path.display()))?
        .len();
    if size != package.size {
        return Err(format!(
            "{} is {size} bytes, not {}",
            package.name, package.size
        ));
    }
    let digest = sha256::file(path).map_err(|err| format!("{}: {err}", path.display()))?;
    if digest != package.sha256 {
        return Err(format!("{}'s SHA-256 doesn't match", package.name));
    }
    Ok(())
}

/// What the update file remembers: when the last automatic check ran, the release whose
/// notice was closed, and the last release a system notification told of.
#[derive(Debug, Default, PartialEq)]
pub struct Memory {
    pub checked: u64,
    pub dismissed: Option<String>,
    pub notified: Option<String>,
}

impl Memory {
    pub fn parse(text: &str) -> Memory {
        let mut memory = Memory::default();
        for line in text.lines() {
            match line.split_once(' ') {
                Some(("checked", at)) => memory.checked = at.trim().parse().unwrap_or(0),
                Some(("dismissed", tag)) => memory.dismissed = Some(tag.trim().to_owned()),
                Some(("notified", tag)) => memory.notified = Some(tag.trim().to_owned()),
                _ => {}
            }
        }
        memory
    }

    pub fn format(&self) -> String {
        let mut text = format!("checked {}\n", self.checked);
        if let Some(tag) = &self.dismissed {
            text.push_str(&format!("dismissed {tag}\n"));
        }
        if let Some(tag) = &self.notified {
            text.push_str(&format!("notified {tag}\n"));
        }
        text
    }

    /// Whether `gap` seconds have passed since the last automatic check (or the clock went
    /// back).
    pub fn due(&self, now: u64, gap: u64) -> bool {
        now < self.checked || now - self.checked >= gap
    }

    fn load() -> Memory {
        path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map_or_else(Memory::default, |t| Memory::parse(&t))
    }

    fn save(&self) {
        if let Some(path) = path()
            && let Err(err) = write_atomic(&path, &self.format())
        {
            eprintln!("termy: could not save {}: {err}", path.display());
        }
    }
}

fn path() -> Option<std::path::PathBuf> {
    Dirs::get().map(|d| d.state.join("update"))
}

/// The update notice in the corner of the window.
#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    pub found: Found,
    /// When it appeared, for the notices that lapse.
    pub since: f64,
}

/// Tells of `found` in a system notification: a newer release (a click opens its page) or
/// one in place (with a Restart button).
fn notify(found: &Found) {
    let (release, ready) = match found {
        Found::Newer(release) => (release, false),
        Found::Ready(release) => (release, true),
        _ => return,
    };
    if rune::is_headless() {
        return;
    }
    let version = &release.version;
    let mut note = rune_notify::Notification::new(
        format!("update/{}", release.tag),
        if ready {
            format!("Termy {version} is ready")
        } else {
            format!("Termy {version} is available")
        },
    )
    .info("update", release.tag.clone());
    note = if ready {
        note.body("Restart to update. Your sessions keep running.")
            .action("restart", "Restart")
    } else {
        note.body(format!("You have {VERSION}."))
            .info("page", release.page.clone())
    };
    rune_notify::post(&note);
}

/// An update notification was clicked: its Restart button restarts into the update, a click
/// on a newer release's opens its page.
pub fn clicked(click: &rune_notify::Click) {
    let restart = click.action() == Some("restart");
    let page = click.get("page").map(str::to_owned);
    if let Some(handle) = reach() {
        handle.update(move |s: &mut Term, tx: &mut Tx| {
            if restart {
                s.restart_to_update(tx);
            } else if let Some(page) = &page {
                let _ = tx.open_url(page);
            }
        });
    }
}

/// Shows the update's state in every window's menu bar (macOS), or in the hidden first app's
/// when no window is open.
fn refresh_menus() {
    if !cfg!(target_os = "macos") {
        return;
    }
    let mut handles: Vec<_> = crate::platform::system_notify::windows()
        .into_iter()
        .map(|(_, handle)| handle)
        .collect();
    if handles.is_empty() {
        handles.extend(APP.lock().unwrap_or_else(|e| e.into_inner()).clone());
    }
    for handle in handles {
        handle.update(|s: &mut Term, _: &mut Tx| {
            if let Some(handle) = &s.handle {
                crate::menus::refresh_bar(handle, &s.config.keybindings);
            }
        });
    }
}

impl Term {
    /// The first window's first poll: automatic checks start, unless headless.
    pub fn start_updates(&mut self) {
        set_mode(self.config.general.auto_update);
        if let Some(handle) = &self.handle
            && !rune::is_headless()
        {
            start(handle.clone());
        }
    }

    /// The person asked (`check_for_updates`): checks now on a thread of its own and shows the
    /// answer in this window, whatever it is.
    pub fn check_for_updates(&mut self, tx: &mut Tx) {
        self.extras.update = None;
        let Some(handle) = self.handle.clone() else {
            return;
        };
        tx.instant();
        let spawned = std::thread::Builder::new()
            .name("termy-update-check".into())
            .spawn(move || {
                let tell = |found: Found| {
                    handle.update(move |s: &mut Term, tx: &mut Tx| s.update_found(found, true, tx));
                };
                let found = check(true, &tell);
                tell(found);
            });
        if let Err(err) = spawned {
            eprintln!("termy: could not check for updates: {err}");
        }
    }

    pub fn update_found(&mut self, found: Found, asked: bool, tx: &mut Tx) {
        tx.instant();
        if let Found::Failed(err) = &found {
            eprintln!("termy: update: {err}");
        }
        if matches!(
            found,
            Found::Downloading(_) | Found::Ready(_) | Found::Failed(_)
        ) {
            refresh_menus();
        }
        let shows = match &found {
            _ if asked => true,
            Found::Newer(release) | Found::Ready(release) => {
                let mut memory = Memory::load();
                if memory.notified.as_ref() != Some(&release.tag) {
                    notify(&found);
                    memory.notified = Some(release.tag.clone());
                    memory.save();
                }
                NOTICE_UNASKED && memory.dismissed.as_ref() != Some(&release.tag)
            }
            _ => false,
        };
        if shows {
            if matches!(found, Found::Latest | Found::Failed(_)) {
                tx.wake_after(Duration::from_secs_f64(LAPSE));
            }
            self.extras.update = Some(Notice {
                found,
                since: tx.clock(),
            });
        }
    }

    /// "Restart to Update": quits, detaching every session, and starts the update in place.
    pub fn restart_to_update(&mut self, tx: &mut Tx) {
        if !matches!(phase(), Phase::Ready(_)) {
            return;
        }
        tx.instant();
        match Install::detect().relaunch() {
            None => tx.relaunch(),
            Some(Ok(())) => tx.quit(),
            Some(Err(err)) => {
                self.extras.update = Some(Notice {
                    found: Found::Failed(err),
                    since: tx.clock(),
                });
                tx.wake_after(Duration::from_secs_f64(LAPSE));
            }
        }
    }

    /// The notice goes; a newer release's stays dismissed until a newer one comes out.
    pub fn dismiss_update(&mut self) {
        if let Some(Notice {
            found: Found::Newer(release) | Found::Ready(release),
            ..
        }) = self.extras.update.take()
        {
            let mut memory = Memory::load();
            memory.dismissed = Some(release.tag);
            memory.save();
        }
    }

    /// An "up to date" or failed notice lapses. Returns whether it went.
    pub fn update_lapsed(&mut self, now: f64) -> bool {
        let lapsed = self.extras.update.as_ref().is_some_and(|n| {
            matches!(n.found, Found::Latest | Found::Failed(_)) && now - n.since >= LAPSE
        });
        if lapsed {
            self.extras.update = None;
        }
        lapsed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_check_runs_at_launch_and_remembers_a_dismissal() {
        let memory = Memory {
            checked: 1_000_000,
            dismissed: Some("v0.2.0".into()),
            notified: Some("v0.3.0".into()),
        };
        assert_eq!(Memory::parse(&memory.format()), memory);
        assert!(!memory.due(1_000_000 + LAUNCH_GAP - 1, LAUNCH_GAP));
        assert!(memory.due(1_000_000 + LAUNCH_GAP, LAUNCH_GAP));
        assert!(
            memory.due(1_000_000, 0),
            "after the first, each wake checks"
        );
        assert!(memory.due(5, LAUNCH_GAP), "the clock went back");
        assert!(Memory::default().due(unix_now(), LAUNCH_GAP));
        assert_eq!(Memory::parse("junk\nchecked x\n"), Memory::default());
    }

    #[test]
    fn the_mode_reaches_the_checking_thread() {
        for m in [AutoUpdate::Notify, AutoUpdate::Off, AutoUpdate::Install] {
            set_mode(m);
            assert_eq!(mode(), m);
        }
    }

    #[test]
    fn a_download_must_match_its_manifest() {
        let dir = std::env::temp_dir().join(format!("termy-verify-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("pkg");
        std::fs::write(&file, b"abc").unwrap();
        let package = |size, sha256: &str| Package {
            name: "pkg".into(),
            size,
            sha256: sha256.into(),
        };
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(verify(&file, &package(3, abc)), Ok(()));
        assert!(
            verify(&file, &package(4, abc))
                .unwrap_err()
                .contains("bytes")
        );
        let other = "0000000000000000000000000000000000000000000000000000000000000000";
        assert!(
            verify(&file, &package(3, other))
                .unwrap_err()
                .contains("SHA-256")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
