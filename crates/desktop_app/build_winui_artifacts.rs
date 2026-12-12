use std::path::Path;

/// Find the Cargo profile directory when the build and target directories are shared.
pub(crate) fn artifact_dir(out_dir: &Path) -> Option<&Path> {
    out_dir
        .ancestors()
        .find(|path| path.ends_with("build"))?
        .parent()
}
