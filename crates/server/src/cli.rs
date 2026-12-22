use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::AtomicBool;

use crate::command::{INPUT_LIMIT, Kind, Op, Request};
use crate::host;
use crate::identity;
use crate::local::{self, Mode, Stream};
use crate::output::{Failure, Output, Reply, Result};
use crate::wire::{self, Reader};

const SERVER_HELP: &str = "\
Usage: termy server start [--json]         Start a kept server or reuse the current one
       termy server status [--json]        Show version, mode, sessions and clients
       termy server logs [--follow] [--json]  Read private server lifecycle events
       termy server stop [--yes] [--json]  End every session and stop the server

Start opens no window or shell and never changes a running server's lifetime.
Stop refuses if any sessions exist. --yes ends all of them, even detached ones.";

const HELP: &str = "\
Usage: termy ctl COMMAND [OPTIONS] [--json]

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
Ordinary commands start a missing server, except status, whoami and shutdown.
Automatic hosts stop after 10 seconds without sessions or clients. Start keeps
a new host running. Closing a window detaches; shutdown ends every session.
TERMY_RUNTIME_DIR isolates a server.
Exit: 1 failure, 2 usage, 3 unavailable, 4 not found, 5 timeout, 6 pane exited.
run --wait returns the program's exit status.";

/// Handles the local CLI and the detached server before any desktop initialization.
/// Other invocations, including Rune's headless tooling, belong to the app.
pub fn dispatch() -> Option<u8> {
    // pinned before an update can replace the executable under a host
    identity::build();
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
        "ctl" | "--ctl" | "server" => {}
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
        } else {
            HELP
        };
        println!("{help}");
        return Some(0);
    }
    let json = flags.any(|s| s == "--json");
    let result = if command == "server" {
        server(&args, json)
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
        ["status"] => inspect(json).map(|reply| warn(reply, json)),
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

fn inspect(json: bool) -> Result<Reply> {
    let mut socket = match local::connect(None) {
        Ok(socket) => socket,
        Err(e) if local::absent(&e) => {
            return Ok(Reply::render(Ok(Output::server_status(None)), json));
        }
        Err(e) => return Err(e.into()),
    };
    wire::send(&mut socket, &[wire::SERVER_STATUS, u8::from(json)])?;
    match receive(socket, Vec::new()) {
        Err(e) if local::retired(&e) => lifecycle_control("status", json),
        other => Ok(other?),
    }
}

/// add a stale host warning to the plain status, json readers compare `version` and `build`
fn warn(mut reply: Reply, json: bool) -> Reply {
    if !json
        && !reply.failed
        && let Some(warning) = stale_host()
    {
        reply.text.push_str("\nwarning: ");
        reply.text.push_str(&warning);
    }
    reply
}

/**
 * check whether the running host is another termy than this process
 *
 * @returns what to tell the person, none when the host runs this termy, none runs or it
 * can't be asked
 */
pub fn stale_host() -> Option<String> {
    let reply = inspect(true).ok().filter(|reply| !reply.failed)?;
    let mismatch = identity::compare(&reply.text, identity::VERSION, identity::build())?;
    Some(mismatch.message(identity::field(&reply.text, "pid")?))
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
    let source = std::env::var("TERMY_PANE")
        .ok()
        .and_then(|s| Kind::Pane.target(&s).ok())
        .map(|p| p.id);
    control(args, source, Some(Mode::Automatic))
}

pub fn session_list_json() -> std::result::Result<String, String> {
    let args = ["session", "list", "--json"].map(String::from);
    let reply = control(&args, None, None).map_err(|e| e.message)?;
    if reply.failed {
        Err(reply.text)
    } else {
        Ok(reply.text)
    }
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
    if matches!(req.op, Op::Send { text: None, .. }) {
        let read = io::stdin()
            .take((INPUT_LIMIT + 1) as u64)
            .read_to_end(&mut buf)?;
        if read > INPUT_LIMIT {
            return Err(Failure::invalid("input exceeds 1 MiB"));
        }
    }
    if args.len() > 4096 || buf.len() > wire::REQUEST_LIMIT {
        return Err(Failure::invalid("request exceeds 4096 arguments or 2 MiB"));
    }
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
        let result = server.execute(req, reader.0, &cancelled);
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
        let result = server.execute(req, reader.0, &cancelled);
        let written = respond(&mut socket, Reply::render(result, json));
        local::disconnect(&socket);
        written
    })
}

pub fn respond(socket: &mut Stream, reply: Reply) -> io::Result<()> {
    socket.write_all(&[u8::from(reply.failed), reply.exit])?;
    wire::send(socket, reply.text.as_bytes())
}
