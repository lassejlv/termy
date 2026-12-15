#![cfg(any(target_os = "linux", target_os = "macos"))]

use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Client(PathBuf);

impl Client {
    fn new() -> Self {
        static ID: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "termy-remotes-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }

    fn run(&self, args: &[&str], code: i32) -> Output {
        let out = Command::new(env!("CARGO_BIN_EXE_termy-headless"))
            .env_clear()
            .env("HOME", &self.0)
            .env("PATH", "/usr/bin:/bin")
            .env("TERMY_RUNTIME_DIR", self.0.join("run"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{args:?}: {out:?}");
        out
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn an_explicit_remote_never_launches_or_controls_a_local_host() {
    let client = Client::new();
    let list = client.run(&["remote", "list", "--json"], 0);
    assert!(
        String::from_utf8(list.stdout)
            .unwrap()
            .contains("\"result\":[]")
    );
    for verb in ["ls", "status", "new"] {
        let out = client.run(&["ctl", "--server", "unknown", verb, "--json"], 3);
        assert!(out.stdout.is_empty());
        assert!(
            String::from_utf8(out.stderr)
                .unwrap()
                .contains("\"ok\":false")
        );
    }
    for args in [
        &["ctl", "--server", "build", "shutdown"][..],
        &["ctl", "--server", "build", "start"],
        &["ctl", "--server", "build", "server", "unshare"],
        &["ctl", "ls", "--server", "build"],
        &["connect", "build"],
        &["ctl", "--server", "build", "--server", "other", "ls"],
        &["ctl", "--server", "../escape", "ls"],
        &["ctl", "--server", ""],
        &["remote", "remove", "../../build"],
        &["remote", "add", "build", "example.com"],
    ] {
        client.run(args, 2);
    }
    assert!(!client.0.join("run").exists());
}

#[test]
fn profiles_are_private_files_not_links_or_addresses_from_the_environment() {
    let client = Client::new();
    let dir = client.0.join(".local/state/termy/remotes");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .unwrap();
    let path = dir.join("build.json");
    let other = client.0.join("other");
    fs::write(&other, "untouched").unwrap();
    symlink(&other, &path).unwrap();
    client.run(&["remote", "remove", "build"], 3);
    client.run(&["ctl", "--server=build", "ls"], 3);
    assert_eq!(fs::read_to_string(&other).unwrap(), "untouched");
    fs::remove_file(&path).unwrap();

    let digest = format!("sha256:{}", "0".repeat(64));
    let profile =
        serde_json::json!({"address":"build.example.ts.net", "node":digest, "pin":digest});
    fs::write(&path, profile.to_string()).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    client.run(&["remote", "list"], 3);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    fs::hard_link(&path, dir.join("alias.json")).unwrap();
    client.run(&["remote", "list"], 3);
    fs::remove_file(dir.join("alias.json")).unwrap();
    let listed = client.run(&["remote", "list", "--json"], 0);
    let list: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
    assert_eq!(
        list["result"],
        serde_json::json!([
            {"name":"build", "address":"build.example.ts.net", "fingerprint":digest}
        ])
    );
    fs::write(&path, "{}").unwrap();
    client.run(&["ctl", "--server", "build", "status"], 3);
    client.run(&["remote", "remove", "build"], 0);
    assert!(!path.exists() && !client.0.join("run").exists());
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs Linux user/network/mount namespaces, iproute2, util-linux, Python 3 and /usr/bin/tailscale"]
fn isolated_tailscale_shares_a_live_pty_and_revokes_pending_requests() {
    let status = Command::new("unshare")
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/bin")
        .args([
            "--user",
            "--map-user=65534",
            "--map-group=65534",
            "--keep-caps",
            "--mount",
            "--net",
            "--pid",
            "--fork",
            "--mount-proc",
            "--kill-child",
            "--",
            "python3",
            concat!(env!("CARGO_MANIFEST_DIR"), "/tests/tailnet.py"),
            env!("CARGO_BIN_EXE_termy-headless"),
        ])
        .status()
        .unwrap();
    assert!(status.success());
}
