//! Compiling C against `include/termy.h` and the staticlib cargo built for these tests.
#![allow(dead_code)] // each test crate uses a different subset

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

pub fn include_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("include")
}

pub fn header() -> String {
    std::fs::read_to_string(include_dir().join("termy.h")).unwrap()
}

/// Builds `libtermy.a` from the current sources and returns its path. `cargo test` builds
/// the staticlib too but does not say where, so this builds it into its own target directory,
/// which also keeps clear of the lock the outer cargo holds.
fn staticlib() -> &'static Path {
    static LIB: OnceLock<PathBuf> = OnceLock::new();
    LIB.get_or_init(|| {
        let target = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ffi-staticlib");
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let status = Command::new(env!("CARGO"))
            .args(["build", "--quiet", "--lib", "--manifest-path"])
            .arg(manifest)
            .env("CARGO_TARGET_DIR", &target)
            .status()
            .expect("cannot run cargo");
        assert!(status.success(), "building libtermy.a failed");
        target.join("debug/libtermy.a")
    })
}

/// A scratch directory unique to this test.
pub fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Native libraries the staticlib needs (`rustc --print native-static-libs`).
const NATIVE_LIBS: &[&str] = if cfg!(target_os = "macos") {
    &["-lSystem", "-lc", "-lm"]
} else {
    &[
        "-lgcc_s",
        "-lutil",
        "-lrt",
        "-lpthread",
        "-lm",
        "-ldl",
        "-lc",
    ]
};

pub fn has(compiler: &str) -> bool {
    Command::new(compiler)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Runs `compiler` with strict warnings over `args`; panics with its output on failure.
pub fn compile(compiler: &str, std: &str, args: &[&Path], out: &Path, link: bool) {
    let mut cmd = Command::new(compiler);
    cmd.args(["-Wall", "-Wextra", "-Werror", "-pedantic", std, "-I"])
        .arg(include_dir())
        .args(args)
        .arg("-o")
        .arg(out);
    if link {
        cmd.arg(staticlib()).args(NATIVE_LIBS);
    } else {
        cmd.arg("-c");
    }
    let output = cmd
        .output()
        .unwrap_or_else(|e| panic!("cannot run {compiler}: {e}"));
    assert!(
        output.status.success(),
        "{compiler} failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Runs a compiled program; returns its stdout, panicking with stderr when it fails.
pub fn run(exe: &Path) -> String {
    let output = Command::new(exe).output().unwrap();
    assert!(
        output.status.success(),
        "{} failed ({}):\n{}{}",
        exe.display(),
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}
