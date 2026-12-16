#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::process::Command;

#[test]
fn connect_never_falls_back_to_a_local_launch_or_forwards_a_tab() {
    let home = std::env::temp_dir().join(format!("termy-connect-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&home).unwrap();
    for (args, code) in [
        (&["connect", "--help"][..], 0),
        (&["connect"], 2),
        (&["connect", "build"], 3),
        (&["connect", "build", "--session", "s1"], 3),
        (&["connect", "build", "--session", "s0"], 2),
        (&["connect", "build", "--session", "p1"], 2),
        (&["connect", "build", "--session", "s1", "--new-tab"], 2),
        (&["connect", "build", "--working-directory", "/"], 2),
        (&["connect", "build", "-e", "sh"], 2),
        (&["connect", "../build"], 2),
        (&["--new-tab", "connect", "build"], 2),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_termy"))
            .env_clear()
            .env("HOME", &home)
            .env("TERMY_RUNTIME_DIR", home.join("run"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{args:?}: {out:?}");
        assert!(!home.join("run").exists());
    }
    fs::remove_dir_all(home).unwrap();
}
