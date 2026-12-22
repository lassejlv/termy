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
