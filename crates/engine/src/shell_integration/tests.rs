//! Each shell found on this machine is started with the integration and driven like a user.

use super::*;
use crate::pty::Pty;
use crate::{Session, SessionOptions, TerminalOptions};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(15);

/// A fresh HOME holding the user's startup files.
fn make_home(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let home = std::env::temp_dir().join(format!("termy-si-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&home);
    for (path, contents) in files {
        let path = home.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }
    fs::create_dir_all(home.join("dir with space é")).unwrap();
    home
}

fn installed(shell: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(shell).is_file()))
}

fn options(program: &str, args: &[&str], home: &Path) -> PtyOptions {
    options_with(program, args, home, &[])
}

fn options_with(program: &str, args: &[&str], home: &Path, env: &[(&str, String)]) -> PtyOptions {
    let mut env: Vec<(String, String)> = env
        .iter()
        .map(|(k, v)| (k.to_string(), v.clone()))
        .collect();
    env.push(("HOME".into(), home.display().to_string()));
    env.push((
        "XDG_CONFIG_HOME".into(),
        home.join(".config").display().to_string(),
    ));
    env.push(("skip_global_compinit".into(), "1".into()));
    let mut opts = PtyOptions {
        program: Some(program.to_owned()),
        args: args.iter().map(|a| a.to_string()).collect(),
        env,
        cwd: Some(home.to_owned()),
        ..PtyOptions::default()
    };
    assert!(
        apply(&mut opts, Features::default()).is_some(),
        "{program} is integrated"
    );
    opts
}

/// Collects everything the child writes, on a reader thread.
struct Output(Arc<Mutex<Vec<u8>>>);

impl Output {
    fn start(pty: &Arc<Pty>) -> Output {
        let out = Arc::new(Mutex::new(Vec::new()));
        let (pty, sink) = (Arc::clone(pty), Arc::clone(&out));
        std::thread::spawn(move || {
            let mut buf = [0; 4096];
            while let Ok(n @ 1..) = pty.read(&mut buf) {
                sink.lock().unwrap().extend_from_slice(&buf[..n]);
            }
        });
        Output(out)
    }

    /// Waits until the output since `from` contains `needle`; returns the end of the match.
    fn wait(&self, from: usize, needle: &str) -> usize {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            {
                let out = self.0.lock().unwrap();
                let hay = &out[from.min(out.len())..];
                if let Some(i) = hay
                    .windows(needle.len())
                    .position(|w| w == needle.as_bytes())
                {
                    return from + i + needle.len();
                }
                assert!(
                    Instant::now() < deadline,
                    "no {needle:?} in {:?}",
                    String::from_utf8_lossy(hay)
                );
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// Runs `false`, `true` and a `cd` into a directory whose name needs URL encoding, checking
/// the raw marks the shell sends for each.
/// `hook_marker` is printed by the user's own prompt hook, which must keep running and see
/// the command's status.
fn drive_raw(opts: &PtyOptions, user_rc_marker: &str, hook_marker: &str) {
    let pty = Arc::new(Pty::spawn(opts).expect("spawn"));
    let out = Output::start(&pty);
    let at = out.wait(0, user_rc_marker);
    let at = out.wait(at, "\x1b]133;A");
    let at = out.wait(at, "\x1b]133;B");
    pty.write_all(b"false\r").unwrap();
    let at = out.wait(at, "\x1b]133;C");
    let done = out.wait(at, "\x1b]133;D;1\x07");
    let hook = out.wait(at, hook_marker);
    let at = out.wait(done.max(hook), "\x1b]133;B");
    pty.write_all(b"true\r").unwrap();
    let at = out.wait(at, "\x1b]133;D;0\x07");
    pty.write_all("cd 'dir with space é'\r".as_bytes()).unwrap();
    let at = out.wait(at, "dir%20with%20space%20%C3%A9\x07");
    pty.write_all(b"exit\r").unwrap();
    let _ = at;
    assert_eq!(pty.wait().unwrap().code(), Some(0));
}

#[test]
fn zsh_marks_commands_and_keeps_the_users_files() {
    if !installed("zsh") {
        return;
    }
    let home = make_home(
        "zsh",
        &[
            (".zshenv", "export FROM_ZSHENV=env-ok\n"),
            (
                ".zshrc",
                "echo zsh-rc-$FROM_ZSHENV\nPS1='%# '\nprecmd() { echo zsh-user-precmd-$? }\n",
            ),
        ],
    );
    drive_raw(
        &options("zsh", &[], &home),
        "zsh-rc-env-ok",
        "zsh-user-precmd-1",
    );
    // A login shell through a user ZDOTDIR.
    let _ = fs::remove_dir_all(&home);
    // A login shell whose user set ZDOTDIR (here through `[shell] env`).
    let zhome = make_home(
        "zsh-zdotdir",
        &[
            ("zdot/.zprofile", "echo -n zdot-profile-\n"),
            ("zdot/.zshrc", "echo zdot-rc\n"),
        ],
    );
    let zdotdir = zhome.join("zdot").display().to_string();
    let opts = options_with("zsh", &["-l"], &zhome, &[("ZDOTDIR", zdotdir)]);
    drive_raw(&opts, "zdot-profile-zdot-rc", "\x1b]133;A");
    let _ = fs::remove_dir_all(&zhome);
}

#[test]
fn bash_login_and_interactive_run_the_users_files() {
    if !installed("bash") {
        return;
    }
    let home = make_home(
        "bash",
        &[
            (
                ".bash_profile",
                "echo bash-profile-ran\nPROMPT_COMMAND='echo bash-user-pc-$?;'\nPS1='\\$ '\n",
            ),
            (
                ".bashrc",
                "echo bash-rc-ran\nPROMPT_COMMAND=(\"echo bash-array-pc-\\$?\")\nPS1='\\$ '\n",
            ),
        ],
    );
    // `/bin/bash` is bash 3.2 on macOS.
    for bash in ["bash", "/bin/bash"] {
        drive_raw(
            &options(bash, &["-l"], &home),
            "bash-profile-ran",
            "bash-user-pc-1",
        );
        drive_raw(&options(bash, &[], &home), "bash-rc-ran", "bash-array-pc-1");
    }
    // The DEBUG-trap path bash before 4.4 takes.
    let debug = [("TERMY_BASH_PREEXEC", "debug".to_owned())];
    let opts = options_with("bash", &["-l"], &home, &debug);
    drive_raw(&opts, "bash-profile-ran", "bash-user-pc-1");
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn fish_marks_commands_and_keeps_the_users_config() {
    if !installed("fish") {
        return;
    }
    let home = make_home(
        "fish",
        &[(
            ".config/fish/config.fish",
            "echo fish-config-ran\nfunction fish_prompt; echo -n fish-user-prompt'> '; end\n",
        )],
    );
    drive_raw(
        &options("fish", &[], &home),
        "fish-config-ran",
        "fish-user-prompt> ",
    );
    let _ = fs::remove_dir_all(&home);
}

/// starship rebuilds the prompt (and in bash, PROMPT_COMMAND and preexec) on its own.
#[test]
fn starship_prompts_keep_the_marks() {
    if !installed("starship") {
        return;
    }
    let config = ("starship.toml", "add_newline = false\n");
    if installed("zsh") {
        let rc = (
            ".zshrc",
            "echo starship-zsh\neval \"$(starship init zsh)\"\n",
        );
        let home = make_home("starship-zsh", &[rc, config]);
        let mut opts = options("zsh", &[], &home);
        opts.env.push((
            "STARSHIP_CONFIG".into(),
            home.join("starship.toml").display().to_string(),
        ));
        drive_raw(&opts, "starship-zsh", "\x1b]133;A");
        let _ = fs::remove_dir_all(&home);
    }
    if installed("bash") {
        let rc = (
            ".bash_profile",
            "echo starship-bash\neval \"$(starship init bash)\"\n",
        );
        let home = make_home("starship-bash", &[rc, config]);
        let mut opts = options("bash", &["-l"], &home);
        opts.env.push((
            "STARSHIP_CONFIG".into(),
            home.join("starship.toml").display().to_string(),
        ));
        drive_raw(&opts, "starship-bash", "\x1b]133;A");
        let _ = fs::remove_dir_all(&home);
    }
}

#[test]
fn marks_and_cwd_land_in_the_engine() {
    for shell in ["bash", "zsh", "fish"].into_iter().filter(|s| installed(s)) {
        let home = make_home(&format!("engine-{shell}"), &[]);
        let opts = SessionOptions {
            pty: options(shell, &[], &home),
            terminal: TerminalOptions::default(),
        };
        let (tx, wakes) = mpsc::channel();
        let session = Session::spawn(opts, move || {
            let _ = tx.send(());
        })
        .unwrap();
        session.write(b"false\r");
        let mut cwd = None;
        let deadline = Instant::now() + TIMEOUT;
        let (failed, command_line) = loop {
            let (last, events, command_line) = session.with_terminal(|t| {
                let events = t.drain_events().collect::<Vec<_>>();
                (
                    t.last_command(),
                    events,
                    t.command_line().map(str::to_owned),
                )
            });
            for event in events {
                if let crate::Event::Cwd(path) = event {
                    cwd = Some(path);
                }
            }
            if let Some(command) = last.filter(|c| c.finished) {
                break (command, command_line);
            }
            assert!(
                wakes.recv_timeout(deadline - Instant::now()).is_ok(),
                "{shell}: no finished command"
            );
        };
        assert_eq!(failed.exit, Some(1), "{shell}");
        assert!(failed.prompt.is_some(), "{shell}: prompt mark");
        if shell != "fish" {
            assert_eq!(
                command_line.as_deref(),
                Some("false"),
                "{shell}: OSC 133;C cmdline"
            );
        }
        let home_path = fs::canonicalize(&home).unwrap();
        assert_eq!(
            cwd.as_deref().map(Path::new),
            Some(home_path.as_path()),
            "{shell}: OSC 7"
        );
        let _ = fs::remove_dir_all(&home);
    }
}

/// a cache cleaner wiping the scripts while termy runs
#[test]
fn removed_scripts_are_written_again() {
    let dir = std::env::temp_dir().join(format!("termy-si-rewrite-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    write_files(&dir).unwrap();
    fs::remove_dir_all(&dir).unwrap();
    write_files(&dir).unwrap();
    for (name, contents) in FILES {
        assert_eq!(fs::read_to_string(dir.join(name)).unwrap(), contents);
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn unknown_shells_and_bash_with_arguments_are_left_alone() {
    let mut opts = PtyOptions {
        program: Some("/bin/sh".into()),
        ..PtyOptions::default()
    };
    let before = opts.clone();
    assert_eq!(apply(&mut opts, Features::default()), None);
    assert_eq!(opts, before);
    let mut opts = PtyOptions {
        program: Some("bash".into()),
        args: vec!["-c".into(), "true".into()],
        ..PtyOptions::default()
    };
    let before = opts.clone();
    assert_eq!(apply(&mut opts, Features::default()), None);
    assert_eq!(opts, before);
}

#[test]
fn features_are_passed_to_the_scripts() {
    let mut opts = PtyOptions {
        program: Some("zsh".into()),
        ..PtyOptions::default()
    };
    apply(
        &mut opts,
        Features {
            cwd: true,
            title: false,
        },
    );
    let features = opts.env.iter().find(|(k, _)| k == "TERMY_SHELL_FEATURES");
    assert_eq!(features.map(|(_, v)| v.as_str()), Some("cwd"));
}
