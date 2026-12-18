//! Update checks (`[general] auto_update`, `check_for_updates`): GitHub's list of Termy's
//! releases, fetched with the system's `curl` on a thread of its own with a time limit (no
//! HTTP library), at most once a day unless asked. A newer release shows a small notice with
//! its release notes and a download; Termy never installs anything itself. Releases are
//! tagged `vX.Y.Z`, prereleases `vX.Y.Z-beta.N`: a release build is offered releases only, a
//! prerelease build prereleases too.

mod json;

use std::cmp::Ordering;
use std::process::Command;
use std::time::Duration;

use rune::Tx;

use crate::app::Term;
use crate::platform::{Dirs, REPO, VERSION, unix_now, write_atomic};
use json::Json;

/// How often the automatic check runs, in seconds.
const DAY: u64 = 24 * 60 * 60;
/// The longest the check waits for GitHub.
const TIMEOUT: Duration = Duration::from_secs(15);
/// How long "up to date" and a failed check stay on screen, in seconds.
const LAPSE: f64 = 8.0;

/// A version as Termy tags them: `1.2.3` and an optional prerelease (`-beta.4`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    core: [u64; 3],
    pre: Vec<String>,
}

impl Version {
    /// `v1.2.3-beta.4+build`; a leading `v` and build metadata are ignored, missing parts are
    /// zero.
    pub fn parse(tag: &str) -> Option<Version> {
        let tag = tag.trim();
        let tag = tag.strip_prefix(['v', 'V']).unwrap_or(tag);
        let tag = tag.split('+').next()?;
        let (core, pre) = match tag.split_once('-') {
            Some((core, pre)) => (core, pre.split('.').map(str::to_owned).collect()),
            None => (tag, Vec::new()),
        };
        let mut parts = core.split('.');
        let mut next = || -> Option<u64> { parts.next().map_or(Some(0), |p| p.parse().ok()) };
        let core = [next()?, next()?, next()?];
        if parts.next().is_some() {
            return None;
        }
        Some(Version { core, pre })
    }

    pub fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }
}

impl Ord for Version {
    /// Semver precedence: the numbers, then a release above its prereleases, which compare
    /// part by part (numbers numerically, below words).
    fn cmp(&self, other: &Version) -> Ordering {
        self.core
            .cmp(&other.core)
            .then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => {
                    for (a, b) in self.pre.iter().zip(&other.pre) {
                        let order = match (a.parse::<u64>(), b.parse::<u64>()) {
                            (Ok(a), Ok(b)) => a.cmp(&b),
                            (Ok(_), Err(_)) => Ordering::Less,
                            (Err(_), Ok(_)) => Ordering::Greater,
                            (Err(_), Err(_)) => a.cmp(b),
                        };
                        if order != Ordering::Equal {
                            return order;
                        }
                    }
                    self.pre.len().cmp(&other.pre.len())
                }
            })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Version) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// A published release.
#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub tag: String,
    pub version: Version,
    /// Its page on GitHub, with the release notes.
    pub page: String,
    /// The download for this platform, when one of its files is.
    pub download: Option<String>,
}

/// The releases in GitHub's list (drafts left out), each with the file for `os` and `arch`.
pub fn parse_releases(text: &str, os: &str, arch: &str) -> Result<Vec<Release>, String> {
    let list = json::parse(text)?;
    if let Some(message) = list.get("message").and_then(Json::str) {
        return Err(format!("GitHub said: {message}"));
    }
    Ok(list
        .array()
        .iter()
        .filter(|r| r.get("draft").and_then(Json::bool) != Some(true))
        .filter_map(|r| {
            let tag = r.get("tag_name")?.str()?.to_owned();
            let mut version = Version::parse(&tag)?;
            if r.get("prerelease").and_then(Json::bool) == Some(true) && version.pre.is_empty() {
                version.pre.push("pre".into());
            }
            let page = r.get("html_url")?.str()?.to_owned();
            let files = r.get("assets").map_or(&[][..], Json::array);
            let download = asset(files, os, arch);
            Some(Release {
                tag,
                version,
                page,
                download,
            })
        })
        .collect())
}

/// The file among a release's `assets` for `os` on `arch`: a disk image on macOS, an
/// installer on Windows, an AppImage (else a tarball) on Linux; for this architecture or for
/// all of them, never another one's.
fn asset(assets: &[Json], os: &str, arch: &str) -> Option<String> {
    let mine: &[&str] = match arch {
        "aarch64" => &["aarch64", "arm64"],
        "x86_64" => &["x86_64", "x64", "amd64", "intel"],
        _ => &[arch],
    };
    let others = [
        "aarch64", "arm64", "x86_64", "x64", "amd64", "intel", "i686", "armv7",
    ];
    let kinds: &[&str] = match os {
        "macos" => &[".dmg"],
        "windows" => &[".exe", ".msi"],
        "linux" => &[".appimage", ".tar.gz"],
        _ => return None,
    };
    assets
        .iter()
        .filter_map(|a| {
            let name = a.get("name")?.str()?.to_ascii_lowercase();
            let url = a.get("browser_download_url")?.str()?;
            let kind = kinds.iter().position(|k| name.ends_with(k))?;
            let ours = mine.iter().any(|m| name.contains(m));
            if !ours && others.iter().any(|o| name.contains(o)) {
                return None;
            }
            if os == "linux" && kind > 0 && !name.contains("linux") {
                return None;
            }
            Some(((kind, !ours), url.to_owned()))
        })
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, url)| url)
}

/// The newest of `releases` above `current` that its channel offers: a release build gets
/// releases, a prerelease build prereleases too.
pub fn newest<'r>(releases: &'r [Release], current: &Version) -> Option<&'r Release> {
    releases
        .iter()
        .filter(|r| current.is_prerelease() || !r.version.is_prerelease())
        .filter(|r| r.version > *current)
        .max_by(|a, b| a.version.cmp(&b.version))
}

/// What a check found.
#[derive(Clone, Debug, PartialEq)]
pub enum Found {
    Newer(Release),
    Latest,
    Failed(String),
}

/// Fetches the release list with `curl`, waiting at most `TIMEOUT`. Blocks: run it off the UI
/// thread.
fn fetch() -> Result<String, String> {
    let url = format!("https://api.github.com/repos/{REPO}/releases?per_page=30");
    let out = Command::new("curl")
        .args([
            "--silent",
            "--show-error",
            "--fail",
            "--location",
            "--proto",
            "=https",
        ])
        .arg("--max-time")
        .arg(TIMEOUT.as_secs().to_string())
        .args(["-H", "Accept: application/vnd.github+json"])
        .arg("-H")
        .arg(format!("User-Agent: Termy/{VERSION}"))
        .arg(url)
        .output()
        .map_err(|err| match err.kind() {
            std::io::ErrorKind::NotFound => "curl isn't installed".to_owned(),
            _ => format!("couldn't run curl: {err}"),
        })?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let err = err.trim().trim_start_matches("curl: ");
        return Err(if err.is_empty() {
            "the request failed".into()
        } else {
            err.to_owned()
        });
    }
    String::from_utf8(out.stdout).map_err(|_| "GitHub's answer isn't UTF-8".into())
}

/// Asks GitHub; blocks.
fn check() -> Found {
    let current = Version::parse(VERSION).expect("the crate version is semver");
    let releases = match fetch()
        .and_then(|text| parse_releases(&text, std::env::consts::OS, std::env::consts::ARCH))
    {
        Ok(releases) => releases,
        Err(err) => return Found::Failed(err),
    };
    match newest(&releases, &current) {
        Some(release) => Found::Newer(release.clone()),
        None => Found::Latest,
    }
}

/// What the update file remembers: when the last automatic check ran, and the release whose
/// notice was closed.
#[derive(Debug, Default, PartialEq)]
pub struct Memory {
    pub checked: u64,
    pub dismissed: Option<String>,
}

impl Memory {
    pub fn parse(text: &str) -> Memory {
        let mut memory = Memory::default();
        for line in text.lines() {
            match line.split_once(' ') {
                Some(("checked", at)) => memory.checked = at.trim().parse().unwrap_or(0),
                Some(("dismissed", tag)) => memory.dismissed = Some(tag.trim().to_owned()),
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
        text
    }

    /// Whether a day has passed since the last automatic check (or the clock went back).
    pub fn due(&self, now: u64) -> bool {
        now < self.checked || now - self.checked >= DAY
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

impl Term {
    /// Checks for a newer release on a thread of its own. `asked`: the person asked
    /// (`check_for_updates`), so the answer shows whatever it is; otherwise (`auto_update`, at
    /// most daily) only a newer release that wasn't dismissed shows.
    pub fn check_for_updates(&mut self, asked: bool, tx: &mut Tx) {
        if !asked {
            let mut memory = Memory::load();
            if !memory.due(unix_now()) {
                return;
            }
            memory.checked = unix_now();
            memory.save();
        } else {
            self.extras.update = None;
        }
        let Some(handle) = self.handle.clone() else {
            return;
        };
        tx.instant();
        let spawned = std::thread::Builder::new()
            .name("termy-update-check".into())
            .spawn(move || {
                let found = check();
                handle.update(move |s: &mut Term, tx: &mut Tx| s.update_found(found, asked, tx));
            });
        if let Err(err) = spawned {
            eprintln!("termy: could not check for updates: {err}");
        }
    }

    fn update_found(&mut self, found: Found, asked: bool, tx: &mut Tx) {
        tx.instant();
        let shows = match &found {
            Found::Newer(release) => {
                asked || Memory::load().dismissed.as_ref() != Some(&release.tag)
            }
            Found::Latest | Found::Failed(_) => asked,
        };
        if let Found::Failed(err) = &found {
            eprintln!("termy: update check failed: {err}");
        }
        if shows {
            if !matches!(found, Found::Newer(_)) {
                tx.wake_after(Duration::from_secs_f64(LAPSE));
            }
            self.extras.update = Some(Notice {
                found,
                since: tx.clock(),
            });
        }
    }

    /// The notice goes; a newer release's stays dismissed until a newer one comes out.
    pub fn dismiss_update(&mut self) {
        if let Some(Notice {
            found: Found::Newer(release),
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
        let lapsed = self
            .extras
            .update
            .as_ref()
            .is_some_and(|n| !matches!(n.found, Found::Newer(_)) && now - n.since >= LAPSE);
        if lapsed {
            self.extras.update = None;
        }
        lapsed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn versions_order_as_semver() {
        assert!(v("v0.2.0") > v("0.1.9"));
        assert!(v("1.10.0") > v("1.9.3"));
        assert!(v("1.0.0") > v("1.0.0-beta.9"));
        assert!(v("1.0.0-beta.10") > v("1.0.0-beta.9"));
        assert!(v("1.0.0-beta") > v("1.0.0-alpha.3"));
        assert!(v("1.0.0-beta.1") > v("1.0.0-beta"));
        assert!(v("1.0.0-rc.1") > v("1.0.0-beta.2"));
        assert!(
            v("1.0.0-alpha.beta") > v("1.0.0-alpha.1"),
            "words above numbers"
        );
        assert_eq!(v("v1.2"), v("1.2.0"));
        assert_eq!(v("1.2.3+build.7"), v("1.2.3"));
        assert_eq!(Version::parse("1.2.x"), None);
        assert_eq!(Version::parse("1.2.3.4"), None);
        assert_eq!(Version::parse("nightly"), None);
        assert!(Version::parse(VERSION).is_some());
    }

    const LIST: &str = r#"[
      {"tag_name": "v0.3.0-beta.1", "prerelease": true, "draft": false,
       "html_url": "https://github.com/lassejlv/termy/releases/tag/v0.3.0-beta.1", "assets": []},
      {"tag_name": "v0.4.0", "prerelease": false, "draft": true,
       "html_url": "https://github.com/lassejlv/termy/releases/tag/v0.4.0", "assets": []},
      {"tag_name": "v0.2.0", "prerelease": false, "draft": false,
       "author": {"html_url": "https://github.com/lassejlv"},
       "html_url": "https://github.com/lassejlv/termy/releases/tag/v0.2.0",
       "assets": [
         {"name": "Termy-0.2.0-x86_64.dmg", "browser_download_url": "https://d/x86.dmg"},
         {"name": "Termy-0.2.0-arm64.dmg", "browser_download_url": "https://d/arm.dmg"},
         {"name": "termy-0.2.0-linux-x86_64.tar.gz", "browser_download_url": "https://d/x86.tgz"},
         {"name": "Termy-0.2.0-x86_64.AppImage", "browser_download_url": "https://d/x86.AppImage"},
         {"name": "termy_0.2.0_amd64.deb", "browser_download_url": "https://d/amd64.deb"},
         {"name": "Termy-Setup-0.2.0-x64.exe", "browser_download_url": "https://d/x64.exe"},
         {"name": "checksums.txt", "browser_download_url": "https://d/sums"}
       ]},
      {"tag_name": "v0.1.0", "prerelease": false, "draft": false,
       "html_url": "https://github.com/lassejlv/termy/releases/tag/v0.1.0", "assets": []}
    ]"#;

    #[test]
    fn the_list_gives_each_release_its_page_and_download() {
        let releases = parse_releases(LIST, "macos", "aarch64").unwrap();
        assert_eq!(
            releases.iter().map(|r| r.tag.as_str()).collect::<Vec<_>>(),
            ["v0.3.0-beta.1", "v0.2.0", "v0.1.0"],
            "drafts are left out"
        );
        let r = &releases[1];
        assert_eq!(
            r.page,
            "https://github.com/lassejlv/termy/releases/tag/v0.2.0"
        );
        assert_eq!(r.download.as_deref(), Some("https://d/arm.dmg"));
        let download = |os, arch| parse_releases(LIST, os, arch).unwrap()[1].download.clone();
        assert_eq!(
            download("macos", "x86_64").as_deref(),
            Some("https://d/x86.dmg")
        );
        assert_eq!(
            download("linux", "x86_64").as_deref(),
            Some("https://d/x86.AppImage")
        );
        assert_eq!(
            download("linux", "aarch64"),
            None,
            "never another architecture's"
        );
        assert_eq!(
            download("windows", "x86_64").as_deref(),
            Some("https://d/x64.exe")
        );
        assert!(
            parse_releases(
                "{\"message\": \"API rate limit exceeded\"}",
                "linux",
                "x86_64"
            )
            .is_err()
        );
        assert!(parse_releases("not json", "linux", "x86_64").is_err());
    }

    #[test]
    fn each_channel_is_offered_its_own_releases() {
        let releases = parse_releases(LIST, "linux", "x86_64").unwrap();
        let tag = |current| newest(&releases, &v(current)).map(|r| r.tag.as_str());
        assert_eq!(
            tag("0.1.0"),
            Some("v0.2.0"),
            "a release build skips the beta"
        );
        assert_eq!(tag("0.2.0"), None);
        assert_eq!(
            tag("0.2.0-beta.3"),
            Some("v0.3.0-beta.1"),
            "a beta build gets betas"
        );
        assert_eq!(tag("0.3.0"), None);
    }

    #[test]
    fn the_rewrite_is_never_offered_the_old_app() {
        let list = r#"[
          {"tag_name": "next-v0.6.4", "prerelease": true, "draft": false,
           "html_url": "https://github.com/lassejlv/termy/releases/tag/next-v0.6.4", "assets": []},
          {"tag_name": "v1.0.0-rc.13", "prerelease": false, "draft": false,
           "html_url": "https://github.com/lassejlv/termy/releases/tag/v1.0.0-rc.13", "assets": []},
          {"tag_name": "v1.0.0-rc.12", "prerelease": true, "draft": false,
           "html_url": "https://github.com/lassejlv/termy/releases/tag/v1.0.0-rc.12", "assets": []}
        ]"#;
        let releases = parse_releases(list, "macos", "aarch64").unwrap();
        assert_eq!(
            releases.iter().map(|r| r.tag.as_str()).collect::<Vec<_>>(),
            ["v1.0.0-rc.13", "v1.0.0-rc.12"],
            "Termy Next's tags aren't Termy's"
        );
        assert_eq!(newest(&releases, &v(VERSION)), None);
        assert_eq!(newest(&releases, &v("1.5.0-alpha.1")), None);
    }

    #[test]
    fn the_check_runs_at_most_daily_and_remembers_a_dismissal() {
        let memory = Memory {
            checked: 1_000_000,
            dismissed: Some("v0.2.0".into()),
        };
        assert_eq!(Memory::parse(&memory.format()), memory);
        assert!(!memory.due(1_000_000 + DAY - 1));
        assert!(memory.due(1_000_000 + DAY));
        assert!(memory.due(5), "the clock went back");
        assert!(Memory::default().due(unix_now()));
        assert_eq!(Memory::parse("junk\nchecked x\n"), Memory::default());
    }
}
