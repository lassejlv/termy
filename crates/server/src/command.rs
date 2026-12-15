//! The same argument grammar runs before starting a server and at its trust boundary.

use std::path::{Path, PathBuf};
use std::time::Duration;

use termy_engine::config::Side;

use crate::input::Stroke;
use crate::layout::{Axis, PaneId};

pub const INPUT_LIMIT: usize = 1 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Session,
    Tab,
    Pane,
}

impl Kind {
    pub fn prefix(self) -> char {
        match self {
            Self::Session => 's',
            Self::Tab => 't',
            Self::Pane => 'p',
        }
    }

    pub fn target(self, value: &str) -> Result<Target, String> {
        let Some(id) = value
            .strip_prefix(self.prefix())
            .and_then(|n| n.parse::<u32>().ok())
            .filter(|&n| n != 0)
        else {
            return Err(format!(
                "expected a {} ID like {}1, got {value:?}",
                self.name(),
                self.prefix()
            ));
        };
        Ok(Target { kind: self, id })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Session => "session",
            Self::Tab => "tab",
            Self::Pane => "pane",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Target {
    pub kind: Kind,
    pub id: u32,
}

#[derive(Debug)]
pub struct Request {
    pub source: Option<PaneId>,
    pub target: Option<Target>,
    pub op: Op,
    pub json: bool,
}

#[derive(Debug)]
pub enum Op {
    Status,
    Start,
    Shutdown,
    List(Option<Kind>),
    Whoami,
    Create(Kind, Open),
    Switch(Kind, Step),
    Rename(Kind, String),
    Close(Kind),
    Resize(Option<Axis>, u8),
    Send { text: Option<String>, enter: bool },
    Key(Vec<Stroke>),
    Capture(usize),
    Wait(String, Duration),
}

#[derive(Clone, Copy, Debug)]
pub enum Step {
    Exact,
    Next,
    Previous,
    Toward(Side),
}

#[derive(Debug)]
pub struct Open {
    pub name: Option<String>,
    pub cwd: Option<PathBuf>,
    pub grid: Option<(u16, u16)>,
    pub command: Vec<String>,
    pub search_path: Option<String>,
    pub select: bool,
    pub side: Side,
    pub percent: u8,
    pub keep: bool,
    pub wait: bool,
}

impl Default for Open {
    fn default() -> Self {
        Self {
            name: None,
            cwd: None,
            grid: None,
            command: Vec::new(),
            search_path: None,
            select: true,
            side: Side::Right,
            percent: 50,
            keep: false,
            wait: false,
        }
    }
}

fn side(word: &str) -> Result<Side, String> {
    match word {
        "left" => Ok(Side::Left),
        "right" => Ok(Side::Right),
        "above" | "up" => Ok(Side::Up),
        "below" | "down" => Ok(Side::Down),
        _ => Err("direction must be left, right, above or below".into()),
    }
}

fn percent(word: &str) -> Result<u8, String> {
    word.parse()
        .ok()
        .filter(|n| (1..100).contains(n))
        .ok_or_else(|| "percent must be between 1 and 99".into())
}

pub(crate) fn name(word: &str) -> Result<String, String> {
    if word.trim().is_empty() || word.len() > 256 || word.chars().any(char::is_control) {
        return Err("name must be 1–256 bytes with no control characters".into());
    }
    Ok(word.to_owned())
}

struct Args<'a> {
    options: Vec<(&'a str, &'a str)>,
    words: Vec<&'a str>,
    tail: &'a [String],
}

impl<'a> Args<'a> {
    fn new(args: &'a [String]) -> Result<Self, String> {
        let mut input = args.iter();
        let mut words = Vec::new();
        let mut options = Vec::new();
        while let Some(arg) = input.next() {
            if arg == "--" {
                break;
            }
            if !arg.starts_with('-') || arg == "-" {
                words.push(arg.as_str());
                continue;
            }
            let (key, value) = arg
                .split_once('=')
                .map_or((arg.as_str(), None), |(k, v)| (k, Some(v)));
            let key = match key {
                "-s" => "--session",
                "-t" => "--tab",
                "-p" => "--pane",
                "-c" => "--cwd",
                _ => key,
            };
            let value = match key {
                "--json" | "--no-focus" | "--enter" | "--stdin" | "--wait" | "--current"
                    if value.is_none() =>
                {
                    ""
                }
                "--session" | "--tab" | "--pane" | "--cwd" | "--history" | "--timeout-ms"
                | "--percent" | "--split" | "--axis" => value
                    .or_else(|| input.next().map(String::as_str))
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| format!("{key} needs a value"))?,
                _ => {
                    return Err(format!(
                        "unknown option {arg:?} (put literal arguments after --)"
                    ));
                }
            };
            if options.iter().any(|&(k, _)| k == key) {
                return Err(format!("duplicate option {key}"));
            }
            options.push((key, value));
        }
        Ok(Self {
            options,
            words,
            tail: input.as_slice(),
        })
    }

    fn take(&mut self, key: &str) -> Option<&'a str> {
        let at = self.options.iter().position(|(k, _)| *k == key)?;
        Some(self.options.swap_remove(at).1)
    }

    fn word(&mut self) -> Option<&'a str> {
        (!self.words.is_empty()).then(|| self.words.remove(0))
    }

    fn required(&mut self, what: &str) -> Result<&'a str, String> {
        self.word().ok_or_else(|| format!("expected {what}"))
    }

    fn target(&mut self) -> Result<Option<Target>, String> {
        for (key, kind) in [
            ("--session", Kind::Session),
            ("--tab", Kind::Tab),
            ("--pane", Kind::Pane),
        ] {
            if let Some(value) = self.take(key) {
                return kind.target(value).map(Some);
            }
        }
        Ok(None)
    }

    fn finish(self) -> Result<(), String> {
        if let Some((key, _)) = self.options.first() {
            return Err(format!("{key} is not valid here"));
        }
        if let Some(word) = self.words.first() {
            return Err(format!("unexpected argument {word:?}"));
        }
        if !self.tail.is_empty() {
            return Err("unexpected arguments after --".into());
        }
        Ok(())
    }
}

impl Request {
    pub fn waits(&self) -> bool {
        matches!(
            &self.op,
            Op::Wait(..) | Op::Create(_, Open { wait: true, .. })
        )
    }

    pub fn parse(args: &[String], cwd: &Path, source: Option<PaneId>) -> Result<Self, String> {
        Self::from_args(Args::new(args)?, cwd, source)
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub fn remote(args: &[String]) -> Result<(Self, Vec<String>), String> {
        let parsed = Args::new(args)?;
        let mut ordered: Vec<String> = parsed.words.iter().map(|s| (*s).to_owned()).collect();
        ordered.extend(parsed.options.iter().map(|&(k, v)| {
            if v.is_empty() {
                k.to_owned()
            } else {
                format!("{k}={v}")
            }
        }));
        if !parsed.tail.is_empty() {
            ordered.push("--".into());
            ordered.extend_from_slice(parsed.tail);
        }
        let request = Self::from_args(parsed, Path::new(""), None)?;
        Ok((request, ordered))
    }

    fn from_args(mut a: Args<'_>, cwd: &Path, source: Option<PaneId>) -> Result<Self, String> {
        use Kind::{Pane, Session, Tab};
        let json = a.take("--json").is_some();
        let source = if a.take("--current").is_some() {
            None
        } else {
            source
        };
        let group = match a.words.first().copied() {
            Some("session") => Some(Session),
            Some("tab") => Some(Tab),
            Some("pane") => Some(Pane),
            _ => None,
        };
        if group.is_some() {
            a.word();
        }
        let verb = a.required("a command; see termy ctl --help")?;
        let mut target = None;
        let op = match (group, verb) {
            (None, "status") => Op::Status,
            (None, "start") => Op::Start,
            (None, "shutdown") => Op::Shutdown,
            (None, "list" | "ls") | (Some(Session), "list" | "ls") => Op::List(group),
            (Some(kind), "list" | "ls") => {
                target = a.target()?;
                Op::List(Some(kind))
            }
            (None, "whoami") => {
                target = a.target()?;
                Op::Whoami
            }
            (None | Some(Session | Tab), "new") | (None | Some(Pane), "split") | (None, "run") => {
                let split = if verb == "split" {
                    a.word().or(Some("right"))
                } else if verb == "run" {
                    a.take("--split")
                } else {
                    None
                };
                let kind = if split.is_some() {
                    Pane
                } else if verb == "run" {
                    Tab
                } else {
                    group.unwrap_or(Session)
                };
                if kind != Session {
                    target = a.target()?;
                }
                let mut open = Open {
                    select: a.take("--no-focus").is_none(),
                    cwd: a.take("--cwd").map(|v| cwd.join(v)),
                    ..Open::default()
                };
                if verb == "new" {
                    open.name = a.word().map(name).transpose()?;
                }
                if let Some(split) = split {
                    open.side = side(split)?;
                    if let Some(value) = a.take("--percent") {
                        open.percent = percent(value)?;
                    }
                }
                if verb == "run" {
                    open.wait = a.take("--wait").is_some();
                    open.keep = true;
                    if a.tail.is_empty() {
                        return Err("run needs -- PROGRAM [ARG ...]".into());
                    }
                }
                if a.tail.first().is_some_and(String::is_empty) {
                    return Err("program must not be empty".into());
                }
                open.command = std::mem::take(&mut a.tail).to_vec();
                if kind == Session && open.cwd.is_none() {
                    open.cwd = Some(cwd.to_owned());
                }
                Op::Create(kind, open)
            }
            (Some(Session | Tab), "switch") | (None | Some(Pane), "focus") => {
                let kind = group.unwrap_or(Pane);
                let step = match a.word() {
                    Some("next") => Step::Next,
                    Some("prev") => Step::Previous,
                    Some(value) if kind == Pane && !value.starts_with('p') => {
                        Step::Toward(side(value)?)
                    }
                    Some(value) => {
                        target = Some(kind.target(value)?);
                        Step::Exact
                    }
                    None => Step::Exact,
                };
                if target.is_none() {
                    target = a.target()?;
                    if matches!(step, Step::Exact) && target.is_none_or(|t| t.kind != kind) {
                        return Err(format!("expected a {} ID, next or prev", kind.name()));
                    }
                }
                Op::Switch(kind, step)
            }
            (Some(Session | Tab), "rename") | (_, "close") => {
                let kind = group.unwrap_or(Pane);
                target = if a.words.len() > usize::from(verb == "rename") {
                    Some(kind.target(a.required("an ID")?)?)
                } else {
                    a.target()?
                };
                if verb == "rename" {
                    Op::Rename(kind, name(a.required("a new name")?)?)
                } else {
                    Op::Close(kind)
                }
            }
            (None | Some(Pane), "resize") => {
                target = a.target()?;
                let axis = match a.take("--axis") {
                    Some("horizontal") => Some(Axis::Row),
                    Some("vertical") => Some(Axis::Column),
                    None => None,
                    _ => return Err("--axis must be horizontal or vertical".into()),
                };
                Op::Resize(axis, percent(a.required("a percentage")?)?)
            }
            (None | Some(Pane), "send") => {
                target = a.target()?;
                let text = if a.take("--stdin").is_some() {
                    None
                } else if let [text] = a.tail {
                    a.tail = &[];
                    Some(text.clone())
                } else {
                    Some(a.required("text or --stdin")?.to_owned())
                };
                Op::Send {
                    text,
                    enter: a.take("--enter").is_some(),
                }
            }
            (None | Some(Pane), "key" | "send-key") => {
                target = a.target()?;
                if a.words.is_empty() {
                    return Err("expected at least one key".into());
                }
                let strokes = a
                    .words
                    .drain(..)
                    .map(Stroke::parse)
                    .collect::<Result<_, _>>()?;
                Op::Key(strokes)
            }
            (None | Some(Pane), "capture") => {
                target = a.target()?;
                let n = a
                    .take("--history")
                    .unwrap_or("0")
                    .parse::<usize>()
                    .ok()
                    .filter(|&n| n <= 100_000)
                    .ok_or("--history must be 0–100000")?;
                Op::Capture(n)
            }
            (None | Some(Pane), "wait") => {
                target = a.target()?;
                let text = if let [text] = a.tail {
                    a.tail = &[];
                    text
                } else {
                    a.required("text to wait for")?
                };
                if text.is_empty() {
                    return Err("wait text must not be empty".into());
                }
                let ms = a
                    .take("--timeout-ms")
                    .unwrap_or("5000")
                    .parse::<u64>()
                    .ok()
                    .filter(|&n| (1..=3_600_000).contains(&n))
                    .ok_or("--timeout-ms must be 1–3600000")?;
                Op::Wait(text.to_owned(), Duration::from_millis(ms))
            }
            _ => return Err(format!("unknown command {verb:?}; see termy ctl --help")),
        };
        a.finish()?;
        Ok(Self {
            source,
            target,
            op,
            json,
        })
    }
}
