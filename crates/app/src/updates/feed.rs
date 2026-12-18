//! The update feed: GitHub's list of Termy's published releases, and the manifest each of the
//! rewrite's releases carries (`termy-update.json`, written by the release workflow) naming the
//! package to install on each platform with its size and SHA-256.
//!
//! Channels: a release build is offered releases, a prerelease build prereleases too, and only
//! versions above its own. A release without a manifest isn't offered at all, so the old app's
//! releases (1.0.0-rc.13 and before) never are, whatever their version. Drafts never reach the
//! list: GitHub leaves them out for anyone not signed in, and they are dropped here too.

use super::json::{self, Json};
use super::version::Version;

/// The manifest's file name among a release's files.
pub const MANIFEST: &str = "termy-update.json";
/// The largest package a manifest may name.
const MAX_PACKAGE: u64 = 1 << 30;

/// A published release.
#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub tag: String,
    pub version: Version,
    /// Its page on GitHub, with the release notes.
    pub page: String,
    /// The download for this platform, when one of its files is.
    pub download: Option<String>,
    /// Where its update manifest is; only the rewrite's releases have one.
    pub manifest: Option<String>,
    /// Its files: name and download address.
    pub files: Vec<(String, String)>,
}

impl Release {
    /// The address of its file `name`.
    pub fn file(&self, name: &str) -> Option<&str> {
        self.files
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, url)| url.as_str())
    }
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
            let assets = r.get("assets").map_or(&[][..], Json::array);
            let download = asset(assets, os, arch);
            let files: Vec<(String, String)> = assets
                .iter()
                .filter_map(|a| {
                    let name = a.get("name")?.str()?;
                    let url = a.get("browser_download_url")?.str()?;
                    Some((name.to_owned(), url.to_owned()))
                })
                .collect();
            let manifest = files
                .iter()
                .find(|(name, _)| name == MANIFEST)
                .map(|(_, url)| url.clone());
            Some(Release {
                tag,
                version,
                page,
                download,
                manifest,
                files,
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
/// releases, a prerelease build prereleases too; only releases with a manifest.
pub fn newest<'r>(releases: &'r [Release], current: &Version) -> Option<&'r Release> {
    releases
        .iter()
        .filter(|r| r.manifest.is_some())
        .filter(|r| current.is_prerelease() || !r.version.is_prerelease())
        .filter(|r| r.version > *current)
        .max_by(|a, b| a.version.cmp(&b.version))
}

/// What a release's manifest says.
#[derive(Clone, Debug, PartialEq)]
pub struct Manifest {
    pub version: Version,
    /// The package for each platform, by `<os>-<arch>` (`macos-aarch64`, `linux-x86_64`).
    pub packages: Vec<(String, Package)>,
}

/// One file to download and install.
#[derive(Clone, Debug, PartialEq)]
pub struct Package {
    /// Its name among the release's files.
    pub name: String,
    pub size: u64,
    /// 64 lowercase hex digits.
    pub sha256: String,
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Manifest, String> {
        let doc = json::parse(text)?;
        if doc.get("schema").and_then(Json::number) != Some(1.0) {
            return Err("the update manifest's schema isn't 1".into());
        }
        let version = doc
            .get("version")
            .and_then(Json::str)
            .and_then(Version::parse)
            .ok_or("the update manifest has no version")?;
        let Some(Json::Object(entries)) = doc.get("packages") else {
            return Err("the update manifest has no packages".into());
        };
        let mut packages = Vec::new();
        for (target, p) in entries {
            let name = p.get("name").and_then(Json::str).unwrap_or_default();
            let size = p.get("size").and_then(Json::number).unwrap_or(0.0);
            let sha256 = p.get("sha256").and_then(Json::str).unwrap_or_default();
            let plain = !name.is_empty()
                && !name.starts_with('.')
                && !name.contains(['/', '\\'])
                && !name.chars().any(char::is_control);
            let digest = sha256.len() == 64
                && sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
            if !plain || !digest || size < 1.0 || size > MAX_PACKAGE as f64 || size.fract() != 0.0 {
                return Err(format!(
                    "the update manifest's {target} package is malformed"
                ));
            }
            packages.push((
                target.clone(),
                Package {
                    name: name.to_owned(),
                    size: size as u64,
                    sha256: sha256.to_owned(),
                },
            ));
        }
        Ok(Manifest { version, packages })
    }

    /// The package for `os` on `arch`.
    pub fn package(&self, os: &str, arch: &str) -> Option<&Package> {
        let target = format!("{os}-{arch}");
        self.packages
            .iter()
            .find(|(t, _)| *t == target)
            .map(|(_, p)| p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::VERSION;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    const LIST: &str = r#"[
      {"tag_name": "v0.3.0-beta.1", "prerelease": true, "draft": false,
       "html_url": "https://github.com/lassejlv/termy/releases/tag/v0.3.0-beta.1",
       "assets": [{"name": "termy-update.json", "browser_download_url": "https://d/b1.json"}]},
      {"tag_name": "v0.4.0", "prerelease": false, "draft": true,
       "html_url": "https://github.com/lassejlv/termy/releases/tag/v0.4.0",
       "assets": [{"name": "termy-update.json", "browser_download_url": "https://d/040.json"}]},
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
         {"name": "checksums.txt", "browser_download_url": "https://d/sums"},
         {"name": "termy-update.json", "browser_download_url": "https://d/020.json"}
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
        assert_eq!(r.manifest.as_deref(), Some("https://d/020.json"));
        assert_eq!(r.file("termy_0.2.0_amd64.deb"), Some("https://d/amd64.deb"));
        assert_eq!(releases[2].manifest, None);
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
        assert_eq!(tag("0.0.1-alpha.1"), Some("v0.3.0-beta.1"));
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
        assert_eq!(
            newest(&releases, &v("0.9.0")),
            None,
            "not even a build below it: the old app's releases have no manifest"
        );
    }

    /// A release as GitHub lists it: `rewrite` ones carry a manifest.
    fn entry(tag: &str, prerelease: bool, draft: bool, rewrite: bool) -> String {
        let assets = if rewrite {
            format!(
                r#"[{{"name": "termy-update.json", "browser_download_url": "https://github.com/lassejlv/termy/releases/download/{tag}/termy-update.json"}}]"#
            )
        } else {
            "[]".to_owned()
        };
        format!(
            r#"{{"tag_name": "{tag}", "prerelease": {prerelease}, "draft": {draft}, "html_url": "https://github.com/lassejlv/termy/releases/tag/{tag}", "assets": {assets}}}"#
        )
    }

    #[test]
    fn a_prerelease_climbs_its_channel_into_stable_and_never_back_to_the_old_app() {
        let offered = |current: &str, list: &[String]| {
            let text = format!("[{}]", list.join(","));
            let releases = parse_releases(&text, "macos", "aarch64").unwrap();
            newest(&releases, &v(current)).map(|r| r.tag.clone())
        };
        let old = [
            entry("v1.0.0-rc.13", false, false, false),
            entry("v1.0.0-rc.12", true, false, false),
        ];
        let alpha1 = entry("v1.5.0-alpha.1", true, false, true);
        let alpha2 = entry("v1.5.0-alpha.2", true, false, true);
        let stable = entry("v1.5.0", false, false, true);
        let feed = |extra: &[&String]| {
            let mut list: Vec<String> = extra.iter().map(|s| (*s).clone()).collect();
            list.extend(old.iter().cloned());
            list
        };

        assert_eq!(offered("1.5.0-alpha.1", &feed(&[&alpha1])), None);
        assert_eq!(
            offered("1.5.0-alpha.1", &feed(&[&alpha2, &alpha1])).as_deref(),
            Some("v1.5.0-alpha.2")
        );
        assert_eq!(
            offered("1.5.0-alpha.2", &feed(&[&stable, &alpha2, &alpha1])).as_deref(),
            Some("v1.5.0")
        );
        assert_eq!(
            offered("1.5.0-alpha.1", &feed(&[&stable, &alpha2, &alpha1])).as_deref(),
            Some("v1.5.0"),
            "straight to the newest"
        );
        assert_eq!(offered("1.5.0", &feed(&[&stable, &alpha2, &alpha1])), None);

        let draft = entry("v1.5.0-alpha.3", true, true, true);
        assert_eq!(
            offered("1.5.0-alpha.2", &feed(&[&draft, &alpha2])),
            None,
            "a draft isn't offered until it is published"
        );
        let beta = entry("v1.6.0-beta.1", true, false, true);
        assert_eq!(
            offered("1.5.0", &feed(&[&beta, &stable])),
            None,
            "a stable build stays on stable"
        );
        assert_eq!(
            offered("1.5.0-alpha.2", &feed(&[&beta, &stable])).as_deref(),
            Some("v1.6.0-beta.1")
        );
        for current in ["1.5.0-alpha.1", "1.5.0-alpha.2", "1.5.0", VERSION] {
            assert_eq!(offered(current, &feed(&[])), None, "{current}");
        }
    }

    const MANIFEST_TEXT: &str = r#"{
      "schema": 1,
      "version": "1.5.0-alpha.2",
      "packages": {
        "macos-aarch64": {"name": "Termy-1.5.0-alpha.2-macos-arm64.zip", "size": 1234,
          "sha256": "55e002e19cf43e563c79f37fef431e28c55b47dc6545736c99009cfd200be024"},
        "linux-x86_64": {"name": "Termy-1.5.0-alpha.2-x86_64.AppImage", "size": 99,
          "sha256": "3894cbfdfde5dd9eb81287bf55e258b1a6c510f63c90458b059f09b5d3ea6a7d"}
      }
    }"#;

    #[test]
    fn the_manifest_names_each_platforms_package() {
        let m = Manifest::parse(MANIFEST_TEXT).unwrap();
        assert_eq!(m.version, v("1.5.0-alpha.2"));
        let mac = m.package("macos", "aarch64").unwrap();
        assert_eq!(mac.name, "Termy-1.5.0-alpha.2-macos-arm64.zip");
        assert_eq!(mac.size, 1234);
        assert_eq!(m.package("linux", "x86_64").unwrap().size, 99);
        assert_eq!(m.package("linux", "aarch64"), None);
    }

    #[test]
    fn a_malformed_manifest_is_refused() {
        let bad = |from: &str, to: &str| Manifest::parse(&MANIFEST_TEXT.replacen(from, to, 1));
        assert!(bad("\"schema\": 1", "\"schema\": 2").is_err());
        assert!(bad("1.5.0-alpha.2\"", "soon\"").is_err());
        assert!(bad("Termy-1.5.0-alpha.2-macos", "../Termy").is_err());
        assert!(bad("Termy-1.5.0-alpha.2-macos", ".Termy").is_err());
        assert!(bad("\"size\": 1234", "\"size\": 0").is_err());
        assert!(bad("\"size\": 1234", "\"size\": 1.5").is_err());
        assert!(bad("55e002e1", "55E002E1").is_err());
        assert!(bad("55e002e1", "55e002e").is_err());
        assert!(Manifest::parse("[]").is_err());
    }
}
