use std::path::Path;

#[path = "../build_winui_artifacts.rs"]
mod build_winui_artifacts;

use build_winui_artifacts::artifact_dir;

#[test]
fn stages_to_the_profile_directory_with_both_cargo_layouts() {
    for (out_dir, expected) in [
        ("target/debug/build/termy-123/out", "target/debug"),
        (
            "target/x86_64-pc-windows-msvc/release/build/termy/123/out",
            "target/x86_64-pc-windows-msvc/release",
        ),
        (
            "custom target/aarch64-pc-windows-msvc/packaging/build/termy/123/out",
            "custom target/aarch64-pc-windows-msvc/packaging",
        ),
        (
            "build/custom target/build/build/termy/123/out",
            "build/custom target/build",
        ),
    ] {
        assert_eq!(
            artifact_dir(Path::new(out_dir)),
            Some(Path::new(expected)),
            "OUT_DIR={out_dir}"
        );
    }
}
