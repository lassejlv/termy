//! Where this copy of Termy is installed, and putting a verified update there.
//!
//! - A macOS app bundle is replaced whole by the release's zip of the app, once the new app
//!   passes `codesign` against Termy's Developer ID requirement (team V62Z6SMR4K, bundle id
//!   `com.lassevestergaard.termy`), Gatekeeper accepts it as notarized and its version is the
//!   release's. The old bundle is renamed aside and the new one renamed in, so a running Termy
//!   (and the session host, started from the same executable) keeps the files it has open.
//! - A Linux AppImage (`$APPIMAGE`) is replaced by the release's AppImage, renamed over it.
//! - Anything else (.deb, a tarball's `install.sh`, Windows, a build from source) belongs to a
//!   package manager or to the person: the notice links to the download instead.
//!
//! The new version starts at the next launch; "Restart to update" relaunches now. Quitting
//! detaches from the session host, so sessions keep running and the new app reattaches them.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::feed::Package;
use super::version::Version;

/// The code requirement a new Termy.app must satisfy: Apple's Developer ID chain, issued to
/// Termy's team, for Termy's bundle id.
const REQUIREMENT: &str = concat!(
    "=anchor apple generic",
    " and identifier \"com.lassevestergaard.termy\"",
    " and certificate 1[field.1.2.840.113635.100.6.2.6] exists",
    " and certificate leaf[field.1.2.840.113635.100.6.1.13] exists",
    " and certificate leaf[subject.OU] = \"V62Z6SMR4K\"",
);
/// The folder a bundle update is unpacked in, beside the bundle (the same volume, so the swap
/// is two renames).
const STAGING: &str = ".termy-update";

/// How this copy of Termy was installed.
#[derive(Clone, Debug, PartialEq)]
pub enum Install {
    /// A macOS app bundle, by its path.
    Bundle(PathBuf),
    /// A Linux AppImage, by its path.
    AppImage(PathBuf),
    /// In the system's folders, by a package manager (the .deb).
    System,
    /// Anywhere else: a tarball's `install.sh`, Windows, a build from source.
    Other,
}

impl Install {
    /// This process's install.
    pub fn detect() -> Install {
        let exe = std::env::current_exe().ok();
        Install::classify(std::env::consts::OS, exe.as_deref(), |name| {
            std::env::var(name).ok().filter(|v| !v.is_empty())
        })
    }

    /// The install of executable `exe` on `os`, given the environment.
    pub fn classify(os: &str, exe: Option<&Path>, var: impl Fn(&str) -> Option<String>) -> Install {
        let Some(exe) = exe else {
            return Install::Other;
        };
        match os {
            "macos" => {
                let bundle = exe.parent().and_then(Path::parent).and_then(Path::parent);
                let inside = exe.parent().is_some_and(|d| d.ends_with("Contents/MacOS"));
                match bundle {
                    Some(app) if inside && app.extension().is_some_and(|e| e == "app") => {
                        Install::Bundle(app.to_path_buf())
                    }
                    _ => Install::Other,
                }
            }
            "linux" => {
                let image = var("APPIMAGE").map(PathBuf::from);
                let mounted = var("APPDIR").is_some_and(|dir| exe.starts_with(dir));
                match image {
                    Some(image) if mounted && image.is_absolute() => Install::AppImage(image),
                    _ if exe.starts_with("/usr") => Install::System,
                    _ => Install::Other,
                }
            }
            _ => Install::Other,
        }
    }

    /// Whether Termy can update this install itself; the reason when it can't.
    pub fn replaceable(&self) -> Result<(), String> {
        let path = match self {
            Install::Bundle(path) | Install::AppImage(path) => path,
            Install::System => return Err("installed by the system's package manager".into()),
            Install::Other => return Err("not installed from a release package".into()),
        };
        let dir = path.parent().ok_or("no folder")?;
        let probe = dir.join(format!(".termy-update-probe-{}", std::process::id()));
        std::fs::write(&probe, b"")
            .map_err(|err| format!("can't write to {}: {err}", dir.display()))?;
        let _ = std::fs::remove_file(&probe);
        Ok(())
    }

    /// Whether a newer release's Download opens its page, where the person picks the package
    /// they installed from (a .deb, a tarball), rather than the AppImage.
    pub fn links_to_page(&self) -> bool {
        matches!(self, Install::System) || (*self == Install::Other && cfg!(target_os = "linux"))
    }

    /// Where `package` is downloaded to before it goes in place: beside an AppImage (the
    /// same file system, so it is renamed over it), else in `state`.
    pub fn download_path(&self, package: &Package, state: &Path) -> PathBuf {
        match self {
            Install::AppImage(image) => {
                let name = image.file_name().map(|n| n.to_string_lossy().into_owned());
                let dir = image.parent().unwrap_or(Path::new("/"));
                dir.join(format!(".{}.download", name.unwrap_or_default()))
            }
            _ => state.join("updates").join(&package.name),
        }
    }

    /// Puts `downloaded`, already checked against its manifest, in place of this install,
    /// once it passes this platform's checks for `version`. Blocks.
    pub fn apply(&self, downloaded: &Path, version: &Version) -> Result<(), String> {
        match self {
            Install::Bundle(app) => replace_bundle(app, downloaded, version),
            Install::AppImage(image) => replace_appimage(image, downloaded),
            Install::System | Install::Other => {
                Err("this install can't be updated in place".into())
            }
        }
    }

    /// Starts the installed (new) Termy once this process exits, for an install Rune's
    /// relaunch would get wrong: an AppImage, whose executable is in a mount that goes away
    /// with this process. `None`: `Tx::relaunch` does it. The new process waits for this one
    /// to exit before it claims the single instance, as Rune's relaunch has it
    /// (`RUNE_RELAUNCH_AFTER`).
    pub fn relaunch(&self) -> Option<Result<(), String>> {
        let Install::AppImage(image) = self else {
            return None;
        };
        let mut cmd = Command::new(image);
        for var in ["APPDIR", "APPIMAGE", "ARGV0", "OWD"] {
            cmd.env_remove(var);
        }
        cmd.env("RUNE_RELAUNCH_AFTER", std::process::id().to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(home) = std::env::var_os("HOME") {
            cmd.current_dir(home);
        }
        Some(
            cmd.spawn()
                .map(drop)
                .map_err(|err| format!("couldn't start {}: {err}", image.display())),
        )
    }
}

/// Runs `program` with `args`; its error output when it fails.
fn run(program: &str, args: &[&std::ffi::OsStr]) -> Result<String, String> {
    let out = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|err| format!("couldn't run {program}: {err}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(format!("{program}: {}", err.trim()))
    }
}

/// Unpacks the app from `zip` beside `app`, checks it and swaps it in.
fn replace_bundle(app: &Path, zip: &Path, version: &Version) -> Result<(), String> {
    let dir = app.parent().ok_or("the app has no folder")?;
    let staging = dir.join(STAGING);
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir(&staging).map_err(|err| format!("{}: {err}", staging.display()))?;
    let result = unpack_and_swap(app, zip, &staging, version);
    let _ = std::fs::remove_dir_all(&staging);
    result
}

fn unpack_and_swap(
    app: &Path,
    zip: &Path,
    staging: &Path,
    version: &Version,
) -> Result<(), String> {
    run(
        "/usr/bin/ditto",
        &[
            "-x".as_ref(),
            "-k".as_ref(),
            zip.as_os_str(),
            staging.as_os_str(),
        ],
    )?;
    let new = staging.join("Termy.app");
    if !new.join("Contents/Info.plist").is_file() {
        return Err("the update has no Termy.app".into());
    }
    check_bundle(&new, version)?;
    let aside = staging.join("Previous.app");
    std::fs::rename(app, &aside).map_err(|err| format!("couldn't move the old app: {err}"))?;
    if let Err(err) = std::fs::rename(&new, app) {
        let _ = std::fs::rename(&aside, app);
        return Err(format!("couldn't move the new app in: {err}"));
    }
    Ok(())
}

/// The new app is signed by Termy's Developer ID (the whole bundle, strictly), notarized, and
/// the release's version.
fn check_bundle(app: &Path, version: &Version) -> Result<(), String> {
    let path = app.as_os_str();
    run(
        "/usr/bin/codesign",
        &[
            "--verify".as_ref(),
            "--deep".as_ref(),
            "--strict".as_ref(),
            "--test-requirement".as_ref(),
            REQUIREMENT.as_ref(),
            path,
        ],
    )
    .map_err(|err| format!("the update isn't signed by Termy: {err}"))?;
    run(
        "/usr/sbin/spctl",
        &[
            "--assess".as_ref(),
            "--type".as_ref(),
            "execute".as_ref(),
            path,
        ],
    )
    .map_err(|err| format!("Gatekeeper rejects the update: {err}"))?;
    let plist = app.join("Contents/Info.plist");
    let found = run(
        "/usr/bin/plutil",
        &[
            "-extract".as_ref(),
            "CFBundleShortVersionString".as_ref(),
            "raw".as_ref(),
            "-o".as_ref(),
            "-".as_ref(),
            plist.as_os_str(),
        ],
    )?;
    if Version::parse(&found).as_ref() != Some(version) {
        return Err(format!("the update is version {found}, not {version}"));
    }
    Ok(())
}

/// An AppImage (type 2): an ELF executable with `AI\x02` in its header's padding.
fn is_appimage(path: &Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 11];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut head))
        .is_ok_and(|()| head[..4] == *b"\x7fELF" && head[8..11] == *b"AI\x02")
}

fn replace_appimage(image: &Path, downloaded: &Path) -> Result<(), String> {
    if !is_appimage(downloaded) {
        return Err("the update isn't an AppImage".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(downloaded, std::fs::Permissions::from_mode(0o755))
            .map_err(|err| format!("{}: {err}", downloaded.display()))?;
    }
    std::fs::rename(downloaded, image).map_err(|err| format!("{}: {err}", image.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn classify(os: &str, exe: &str, vars: &[(&str, &str)]) -> Install {
        Install::classify(os, Some(Path::new(exe)), |name| {
            vars.iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| (*v).to_owned())
        })
    }

    #[test]
    fn each_package_is_told_apart() {
        assert_eq!(
            classify("macos", "/Applications/Termy.app/Contents/MacOS/termy", &[]),
            Install::Bundle("/Applications/Termy.app".into())
        );
        assert_eq!(
            classify("macos", "/Users/a/src/termy/target/debug/termy", &[]),
            Install::Other
        );
        let image = [
            ("APPIMAGE", "/home/a/Apps/Termy.AppImage"),
            ("APPDIR", "/tmp/.mount_TermyAb12"),
        ];
        assert_eq!(
            classify("linux", "/tmp/.mount_TermyAb12/usr/bin/termy", &image),
            Install::AppImage("/home/a/Apps/Termy.AppImage".into())
        );
        assert_eq!(
            classify("linux", "/home/a/.local/bin/termy", &image),
            Install::Other,
            "an inherited $APPIMAGE from a terminal inside an AppImage isn't this install"
        );
        assert_eq!(classify("linux", "/usr/bin/termy", &[]), Install::System);
        assert_eq!(
            classify("linux", "/home/a/.local/bin/termy", &[]),
            Install::Other
        );
        assert_eq!(
            classify("windows", "C:\\Termy\\termy.exe", &[]),
            Install::Other
        );
        assert_eq!(Install::classify("linux", None, |_| None), Install::Other);
    }

    #[test]
    fn only_bundles_and_appimages_replace_themselves() {
        assert!(Install::System.replaceable().is_err());
        assert!(Install::Other.replaceable().is_err());
        let dir = std::env::temp_dir().join(format!("termy-install-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let image = Install::AppImage(dir.join("Termy.AppImage"));
        assert_eq!(image.replaceable(), Ok(()));
        assert_eq!(
            Install::AppImage("/proc/Termy.AppImage".into())
                .replaceable()
                .map_err(|e| e.starts_with("can't write")),
            Err(true)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_appimage_update_is_checked_and_renamed_over_the_old_one() {
        let dir = std::env::temp_dir().join(format!("termy-appimage-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let image = dir.join("Termy.AppImage");
        std::fs::write(&image, b"old").unwrap();
        let install = Install::AppImage(image.clone());
        let package = Package {
            name: "Termy-9.0.0-x86_64.AppImage".into(),
            size: 16,
            sha256: String::new(),
        };
        let downloaded = install.download_path(&package, Path::new("/nowhere"));
        assert_eq!(downloaded, dir.join(".Termy.AppImage.download"));
        let v = Version::parse("9.0.0").unwrap();

        std::fs::write(&downloaded, b"#!/bin/sh\necho not an AppImage\n").unwrap();
        assert!(install.apply(&downloaded, &v).is_err());
        assert_eq!(std::fs::read(&image).unwrap(), b"old");

        let mut elf = b"\x7fELF\x02\x01\x01\x00AI\x02".to_vec();
        elf.resize(64, 0);
        std::fs::write(&downloaded, &elf).unwrap();
        install.apply(&downloaded, &v).unwrap();
        assert_eq!(std::fs::read(&image).unwrap(), elf);
        assert!(!downloaded.exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&image).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o755);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_requirement_names_termys_team_and_bundle_id() {
        assert!(REQUIREMENT.starts_with("=anchor apple generic"));
        assert!(REQUIREMENT.contains("certificate leaf[subject.OU] = \"V62Z6SMR4K\""));
        assert!(REQUIREMENT.contains(&format!("identifier \"{}\"", crate::platform::APP_ID)));
    }
}
