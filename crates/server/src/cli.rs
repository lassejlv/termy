use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::AtomicBool;

use crate::command::{INPUT_LIMIT, Kind, Op, Request};
use crate::host;
use crate::local::{self, Mode, Stream};
use crate::output::{Failure, Output, Reply, Result};
use crate::wire::{self, Reader};

const SERVER_HELP: &str = "\
Usage: termy server start [--json]         Start a kept server or reuse the current one
       termy server start --tailscale [--allow-node NODE] [--json]  Share on Linux
       termy server unshare [--json]       Disable sharing without closing sessions
       termy server status [--json]        Show mode, sessions, other clients and sharing
       termy server logs [--follow] [--json]  Read private server lifecycle events
       termy server stop [--yes] [--json]  End every session and stop the server

Plain start opens no window or shell; sharing keeps a running server alive.
Stop refuses if any sessions exist. --yes ends all of them, even detached ones.
Sharing gives shell access as you. Default: your Tailscale user only. --allow-node
instead limits access to one fingerprint from termy remote identity.";

const REMOTE_HELP: &str = "\
Usage: termy remote discover [--json]      List visible Tailscale peers, not services
       termy remote identity [--json]      Show this device's node fingerprint
       termy remote add NAME ADDRESS --fingerprint SHA256 [--json]
       termy remote list [--json]
       termy remote remove NAME [--json]

Use the address and public-key fingerprint from termy server status on the
Linux host. Verify them independently. Use termy ctl --server NAME status
to check a saved server. Remote CLI requires Tailscale on Mac or Linux.";

const HELP: &str = "\
Usage: termy ctl [--server NAME] COMMAND [OPTIONS] [--json]

  status | start | shutdown       Check, start, or terminate the server and all panes
  ls                              List sessions, tabs and panes with stable IDs
  whoami                          Identify the target session, tab and pane
  session list | tab list | pane list
  session new [NAME] | tab new [NAME]    [-- PROGRAM ARG ...]
  session switch ID|next|prev     Change the session shown by the current window
  tab switch ID|next|prev         Select a tab
  session rename [ID] NAME | tab rename [ID] NAME
  session close [ID] | tab close [ID] | pane close [ID]
  split [right|below|left|above] [--percent N] [-- PROGRAM ARG ...]
  focus ID|next|prev|left|right|up|down
  resize PERCENT [--axis horizontal|vertical]   Share of the nearest matching split
  run [--split SIDE] [--wait] -- PROGRAM [ARG ...]   New tab or split; retain output
  send [--enter] TEXT | send [--enter] --stdin     Send literal input
  key KEY ...                     e.g. ctrl+c, up, alt+left, tab, enter, F4
  capture [--history ROWS]        Read screen text and optionally scrollback
  wait TEXT [--timeout-ms MS]     Wait for text on screen or in new output (5000 ms)

Use one target: --session/-s s1, --tab/-t t2 or --pane/-p p3. Inside Termy the
calling pane is the default; --current uses the active window instead. New, split
and run accept --cwd DIR and --no-focus. Use -- before commands or literal flags.
Creation prints an ID; run prints a pane ID. --json also gives the parent IDs.
--server uses only a pinned remote (termy remote --help), never the local host,
caller's pane, cwd or PATH. Start and shutdown are local only.
Ordinary local commands start a missing server, except status, whoami and shutdown.
Automatic hosts stop after 10 seconds without sessions or clients. Start keeps
a new host running. Closing a window detaches; shutdown ends every session.
TERMY_RUNTIME_DIR isolates a server.
Exit: 1 failure, 2 usage, 3 unavailable, 4 not found, 5 timeout, 6 pane exited.
run --wait returns the program's exit status.";

/// Handles the CLI and the detached server before any desktop initialization.
/// Other invocations, including Rune's headless tooling, belong to the app.
pub fn dispatch() -> Option<u8> {
    let mut args = std::env::args_os().skip(1);
    let command = args.next()?;
    match command.to_str()? {
        "--version" | "-V" if args.len() == 0 => {
            println!("termy {}", env!("CARGO_PKG_VERSION"));
            return Some(0);
        }
        local::SERVER_ARG => {
            let mode = match args.next() {
                None => Mode::Automatic,
                Some(arg) if arg == local::PERSISTENT_ARG && args.len() == 0 => Mode::Persistent,
                _ => return Some(2),
            };
            return Some(match host::serve(mode) {
                Ok(()) => 0,
                Err(e) if e.kind() == io::ErrorKind::AddrInUse => 0,
                Err(e) => {
                    eprintln!("termy: server: {e}");
                    1
                }
            });
        }
        "ctl" | "--ctl" | "server" | "remote" => {}
        "connect"
            if args
                .next()
                .is_some_and(|s| !s.as_encoded_bytes().starts_with(b"-")) =>
        {
            eprintln!(
                "termy: remote windows are not supported; use termy ctl --server NAME COMMAND"
            );
            return Some(2);
        }
        _ => return None,
    }
    let Ok(args) = args
        .map(|s| s.into_string())
        .collect::<std::result::Result<Vec<_>, _>>()
    else {
        eprintln!("termy: command arguments must be UTF-8; use send --stdin for bytes");
        return Some(2);
    };
    let mut flags = args.iter().take_while(|s| *s != "--");
    if args.is_empty()
        || args[0] == "help"
        || flags.clone().any(|s| matches!(s.as_str(), "-h" | "--help"))
    {
        let help = if command == "server" {
            SERVER_HELP
        } else if command == "remote" {
            REMOTE_HELP
        } else {
            HELP
        };
        println!("{help}");
        return Some(0);
    }
    let json = flags.any(|s| s == "--json");
    let result = if command == "server" {
        server(&args, json)
    } else if command == "remote" {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            crate::remote::manage(&args, json, REMOTE_HELP).map(|out| Reply::render(Ok(out), json))
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            Err(Failure::invalid("remote CLI requires macOS or Linux"))
        }
    } else {
        request(&args)
    };
    let reply = result.unwrap_or_else(|e| Reply::render(Err(e), json));
    let written = if reply.failed {
        writeln!(io::stderr().lock(), "{}", reply.text)
    } else {
        writeln!(io::stdout().lock(), "{}", reply.text)
    };
    Some(if written.is_err() { 1 } else { reply.exit })
}

fn server(args: &[String], json: bool) -> Result<Reply> {
    let words: Vec<_> = args
        .iter()
        .map(String::as_str)
        .filter(|s| *s != "--json")
        .collect();
    if args.len() != words.len() + usize::from(json) {
        return Err(Failure::invalid(SERVER_HELP));
    }
    match words.as_slice() {
        ["start"] => control(args, None, None),
        #[cfg(target_os = "linux")]
        ["start", "--tailscale"] => sharing(wire::SHARE, None, json),
        #[cfg(target_os = "linux")]
        ["start", "--tailscale", "--allow-node", node] => {
            crate::remote::validate_fingerprint(node)?;
            sharing(wire::SHARE, Some(node), json)
        }
        #[cfg(target_os = "linux")]
        ["unshare"] => sharing(wire::UNSHARE, None, json),
        ["status"] => inspect(json),
        ["logs"] => crate::logs::read(json),
        ["logs", "--follow"] => crate::logs::follow(json),
        ["stop"] => {
            let mut socket = local::connect(None).map_err(unavailable)?;
            wire::send(&mut socket, &[wire::STOP_IF_EMPTY, u8::from(json)])?;
            receive(socket, Vec::new()).map_err(|e| Failure::new("server_unavailable", format!(
                "no reply to guarded stop ({e}); check termy ctl status. Older hosts require termy server stop --yes, which ends all sessions including detached ones"
            )))
        }
        ["stop", "--yes"] => lifecycle_control("shutdown", json),
        _ => Err(Failure::invalid(SERVER_HELP)),
    }
}

#[cfg(target_os = "linux")]
fn sharing(action: u8, node: Option<&str>, json: bool) -> Result<Reply> {
    let start = (action == wire::SHARE).then_some(Mode::Persistent);
    let mut socket = local::connect(start).map_err(unavailable)?;
    let mut buf = vec![action, u8::from(json)];
    if let Some(node) = node {
        wire::text(&mut buf, node);
    }
    wire::send(&mut socket, &buf)?;
    receive(socket, buf).map_err(|_| {
        Failure::new("server_unavailable", "no reply to sharing request; check termy server status. Older hosts cannot share; your sessions have not been replaced")
    })
}

fn inspect(json: bool) -> Result<Reply> {
    let mut socket = match local::connect(None) {
        Ok(socket) => socket,
        Err(e) if local::absent(&e) => {
            return Ok(Reply::render(Ok(Output::server_status(None, None)), json));
        }
        Err(e) => return Err(e.into()),
    };
    wire::send(&mut socket, &[wire::SERVER_STATUS, u8::from(json)])?;
    match receive(socket, Vec::new()) {
        Err(e) if local::retired(&e) => lifecycle_control("status", json),
        other => Ok(other?),
    }
}

fn lifecycle_control(verb: &str, json: bool) -> Result<Reply> {
    let mut args = vec![verb.to_owned()];
    if json {
        args.push("--json".into());
    }
    control(&args, None, None)
}

fn unavailable(error: io::Error) -> Failure {
    if local::absent(&error) {
        Failure::new(
            "server_unavailable",
            "no server; open Termy or run termy server start",
        )
    } else {
        error.into()
    }
}

fn request(args: &[String]) -> Result<Reply> {
    if args
        .iter()
        .take_while(|s| *s != "--")
        .any(|s| s == "--server" || s.starts_with("--server="))
    {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        return crate::remote::control(args);
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        return Err(Failure::invalid("remote CLI requires macOS or Linux"));
    }
    let source = std::env::var("TERMY_PANE")
        .ok()
        .and_then(|s| Kind::Pane.target(&s).ok())
        .map(|p| p.id);
    control(args, source, Some(Mode::Automatic))
}

pub(crate) fn control(args: &[String], source: Option<u32>, start: Option<Mode>) -> Result<Reply> {
    let directory = std::env::current_dir().ok();
    let cwd = directory
        .as_deref()
        .and_then(Path::to_str)
        .unwrap_or_default();
    let req = Request::parse(args, Path::new(cwd), source).map_err(Failure::invalid)?;
    if let Op::Create(_, open) = &req.op
        && let Some(path) = &open.cwd
        && (!path.is_absolute() || !path.is_dir())
    {
        return Err(Failure::invalid(format!(
            "not a directory: {}",
            path.display()
        )));
    }
    let mut buf = vec![wire::CONTROL];
    wire::number(&mut buf, source.unwrap_or(0));
    wire::text(&mut buf, cwd);
    wire::args(&mut buf, args);
    if let Op::Create(_, open) = &req.op {
        wire::command_path(&mut buf, &open.command);
    }
    append_input(&req, args.len(), &mut buf)?;
    let start = match req.op {
        Op::Start => Some(Mode::Persistent),
        Op::Status | Op::Shutdown | Op::Whoami => None,
        _ => start,
    };
    let mut socket = match local::connect(start) {
        Ok(s) => s,
        Err(e) if matches!(req.op, Op::Status) && local::absent(&e) => {
            return Ok(Reply::render(Ok(Output::status(false)), req.json));
        }
        Err(e) => return Err(unavailable(e)),
    };
    wire::send(&mut socket, &buf)?;
    if req.waits() {
        local::streaming(&socket)?;
    }
    Ok(receive(socket, buf)?)
}

pub(crate) fn append_input(req: &Request, argc: usize, buf: &mut Vec<u8>) -> Result<()> {
    if matches!(req.op, Op::Send { text: None, .. }) {
        let read = io::stdin()
            .take((INPUT_LIMIT + 1) as u64)
            .read_to_end(buf)?;
        if read > INPUT_LIMIT {
            return Err(Failure::invalid("input exceeds 1 MiB"));
        }
    }
    if argc > 4096 || buf.len() > wire::REQUEST_LIMIT {
        return Err(Failure::invalid("request exceeds 4096 arguments or 2 MiB"));
    }
    Ok(())
}

fn receive(mut socket: Stream, mut buf: Vec<u8>) -> io::Result<Reply> {
    let mut status = [0; 2];
    socket.read_exact(&mut status)?;
    wire::receive(socket, &mut buf, wire::REPLY_LIMIT)?;
    Ok(Reply {
        failed: status[0] != 0,
        exit: status[1],
        text: String::from_utf8(buf).map_err(|_| wire::invalid())?,
    })
}

pub fn handle(mut socket: Stream, mut reader: Reader<'_>, server: &host::Server) -> io::Result<()> {
    let source = reader.number()?;
    let cwd = Path::new(reader.text()?);
    let args = reader.args()?;
    let mut req =
        Request::parse(&args, cwd, (source != 0).then_some(source)).map_err(|_| wire::invalid())?;
    if let Op::Create(_, open) = &mut req.op {
        open.search_path = reader.command_path(&open.command)?;
    }
    let json = req.json;
    if matches!(req.op, Op::Shutdown) {
        reader.end()?;
        return server.shutdown(socket, json, host::Shutdown::Confirmed);
    }
    let cancelled = AtomicBool::new(false);
    if !req.waits() {
        let result = server.execute(req, reader.0, &cancelled, None);
        return respond(&mut socket, Reply::render(result, json));
    }
    local::streaming(&socket)?;
    let mut monitor = socket.try_clone()?;
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("termy-cancel".into())
            .spawn_scoped(scope, || {
                let _ = monitor.read(&mut [0]);
                server.cancel(&cancelled);
            })?;
        let result = server.execute(req, reader.0, &cancelled, None);
        let written = respond(&mut socket, Reply::render(result, json));
        local::disconnect(&socket);
        written
    })
}

pub fn respond(socket: &mut Stream, reply: Reply) -> io::Result<()> {
    socket.write_all(&[u8::from(reply.failed), reply.exit])?;
    wire::send(socket, reply.text.as_bytes())
}
