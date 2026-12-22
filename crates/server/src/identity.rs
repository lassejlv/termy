//! which termy a process runs, so a client can tell when its host is another one
//!
//! updating termy leaves the running host alone, sessions and all, so a host can keep an
//! older engine long after the app was replaced

use std::sync::OnceLock;
use std::time::UNIX_EPOCH;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// this executable's size and modification time, read on first use
///
/// [`crate::dispatch`] reads it as the process starts, so an update written over the
/// executable later still tells a running host apart
pub fn build() -> Option<&'static str> {
    static BUILD: OnceLock<Option<String>> = OnceLock::new();
    BUILD
        .get_or_init(|| {
            let meta = std::env::current_exe().ok()?.metadata().ok()?;
            let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
            Some(format!("{:x}-{:x}", meta.len(), modified.as_nanos()))
        })
        .as_deref()
}

/// how a host differs from this process
#[derive(Debug, PartialEq, Eq)]
pub enum Mismatch {
    /// the host predates version reports, so it is older than this process
    Older,
    /// the host runs another release
    Version(String),
    /// the same release from another executable (reinstalled or rebuilt)
    Build,
}

impl Mismatch {
    /// what to tell the person, with the host's pid
    pub fn message(&self, pid: &str) -> String {
        let runs = match self {
            Mismatch::Older => "an older Termy".to_owned(),
            Mismatch::Version(version) => format!("Termy {version}, not {VERSION}"),
            Mismatch::Build => format!("another build of Termy {VERSION}"),
        };
        format!(
            "Session host (pid {pid}) runs {runs}. Save your work, then run \
             termy server stop --yes and reopen Termy."
        )
    }
}

/**
 * compare a running host's status json with this process
 *
 * @param status the host's `server status --json` reply
 * @param version this process's version
 * @param build this process's [`build`]
 *
 * @returns how the host differs, none when it runs this termy or no host runs
 */
pub fn compare(status: &str, version: &str, build: Option<&str>) -> Option<Mismatch> {
    if field(status, "running") != Some("true") {
        return None;
    }
    let Some(theirs) = field(status, "version") else {
        return Some(Mismatch::Older);
    };
    if theirs != version {
        return Some(Mismatch::Version(theirs.to_owned()));
    }
    match (field(status, "build"), build) {
        (Some(theirs), Some(ours)) if theirs != ours => Some(Mismatch::Build),
        _ => None,
    }
}

/**
 * read a scalar field from the status json
 *
 * the host writes every value it reports without escapes, so the first match is the field
 *
 * @param json status reply
 * @param name field name
 *
 * @returns the value without quotes, none when missing or null
 */
pub fn field<'a>(json: &'a str, name: &str) -> Option<&'a str> {
    let key = format!("\"{name}\":");
    let rest = &json[json.find(&key)? + key.len()..];
    let value = match rest.strip_prefix('"') {
        Some(quoted) => &quoted[..quoted.find('"')?],
        None => &rest[..rest.find([',', '}']).unwrap_or(rest.len())],
    };
    (value != "null").then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOST: &str = r#"{"schema_version":1,"ok":true,"result":{"running":true,"pid":7021,"snapshot_version":2,"version":"1.5.0","build":"a-b","mode":"auto"}}"#;

    #[test]
    fn a_host_like_this_process_matches() {
        assert_eq!(compare(HOST, "1.5.0", Some("a-b")), None);
        assert_eq!(compare(HOST, "1.5.0", None), None);
    }

    #[test]
    fn another_release_or_build_is_a_mismatch() {
        assert_eq!(
            compare(HOST, "1.6.0", Some("a-b")),
            Some(Mismatch::Version("1.5.0".into()))
        );
        assert_eq!(compare(HOST, "1.5.0", Some("c-d")), Some(Mismatch::Build));
    }

    #[test]
    fn a_host_without_a_version_is_older() {
        let old = r#"{"schema_version":1,"ok":true,"result":{"running":true,"pid":7021,"snapshot_version":2,"mode":"auto"}}"#;
        assert_eq!(compare(old, "1.5.0", Some("a-b")), Some(Mismatch::Older));
    }

    #[test]
    fn no_host_is_no_mismatch() {
        let cold = r#"{"running":false,"pid":null,"snapshot_version":null,"version":null}"#;
        assert_eq!(compare(cold, "1.5.0", None), None);
    }

    #[test]
    fn fields_skip_longer_names_and_nulls() {
        assert_eq!(field(HOST, "version"), Some("1.5.0"));
        assert_eq!(field(HOST, "pid"), Some("7021"));
        assert_eq!(field(r#"{"build":null}"#, "build"), None);
    }

    #[test]
    fn the_message_names_the_pid_and_the_way_out() {
        let text = Mismatch::Older.message("7021");
        assert!(text.contains("pid 7021") && text.contains("termy server stop --yes"));
    }
}
