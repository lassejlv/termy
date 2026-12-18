//! Fetching with the system's `curl` (no HTTP library), off the UI thread: the release list,
//! a manifest and a package, HTTPS only, from Termy's own releases only.
//!
//! `TERMY_UPDATE_FEED` points the check at another release list (a local file or server that
//! mimics GitHub's), for testing the updater end to end; its files may then come from anywhere
//! it says, over HTTP or from `file://` too. Packages are verified the same way either way.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use crate::platform::{REPO, VERSION};

/// The longest a check waits for the release list or a manifest.
const TIMEOUT: Duration = Duration::from_secs(15);
/// The largest release list or manifest read.
const MAX_TEXT: u64 = 4 << 20;

/// Where the release list comes from, and whether that is a test feed.
fn feed() -> (String, bool) {
    match std::env::var("TERMY_UPDATE_FEED") {
        Ok(url) if !url.is_empty() => (url, true),
        _ => (
            format!("https://api.github.com/repos/{REPO}/releases?per_page=30"),
            false,
        ),
    }
}

/// Whether a file at `url` may be downloaded: one of Termy's release files.
pub fn trusted(url: &str) -> bool {
    feed().1 || url.starts_with(&format!("https://github.com/{REPO}/releases/download/"))
}

fn curl(url: &str) -> Command {
    let protocols = if feed().1 {
        "=https,http,file"
    } else {
        "=https"
    };
    let mut cmd = Command::new("curl");
    cmd.args(["--silent", "--show-error", "--fail", "--location"])
        .args(["--proto", protocols, "--proto-redir", protocols])
        .args(["--connect-timeout", "15"])
        .args(["-H", "Accept: application/vnd.github+json"])
        .arg("-H")
        .arg(format!("User-Agent: Termy/{VERSION}"))
        .arg(url);
    cmd
}

fn run(mut cmd: Command) -> Result<Vec<u8>, String> {
    let out = cmd.output().map_err(|err| match err.kind() {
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
    Ok(out.stdout)
}

/// The release list. Blocks.
pub fn releases() -> Result<String, String> {
    text(&feed().0)
}

/// A small text file (the release list, a manifest), waiting at most `TIMEOUT`. Blocks.
pub fn text(url: &str) -> Result<String, String> {
    let mut cmd = curl(url);
    cmd.arg("--max-time")
        .arg(TIMEOUT.as_secs().to_string())
        .arg("--max-filesize")
        .arg(MAX_TEXT.to_string());
    String::from_utf8(run(cmd)?).map_err(|_| "the answer isn't UTF-8".into())
}

/// Downloads `url` to `dest`, at most `size` bytes; a download that stalls for a minute
/// gives up. Blocks.
pub fn file(url: &str, dest: &Path, size: u64) -> Result<(), String> {
    if !trusted(url) {
        return Err(format!("won't download {url}: not one of Termy's releases"));
    }
    let mut cmd = curl(url);
    cmd.arg("--max-filesize")
        .arg(size.to_string())
        .args(["--speed-limit", "1024", "--speed-time", "60"])
        .arg("--output")
        .arg(dest);
    run(cmd).map(drop)
}
