use std::collections::BTreeSet;
use std::path::Path;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use termy_server::{Launch, Pin};

use super::{Found, Install, json};

const PREFIX: &str = "--termy-resume=";
static STARTING: AtomicBool = AtomicBool::new(false);
static EXIT_PIPE: OnceLock<ChildStdin> = OnceLock::new();

struct Session {
    id: u32,
    tab: u32,
    attached: bool,
}

fn sessions() -> Result<Vec<Session>, String> {
    let reply = json::parse(&termy_server::session_list_json()?)?;
    let entries = reply.get("result").ok_or("no sessions in server reply")?;
    entries
        .array()
        .iter()
        .map(|entry| {
            let id = |name, prefix| {
                entry
                    .get(name)?
                    .str()?
                    .strip_prefix(prefix)?
                    .parse::<u32>()
                    .ok()
            };
            Ok(Session {
                id: id("id", 's').ok_or("invalid session")?,
                tab: id("tab", 't').ok_or("invalid tab")?,
                attached: entry
                    .get("attached")
                    .and_then(json::Json::bool)
                    .ok_or("invalid attachment")?,
            })
        })
        .collect()
}

fn handoff() -> Result<String, String> {
    let mut arg = PREFIX.to_owned();
    if !crate::platform::system_notify::windows().is_empty() {
        let attached: Vec<_> = sessions()?
            .into_iter()
            .filter(|s| s.attached)
            .map(|s| s.id.to_string())
            .collect();
        arg.push_str(&attached.join(","));
    }
    Ok(arg)
}

pub(super) fn start(install: Install) -> Result<(), String> {
    if STARTING.swap(true, Ordering::Relaxed) {
        return Ok(());
    }
    std::thread::Builder::new()
        .name("termy-restart".into())
        .spawn(move || {
            let arg = handoff();
            let Some(handle) = super::reach() else {
                STARTING.store(false, Ordering::Relaxed);
                return;
            };
            handle.update(move |s, tx| {
                let result = arg.and_then(|arg| launch(&install, &arg));
                match result {
                    Ok(()) => tx.quit(),
                    Err(err) => {
                        STARTING.store(false, Ordering::Relaxed);
                        s.update_found(Found::Failed(err), true, tx);
                    }
                }
            });
        })
        .map(drop)
        .map_err(|err| {
            STARTING.store(false, Ordering::Relaxed);
            err.to_string()
        })
}

fn bundle_command(open: &Path, bundle: &Path, after: &str, resume: &str) -> Command {
    let mut cmd = Command::new("/bin/sh");
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    cmd.args(["-c", r#"read -r _; exec "$@""#, "termy-restart"])
        .arg(open)
        .arg(bundle)
        .arg("--env")
        .arg(format!("RUNE_RELAUNCH_AFTER={after}"));
    if let Some(dir) = std::env::var_os("TERMY_RUNTIME_DIR") {
        let mut var = std::ffi::OsString::from("TERMY_RUNTIME_DIR=");
        var.push(dir);
        cmd.arg("--env").arg(var);
    }
    cmd.args(["--args", resume]).stdin(Stdio::piped());
    cmd
}

fn launch(install: &Install, resume: &str) -> Result<(), String> {
    let after = std::process::id().to_string();
    let mut cmd = match install {
        Install::Bundle(bundle) => {
            bundle_command(Path::new("/usr/bin/open"), bundle, &after, resume)
        }
        Install::AppImage(image) => {
            let mut cmd = Command::new(image);
            for var in ["APPDIR", "APPIMAGE", "ARGV0", "OWD"] {
                cmd.env_remove(var);
            }
            cmd.env("RUNE_RELAUNCH_AFTER", after)
                .arg(resume)
                .stdin(Stdio::null());
            if let Some(home) = std::env::var_os("HOME") {
                cmd.current_dir(home);
            }
            cmd
        }
        Install::System | Install::Other => return Err("no update to start".into()),
    };
    let child = cmd
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("couldn't restart Termy: {e}"))?;
    if let Some(pipe) = child.stdin {
        let _ = EXIT_PIPE.set(pipe);
    }
    Ok(())
}

pub fn resume(args: &[String]) -> Vec<Launch> {
    let [arg] = args else { return Vec::new() };
    let Some(ids) = arg.strip_prefix(PREFIX) else {
        return Vec::new();
    };
    let wanted: BTreeSet<_> = ids
        .split(',')
        .filter_map(|id| id.parse::<u32>().ok())
        .collect();
    if wanted.is_empty() {
        return Vec::new();
    }
    let Ok(live) = sessions() else {
        return Vec::new();
    };
    live.into_iter()
        .filter(|s| !s.attached && wanted.contains(&s.id))
        .map(|s| Launch {
            pin: crate::native_tabs::NATIVE.then_some(Pin::Tab(s.tab)),
            ..Launch::default()
        })
        .collect()
}

#[cfg(all(test, unix))]
#[test]
fn a_bundle_restart_waits_for_exit_then_opens_the_installed_app_once() {
    let path = "/Applications/Termy's $app.app";
    let mut relay = bundle_command(
        Path::new("/bin/echo"),
        Path::new(path),
        "123",
        "--termy-resume=2,9",
    )
    .stdout(Stdio::piped())
    .spawn()
    .unwrap();
    let pipe = relay.stdin.take().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert!(relay.try_wait().unwrap().is_none());
    drop(pipe);
    let result = relay.wait_with_output().unwrap();
    assert!(result.status.success());
    let opened = String::from_utf8(result.stdout).unwrap();
    assert!(opened.starts_with(&format!("{path} --env RUNE_RELAUNCH_AFTER=123 ")));
    assert!(opened.ends_with("--args --termy-resume=2,9\n"));
    assert_eq!(opened.lines().count(), 1);
}
