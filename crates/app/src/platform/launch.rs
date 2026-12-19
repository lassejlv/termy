//! How Termy is opened: its own command line, a later launch handed to the running instance
//! (`rune::single_instance`; macOS's Launch Services does this itself), `termy://` links, and
//! files and folders opened with it (Finder's "Open With", a desktop entry's `%F`, a script
//! whose default terminal Termy is).
//!
//! Command line: `termy [--new-tab] [--working-directory DIR | DIR] [-e PROGRAM ARGS...]`.
//! `-e` (or `--`) runs the program in place of the shell, as xterm does and
//! `X-TerminalArgExec=-e` tells `xdg-terminal-exec`. A later launch opens a window in the
//! running instance, or a tab in its front window with `--new-tab`. A launch without a folder or
//! program, the first one or a later one, reattaches the detached session that most recently
//! lost its windows, with all its tabs and splits, and starts a session only when none is.
//!
//! Links: `termy://` brings Termy forward; `termy://new` opens a tab and `termy://window` a
//! window, both with `?dir=` (an absolute folder, local only on Windows) and `?cmd=`, a
//! command typed into the new shell only after a native dialog shows it and the person agrees,
//! since any web page can open a `termy://` link; `termy://open/config` (and
//! `termy://settings`) opens the config file.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use rune::{LaunchArgs, MessageButton, MessageDialog, MessageKind, Tx, WindowHandle, WindowSpec};
use termy_engine::Config;

use crate::app::{self, Term};

/// A launch's own arguments, read.
#[derive(Debug, Default, PartialEq)]
pub struct Launch {
    /// The folder the shell starts in.
    pub dir: Option<PathBuf>,
    /// A program to run in place of the shell.
    pub command: Vec<String>,
    /// In a tab of the front window rather than a window of its own (later launches).
    pub tab: bool,
}

impl Launch {
    pub fn initial(
        args: &[String],
        cwd: Option<&Path>,
        after: Option<u32>,
    ) -> Result<Launch, String> {
        if after.is_some_and(|pid| pid != 0 && pid != std::process::id()) {
            return Ok(Launch::default());
        }
        Self::parse(args, cwd)
    }

    /// Reads `args` (without the program name), relative folders against `cwd`. A file names
    /// its folder.
    pub fn parse(args: &[String], cwd: Option<&Path>) -> Result<Launch, String> {
        let mut launch = Launch::default();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "-e" | "--command" | "-x" | "--" => {
                    launch.command = args.by_ref().cloned().collect();
                    if launch.command.is_empty() {
                        return Err(format!("{arg} needs a program to run"));
                    }
                }
                "--new-tab" => launch.tab = true,
                "--working-directory" | "-d" | "--cwd" => match args.next() {
                    Some(dir) => launch.dir = Some(folder(Path::new(dir), cwd)),
                    None => return Err(format!("{arg} needs a folder")),
                },
                a if a.starts_with("--working-directory=") => {
                    let dir = &a["--working-directory=".len()..];
                    launch.dir = Some(folder(Path::new(dir), cwd));
                }
                a if a.starts_with('-') => return Err(format!("unknown option {a}")),
                a if a.contains("://") => {}
                path => launch.dir = Some(folder(Path::new(path), cwd)),
            }
        }
        Ok(launch)
    }
}

/// The folder `path` names: itself, or a file's folder; relative to `cwd`.
fn folder(path: &Path, cwd: Option<&Path>) -> PathBuf {
    let path = match cwd {
        Some(cwd) if path.is_relative() => cwd.join(path),
        _ => path.to_path_buf(),
    };
    if path.is_file() {
        path.parent().map_or(path.clone(), Path::to_path_buf)
    } else {
        path
    }
}

/// What a `termy://` link asks for.
#[derive(Debug, PartialEq)]
pub enum Link {
    /// Bring Termy forward.
    Activate,
    /// A tab (or with `window` a window) in `dir`, with `command` typed into its shell once
    /// the person agrees.
    Open {
        window: bool,
        dir: Option<PathBuf>,
        command: Option<String>,
    },
    OpenConfig,
}

/// The longest `dir` or `cmd` a link may carry, in bytes.
const MAX_VALUE: usize = 4096;

impl Link {
    pub fn parse(url: &str) -> Result<Link, String> {
        let rest = url
            .strip_prefix("termy:")
            .or_else(|| {
                url.get(..6)
                    .filter(|s| s.eq_ignore_ascii_case("termy:"))
                    .map(|_| &url[6..])
            })
            .ok_or_else(|| format!("not a termy:// link: {url}"))?;
        let rest = rest.trim_start_matches('/');
        let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
        let path = path.split('#').next().unwrap_or_default();
        let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        let mut dir = None;
        let mut command = None;
        for pair in query.split('&').filter(|p| !p.is_empty()) {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            let value = decode(value)?;
            if value.len() > MAX_VALUE {
                return Err(format!("the link's {key} is too long"));
            }
            if value.chars().any(char::is_control) {
                return Err(format!("the link's {key} holds control characters"));
            }
            match key.to_ascii_lowercase().as_str() {
                "dir" if !value.trim().is_empty() => dir = Some(link_dir(&value)?),
                "cmd" | "command" if !value.trim().is_empty() => command = Some(value),
                _ => {}
            }
        }
        match segments.as_slice() {
            [] => Ok(Link::Activate),
            [route] if route.eq_ignore_ascii_case("new") || route.eq_ignore_ascii_case("tab") => {
                Ok(Link::Open {
                    window: false,
                    dir,
                    command,
                })
            }
            [route] if route.eq_ignore_ascii_case("window") => Ok(Link::Open {
                window: true,
                dir,
                command,
            }),
            ["settings"] | ["open", "config"] => Ok(Link::OpenConfig),
            _ => Err(format!("termy:// can't open {path}")),
        }
    }
}

/// A link's `dir`: absolute, and on Windows never a network share, which Windows would sign in
/// to with the person's credentials.
fn link_dir(value: &str) -> Result<PathBuf, String> {
    if network_path(value) {
        return Err("the link's dir must be on this computer".into());
    }
    let path = PathBuf::from(value);
    if !(path.is_absolute() || value.starts_with('/')) {
        return Err("the link's dir must be an absolute path".into());
    }
    Ok(path)
}

/// `\\host\share`, `//host/share`, `\\?\UNC\...` or `\\.\device` (but not `\\?\C:\`).
fn network_path(value: &str) -> bool {
    let v = value.trim_start().replace('/', "\\");
    let Some(rest) = v.strip_prefix("\\\\") else {
        return false;
    };
    match rest.strip_prefix("?\\") {
        Some(verbatim) => {
            let b = verbatim.as_bytes();
            !(b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
        }
        None => true,
    }
}

/// Percent-decodes a query value (`+` is a space).
pub fn decode(value: &str) -> Result<String, String> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' => {
                let hex = bytes
                    .get(i + 1..i + 3)
                    .and_then(|h| std::str::from_utf8(h).ok())
                    .and_then(|h| u8::from_str_radix(h, 16).ok())
                    .ok_or("a bad %-escape in the link")?;
                out.push(hex);
                i += 2;
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8(out).map_err(|_| "the link isn't UTF-8".into())
}

/// Opens a window of its own, its shell in `cwd` (or running `command`), where the window
/// that held the same slot last was.
pub fn open_window(
    config: Config,
    cwd: Option<PathBuf>,
    command: Vec<String>,
    input: Option<String>,
) {
    let launch = termy_server::Launch {
        cwd,
        command,
        input,
        new_window: true,
        ..Default::default()
    };
    open(config, launch);
}

/// Opens a window on the detached session that most recently lost its windows, with all its
/// tabs and splits; with none detached, on a new session, which starts in `caller` under
/// `working_dir_fallback = "process"`.
pub fn reopen(config: Config, caller: Option<PathBuf>) {
    let launch = termy_server::Launch {
        caller,
        ..Default::default()
    };
    open(config, launch);
}

pub fn open(config: Config, launch: termy_server::Launch) {
    static NEXT: AtomicU32 = AtomicU32::new(2);
    let key = format!("termy-{}", NEXT.fetch_add(1, Ordering::Relaxed));
    let app = window(app::app(config, launch, None), &key);
    rune::open_window(WindowSpec::from_app(key, app));
}

/// Terminal windows opened and not yet closed.
static WINDOWS: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    /// The first window's app, which outlives its window on macOS.
    static FIRST: std::cell::RefCell<Option<rune::AppHandle<Term>>> = const { std::cell::RefCell::new(None) };
}

/// The last window closed (macOS): the menu bar's items left with its app, so the first
/// window's app, hidden but running, puts them back for ⌘N and the rest to work without a
/// window.
fn keep_menus(keys: &termy_engine::config::Keybindings) {
    FIRST.with(|first| {
        if let Some(handle) = first.borrow().as_ref() {
            let _ = handle.set_menu(crate::menus::bar_items(keys));
        }
    });
}

/// Whether no terminal window is open (macOS, where the app outlives its last window).
fn windowless() -> bool {
    WINDOWS.load(Ordering::Relaxed) == 0
}

/// Opens a native tab's window (macOS) for `launch`, as a tab after `join`'s when given, taking
/// the keyboard with `focus`. Its group places it, so it keeps no placement of its own.
pub fn open_tab_window(
    config: Config,
    launch: termy_server::Launch,
    join: Option<WindowHandle>,
    focus: bool,
) -> WindowHandle {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    let key = format!("termy-tab-{}", NEXT.fetch_add(1, Ordering::Relaxed));
    let app = hooks(app::app(config, launch, None));
    if !focus {
        app.handle().update(|s: &mut Term, _| {
            s.focused = false;
            if let Some(client) = &s.client {
                client.set_focused(false);
            }
        });
    }
    let app = if focus { app } else { app.open_inactive() };
    let spec = WindowSpec::from_app(key, app);
    let spec = match join {
        Some(host) => spec.on_created(move |window| {
            host.add_tabbed_window(&window);
        }),
        None => spec,
    };
    rune::open_window(spec)
}

/// Window `key`'s remembered placement and the hooks that keep it.
pub fn window(app: rune::App<Term>, key: &str) -> rune::App<Term> {
    let app = match super::placement::claim(key) {
        Some(placement) => app.window_placement(placement),
        None => app,
    };
    hooks(app)
}

/// The hooks every window has: frame timing, placement writes, later launches, links and opened
/// files (the first window still running hears them), and letting go of its session when it
/// closes.
fn hooks(app: rune::App<Term>) -> rune::App<Term> {
    WINDOWS.fetch_add(1, Ordering::Relaxed);
    app.on_frame_encoded(crate::debug::frame)
        .on_placement(|_: &mut Term, placement, tx: &mut Tx| {
            if let Some(key) = tx.window_key()
                && super::placement::moved(key, &placement)
            {
                tx.wake_after(std::time::Duration::from_secs(1));
            }
            false
        })
        .on_close(|s: &mut Term, tx: &mut Tx| {
            super::placement::flush();
            if let Some(key) = tx.window_key() {
                super::placement::release(key);
            }
            s.extras.closed();
            s.client.take();
            s.closed = true;
            if WINDOWS.fetch_sub(1, Ordering::Relaxed) == 1 {
                keep_menus(&s.config.keybindings);
            }
        })
        .on_quit(|s: &mut Term, _: &mut Tx| {
            s.client.take();
            super::placement::flush();
        })
        .on_open_args(|s: &mut Term, launch: LaunchArgs, tx: &mut Tx| {
            let args: Vec<String> = launch
                .args()
                .iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect();
            if args.iter().any(|a| a.contains("://")) && !args.iter().any(|a| a.starts_with('-')) {
                return;
            }
            match Launch::parse(&args, launch.cwd.as_deref()) {
                Ok(l) => s.open_launch(l, launch.cwd, tx),
                Err(err) => eprintln!("termy: {err}"),
            }
        })
        .on_open_url(|s: &mut Term, url: &str, tx: &mut Tx| s.open_link(url, tx))
        .on_open_files(|s: &mut Term, files, tx: &mut Tx| s.open_files(files, tx))
}

/// The instance's first window. On macOS the app outlives it, staying in the Dock with no
/// window, as Mac apps do; elsewhere the app ends with its last window. Reopening the app with no
/// window open (its Dock icon, a desktop entry's activation) reattaches the newest detached
/// session.
pub fn first(app: rune::App<Term>) -> rune::App<Term> {
    let app = window(app, "main").on_reopen(|s: &mut Term, visible, _: &mut Tx| {
        if visible {
            return false;
        }
        reopen(s.config.clone(), None);
        true
    });
    if cfg!(target_os = "macos") {
        FIRST.with(|first| *first.borrow_mut() = Some(app.handle()));
        app.keep_running()
    } else {
        app
    }
}

/// Brings the window handling the current event forward.
fn focus_this(tx: &mut Tx) {
    if let Some(key) = tx.window_key() {
        tx.focus_window(key.to_owned());
    }
}

impl Term {
    /// A later launch: a tab in this window, a fresh window for a folder or program, else a
    /// window reattaching the newest detached session (a new session in `caller` when none is).
    pub fn open_launch(&mut self, launch: Launch, caller: Option<PathBuf>, tx: &mut Tx) {
        if launch.tab && !self.closed {
            self.new_tab_in(launch.dir, launch.command, None);
            focus_this(tx);
        } else if launch.dir.is_none() && launch.command.is_empty() {
            reopen(self.config.clone(), caller);
        } else {
            open_window(self.config.clone(), launch.dir, launch.command, None);
        }
    }

    /// A new window from the menu: the `new_window` action in a window, `reopen` with none.
    pub fn new_window_from_menu(&mut self, _: &mut Tx) {
        if self.closed {
            reopen(self.config.clone(), None);
        } else {
            self.new_window();
        }
    }

    /// A `termy://` link. A command shows in a native dialog first and is typed into the new
    /// shell only when the person agrees.
    pub fn open_link(&mut self, url: &str, tx: &mut Tx) {
        let link = match Link::parse(url) {
            Ok(link) => link,
            Err(err) => {
                eprintln!("termy: {err}");
                return;
            }
        };
        match link {
            Link::Activate if self.closed && windowless() => reopen(self.config.clone(), None),
            Link::Activate => focus_this(tx),
            Link::OpenConfig => self.open_config(tx),
            Link::Open {
                window,
                dir,
                command: None,
            } => self.open_with_input(window, dir, None, tx),
            Link::Open {
                window,
                dir,
                command: Some(command),
            } => self.confirm_command(Pending {
                window,
                dir,
                command,
            }),
        }
    }

    /// Files opened with Termy: a folder opens a window there; an executable runs in a new
    /// window's shell, typed as if the person had.
    pub fn open_files(&mut self, files: &[PathBuf], tx: &mut Tx) {
        for file in files {
            if file.is_dir() {
                self.open_with_input(true, Some(file.clone()), None, tx);
            } else {
                let dir = file.parent().map(Path::to_path_buf);
                let typed = crate::drop::quote(&file.to_string_lossy(), cfg!(windows));
                self.open_with_input(true, dir, Some(typed), tx);
            }
        }
    }

    fn open_with_input(
        &mut self,
        window: bool,
        dir: Option<PathBuf>,
        input: Option<String>,
        tx: &mut Tx,
    ) {
        if window || self.closed {
            open_window(self.config.clone(), dir, Vec::new(), input);
        } else {
            self.new_tab_in(dir, Vec::new(), input);
            focus_this(tx);
        }
    }
}

impl Term {
    /// A tab after the current one in `dir` (the current pane's folder when none), running
    /// `command` (the shell when empty).
    fn new_tab_in(&mut self, dir: Option<PathBuf>, command: Vec<String>, input: Option<String>) {
        if self.client.is_some() {
            self.end_rename(true);
            let launch = termy_server::Launch {
                cwd: dir,
                command,
                input,
                ..Default::default()
            };
            if let Err(launch) = self.open_native_tab(launch) {
                self.tab_input(crate::tab_input::Input::Open(launch));
            }
            return;
        }
        let from = self.tab().focus;
        let before = dir.and_then(|d| self.any_pane(from).map(|p| p.cwd.replace(d)));
        self.open_tab(command);
        if let Some(text) = input {
            self.extras.type_later(self.tab().focus, text);
        }
        if let Some(before) = before
            && let Some(p) = self.any_pane(from)
        {
            p.cwd = before;
        }
    }
}

/// A link's tab or window whose command waits for the person's answer.
pub struct Pending {
    window: bool,
    dir: Option<PathBuf>,
    command: String,
}

impl Term {
    /// Asks whether to run the command a link brought; opens its tab or window either way,
    /// typing the command into the new shell only when the person agrees.
    fn confirm_command(&mut self, pending: Pending) {
        let place = pending
            .dir
            .as_deref()
            .map_or_else(String::new, |d| format!(" in {}", d.display()));
        let dialog = MessageDialog::new("Run a command from a link?")
            .kind(MessageKind::Warning)
            .detail(format!(
                "A termy:// link wants to run this command{place}:\n\n{}\n\nRun it only if you trust where the link came from.",
                pending.command
            ))
            .button(MessageButton::cancel("Don't run"))
            .button(MessageButton::destructive("Run"));
        self.extras.link = Some(pending);
        self.ask(dialog, Some(0), |s, choice, tx| {
            if let Some(p) = s.extras.link.take() {
                let command = (choice == Some(1)).then_some(p.command);
                s.open_with_input(p.window, p.dir, command, tx);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn a_rune_relaunch_does_not_replay_the_original_launch_request() {
        for request in [vec!["--new-tab"], vec!["-e", "make"], vec!["--cwd", "/tmp"]] {
            let args = args(&request);
            assert_ne!(
                Launch::initial(&args, None, None).unwrap(),
                Launch::default()
            );
            assert_eq!(
                Launch::initial(&args, None, Some(42)).unwrap(),
                Launch::default()
            );
        }
    }

    #[test]
    fn the_command_line_names_a_folder_a_program_or_a_tab() {
        assert_eq!(Launch::parse(&[], None), Ok(Launch::default()));
        let l = Launch::parse(
            &args(&["--working-directory", "/tmp", "-e", "htop", "-d"]),
            None,
        )
        .unwrap();
        assert_eq!(l.dir, Some(PathBuf::from("/tmp")));
        assert_eq!(
            l.command,
            args(&["htop", "-d"]),
            "everything after -e is the program's"
        );
        let l = Launch::parse(&args(&["--new-tab", "src"]), Some(Path::new("/home/a"))).unwrap();
        assert!(l.tab);
        assert_eq!(l.dir, Some(PathBuf::from("/home/a/src")));
        let l = Launch::parse(&args(&["--working-directory=/srv"]), None).unwrap();
        assert_eq!(l.dir, Some(PathBuf::from("/srv")));
        let file = std::env::temp_dir().join(format!("termy-launch-{}", std::process::id()));
        std::fs::write(&file, "").unwrap();
        let l = Launch::parse(&[file.to_string_lossy().into_owned()], None).unwrap();
        assert_eq!(l.dir.as_deref(), file.parent(), "a file opens its folder");
        std::fs::remove_file(&file).unwrap();
        assert!(Launch::parse(&args(&["-e"]), None).is_err());
        assert!(Launch::parse(&args(&["--frobnicate"]), None).is_err());
        assert_eq!(
            Launch::parse(&args(&["termy://new"]), None),
            Ok(Launch::default()),
            "links go to on_open_url"
        );
    }

    #[test]
    fn links_open_tabs_and_windows() {
        assert_eq!(Link::parse("termy://"), Ok(Link::Activate));
        assert_eq!(Link::parse("termy:///"), Ok(Link::Activate));
        assert_eq!(
            Link::parse("termy://new?dir=%2Fhome%2Fa%20b"),
            Ok(Link::Open {
                window: false,
                dir: Some(PathBuf::from("/home/a b")),
                command: None
            })
        );
        assert_eq!(
            Link::parse("TERMY://window?cmd=git+status&dir=/srv"),
            Ok(Link::Open {
                window: true,
                dir: Some(PathBuf::from("/srv")),
                command: Some("git status".into())
            })
        );
        assert_eq!(Link::parse("termy://open/config"), Ok(Link::OpenConfig));
        assert_eq!(Link::parse("termy://settings"), Ok(Link::OpenConfig));
    }

    #[test]
    fn bad_links_are_refused() {
        assert!(Link::parse("https://example.com").is_err());
        assert!(Link::parse("termy://delete-everything").is_err());
        assert!(Link::parse("termy://new?dir=relative/path").is_err());
        assert!(
            Link::parse("termy://new?cmd=ls%0Arm").is_err(),
            "a newline would run more"
        );
        assert!(Link::parse("termy://new?cmd=%1b%5b").is_err());
        assert!(Link::parse("termy://new?dir=%zz").is_err());
        assert!(Link::parse("termy://new?dir=%2F%2Fhost%2Fshare").is_err());
        assert!(Link::parse("termy://new?dir=%5C%5Chost%5Cshare").is_err());
        let long = format!("termy://new?cmd={}", "a".repeat(MAX_VALUE + 1));
        assert!(Link::parse(&long).is_err());
    }

    #[test]
    fn network_paths_are_told_from_local_ones() {
        assert!(network_path(r"\\host\share"));
        assert!(network_path("//host/share"));
        assert!(network_path(r"\\?\UNC\host\share"));
        assert!(network_path(r"\\.\pipe\x"));
        assert!(!network_path(r"\\?\C:\Users"));
        assert!(!network_path("/home/a"));
        assert!(!network_path(r"C:\Users"));
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(decode("a%20b+c%2B"), Ok("a b c+".into()));
        assert_eq!(decode("%C3%A6%C3%B8%C3%A5"), Ok("æøå".into()));
        assert!(decode("%").is_err());
        assert!(decode("%ff").is_err(), "not UTF-8");
    }
}
