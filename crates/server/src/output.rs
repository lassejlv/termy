use std::fmt::Write;
use std::io;
use std::process::ExitStatus;

use termy_engine::{CellFlags, Terminal};

use crate::command::Kind;
use crate::layout::{Axis, Node};
use crate::model::{Place, Tab, World};
use crate::wire;

pub fn quote(value: &str) -> String {
    let mut s = String::with_capacity(value.len() + 2);
    s.push('"');
    for c in value.chars() {
        match c {
            '"' => s.push_str("\\\""),
            '\\' => s.push_str("\\\\"),
            '\n' => s.push_str("\\n"),
            '\r' => s.push_str("\\r"),
            '\t' => s.push_str("\\t"),
            c if c.is_control() => {
                let _ = write!(s, "\\u{:04x}", c as u32);
            }
            _ => s.push(c),
        }
    }
    s.push('"');
    s
}

#[derive(Debug)]
pub struct Failure {
    pub code: &'static str,
    pub message: String,
}

impl Failure {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new("invalid_argument", message)
    }

    pub fn missing(message: impl Into<String>) -> Self {
        Self::new("not_found", message)
    }
}

impl From<io::Error> for Failure {
    fn from(err: io::Error) -> Self {
        Self::new("server_unavailable", err.to_string())
    }
}

pub struct Output {
    pub plain: String,
    pub json: String,
    pub exit: u8,
}

pub struct Sharing {
    pub address: String,
    pub pin: String,
    pub port: u16,
    pub policy: &'static str,
    pub available: bool,
}

impl Output {
    pub fn new(plain: impl Into<String>, json: String) -> Self {
        Self {
            plain: plain.into(),
            json,
            exit: 0,
        }
    }

    pub fn status(running: bool) -> Self {
        let (pid, version) = if running {
            (
                std::process::id().to_string(),
                termy_engine::SNAPSHOT_VERSION.to_string(),
            )
        } else {
            ("null".into(), "null".into())
        };
        let viewer = if running && cfg!(target_os = "linux") {
            r#","view_protocol":"termy-view/1""#
        } else {
            ""
        };
        Self::new(
            if running { "running" } else { "stopped" },
            format!(r#"{{"running":{running},"pid":{pid},"snapshot_version":{version}{viewer}}}"#),
        )
    }

    pub fn server_status(world: Option<&World>, sharing: Option<&Sharing>) -> Self {
        let sessions = world.map_or(0, |w| w.sessions.len());
        let detached = world.map_or(0, |w| {
            w.sessions.iter().filter(|s| s.viewer.is_none()).count()
        });
        let clients = world.map_or(0, |w| w.clients - 1);
        let mode = world.map(|w| w.mode.as_str());
        let mut status = Self::status(world.is_some());
        if let Some(mode) = mode {
            let _ = write!(status.plain, " (pid {})\nmode: {mode}", std::process::id());
        }
        let _ = write!(
            status.plain,
            "\nsessions: {sessions} ({detached} detached)\nclients: {clients}"
        );
        let mode = mode.map_or_else(|| "null".into(), quote);
        status.json.pop();
        let _ = write!(
            status.json,
            r#","mode":{mode},"sessions":{sessions},"detached":{detached},"clients":{clients}"#
        );
        if let Some(Sharing {
            address,
            pin,
            port,
            policy,
            available,
        }) = sharing
        {
            let _ = write!(status.plain, "\nsharing: Tailscale ({policy}, TCP {port})");
            if *available {
                let _ = write!(
                    status.plain,
                    "\nVerify on the client: termy remote add build {address} --fingerprint {pin}"
                );
            } else {
                status
                    .plain
                    .push_str("\nunavailable; check Tailscale or run termy server unshare");
            }
            let _ = write!(
                status.json,
                r#","sharing":"tailscale","address":{},"port":{port},"fingerprint":"{pin}","policy":"{policy}","available":{available}}}"#,
                quote(address)
            );
        } else {
            status.plain.push_str("\nsharing: local only");
            status.json.push_str(r#","sharing":"local"}"#);
        }
        status
    }

    pub fn done() -> Self {
        Self::new("ok", "{}".into())
    }
}

pub type Result<T> = std::result::Result<T, Failure>;

pub fn exit_code(status: ExitStatus) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return 128 + signal;
        }
    }
    status.code().unwrap_or(1)
}

pub struct Reply {
    pub failed: bool,
    pub exit: u8,
    pub text: String,
}

impl Reply {
    pub fn render(result: Result<Output>, json: bool) -> Self {
        let (failed, exit, text) = match result {
            Ok(output) => {
                let text = if json {
                    format!(
                        r#"{{"schema_version":1,"ok":true,"result":{}}}"#,
                        output.json
                    )
                } else {
                    output.plain
                };
                (false, output.exit, text)
            }
            Err(Failure { code, message }) => {
                let status = match code {
                    "invalid_argument" => 2,
                    "server_unavailable" => 3,
                    "not_found" => 4,
                    "timeout" => 5,
                    "exited" => 6,
                    _ => 1,
                };
                let text = if json {
                    format!(
                        r#"{{"schema_version":1,"ok":false,"error":{{"code":"{code}","message":{}}}}}"#,
                        quote(&message)
                    )
                } else {
                    format!("termy: {message}")
                };
                (true, status, text)
            }
        };
        if text.len() > wire::REPLY_LIMIT {
            return Self::render(
                Err(Failure::new(
                    "too_large",
                    "output exceeds 32 MiB; request less history",
                )),
                json,
            );
        }
        Self { failed, exit, text }
    }
}

pub fn capture(t: &Terminal, history: usize) -> Result<String> {
    let range = t.lines();
    let start = t
        .viewport_line(0)
        .saturating_sub(history as u64)
        .max(range.start);
    let mut out = String::new();
    for line in start..range.end {
        let Some(row) = t.line_row(line) else {
            continue;
        };
        let begin = out.len();
        for cell in row.cells() {
            if cell
                .flags()
                .intersects(CellFlags::WIDE_SPACER.union(CellFlags::WRAP_SPACER))
            {
                continue;
            }
            if let Some(cluster) = t.grapheme(cell) {
                out.push_str(cluster);
            } else {
                out.push(cell.char().unwrap_or(' '));
            }
        }
        if !row.wrapped() {
            out.truncate(begin + out[begin..].trim_end_matches(' ').len());
            out.push('\n');
        }
        if out.len() > wire::REPLY_LIMIT {
            return Err(Failure::new(
                "too_large",
                "capture exceeds 32 MiB; request less history",
            ));
        }
    }
    out.truncate(out.trim_end_matches('\n').len());
    Ok(out)
}

fn tree(node: &Node) -> String {
    match node {
        Node::Pane(id) => format!(r#""p{id}""#),
        Node::Split {
            axis,
            ratio,
            children,
        } => {
            let direction = match axis {
                Axis::Row => "horizontal",
                Axis::Column => "vertical",
            };
            format!(
                r#"{{"axis":"{direction}","ratio":{ratio},"children":[{},{}]}}"#,
                tree(&children[0]),
                tree(&children[1])
            )
        }
    }
}

impl World {
    pub fn identity(&self, at: Place, kind: Kind) -> Output {
        let s = self.sessions[at.session].id;
        let t = self.sessions[at.session].tabs[at.tab].id;
        let p = at.pane;
        let id = match kind {
            Kind::Session => format!("s{s}"),
            Kind::Tab => format!("t{t}"),
            Kind::Pane => format!("p{p}"),
        };
        Output::new(
            id.clone(),
            format!(r#"{{"id":"{id}","session":"s{s}","tab":"t{t}","pane":"p{p}"}}"#),
        )
    }

    pub fn sessions_output(&self, detailed: bool) -> Output {
        let mut plain = String::new();
        let mut entries = Vec::new();
        for s in &self.sessions {
            let active = self.active == s.id;
            let attached = s.viewer.is_some();
            let _ = writeln!(plain, "s{} {} {}", s.id, marker(active), s.name);
            let mut entry = format!(
                r#""id":"s{}","name":{},"active":{active},"attached":{attached},"tab":"t{}""#,
                s.id,
                quote(&s.name),
                s.tabs[s.active].id
            );
            if detailed {
                let tabs = self.tabs_output(s.id, &s.tabs, s.active, true);
                let _ = write!(entry, r#","tabs":{}"#, tabs.json);
                plain.push_str(&tabs.plain);
            }
            entries.push(format!("{{{entry}}}"));
        }
        Output::new(plain.trim_end(), format!("[{}]", entries.join(",")))
    }

    pub fn tabs_output(&self, session: u32, tabs: &[Tab], active: usize, detailed: bool) -> Output {
        let mut plain = String::new();
        let mut entries = Vec::new();
        for (index, tab) in tabs.iter().enumerate() {
            let id = tab.id;
            let name = tab.name.as_deref().unwrap_or_default();
            let selected = index == active;
            let indent = if detailed { "  " } else { "" };
            let _ = writeln!(plain, "{indent}t{id} {} {name}", marker(selected));
            let mut entry = format!(
                r#""id":"t{id}","session":"s{session}","name":{},"active":{selected},"pane":"p{}","layout":{}"#,
                quote(name),
                tab.focus,
                tree(&tab.root)
            );
            if detailed {
                let panes = self.panes_output(tab, "    ");
                let _ = write!(entry, r#","panes":{}"#, panes.json);
                plain.push_str(&panes.plain);
                plain.push('\n');
            }
            entries.push(format!("{{{entry}}}"));
        }
        if !detailed {
            plain.truncate(plain.trim_end().len());
        }
        Output::new(plain, format!("[{}]", entries.join(",")))
    }

    pub fn panes_output(&self, tab: &Tab, indent: &str) -> Output {
        let mut plain = String::new();
        let mut entries = Vec::new();
        for id in tab.panes() {
            let pane = &self.panes[&id];
            let pid = pane.process.pid();
            let focused = id == tab.focus;
            let cwd = pane
                .directory()
                .map(|path| quote(&path.to_string_lossy()))
                .unwrap_or_else(|| "null".into());
            let exit = pane.process.exit_status();
            let code = exit.map_or_else(|| "null".into(), |status| exit_code(status).to_string());
            pane.process.with_terminal(|t| {
                let (cols, rows) = (t.cols(), t.rows());
                let title = t.title();
                let state = if exit.is_some() { "exited" } else { "running" };
                let _ = writeln!(plain, "{indent}p{id} {} {cols}x{rows} pid={pid} {state} {}", marker(focused), title.escape_debug());
                entries.push(format!(r#"{{"id":"p{id}","session":"s{}","tab":"t{}","focused":{focused},"pid":{pid},"cols":{cols},"rows":{rows},"title":{},"cwd":{cwd},"exited":{},"exit_code":{code}}}"#,
                    pane.session, pane.tab, quote(title), exit.is_some()));
            });
        }
        Output::new(plain.trim_end(), format!("[{}]", entries.join(",")))
    }
}

fn marker(selected: bool) -> char {
    if selected { '*' } else { ' ' }
}
