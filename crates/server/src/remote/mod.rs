mod profiles;
mod protocol;
#[cfg(target_os = "linux")]
pub(crate) mod sharing;
mod stream;
mod tailscale;
mod tls;
pub(crate) mod view;

use std::io::{Read, Write};
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use aws_lc_rs::digest;

pub(crate) use self::profiles::Profile;
pub(crate) use self::profiles::validate_alias;
use self::tailscale::Network;
use crate::cli;
use crate::command::{Op, Open};
use crate::output::{Failure, Output, Reply, Result};
use crate::wire;

const PORT: u16 = 43721;

#[derive(Debug)]
enum ConnectError {
    Unavailable(Failure),
    Refused(&'static str),
}

impl From<Failure> for ConnectError {
    fn from(error: Failure) -> Self {
        Self::Unavailable(error)
    }
}

impl From<std::io::Error> for ConnectError {
    fn from(error: std::io::Error) -> Self {
        Self::Unavailable(error.into())
    }
}

impl From<ConnectError> for Failure {
    fn from(error: ConnectError) -> Self {
        match error {
            ConnectError::Unavailable(e) => e,
            ConnectError::Refused(message) => unavailable(message),
        }
    }
}

fn unavailable(message: &'static str) -> Failure {
    Failure::new("server_unavailable", message)
}

fn fingerprint(bytes: &[u8]) -> String {
    let hash = digest::digest(&digest::SHA256, bytes);
    let mut out = String::from("sha256:");
    for byte in hash.as_ref() {
        use std::fmt::Write;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

pub(crate) fn validate_fingerprint(value: &str) -> Result<()> {
    if !value.strip_prefix("sha256:").is_some_and(|v| {
        v.len() == 64
            && v.bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    }) {
        return Err(Failure::invalid(
            "expected sha256: followed by 64 lowercase hex digits",
        ));
    }
    Ok(())
}

pub(crate) fn manage(args: &[String], json: bool, help: &'static str) -> Result<Output> {
    let words: Vec<_> = args
        .iter()
        .map(String::as_str)
        .filter(|v| *v != "--json")
        .collect();
    if args.len() != words.len() + usize::from(json) {
        return Err(Failure::invalid(help));
    }
    match words.as_slice() {
        ["list" | "ls"] => profiles::list(),
        ["remove", name] => profiles::remove(name),
        ["discover"] => {
            let net = Network::read()?;
            let mut lines = Vec::new();
            let mut peers = Vec::new();
            for peer in net.visible() {
                let ip = peer.address()?;
                let dns = peer.dns();
                let online = peer.online;
                let state = if online { "online" } else { "offline" };
                lines.push(format!("{ip}\t{state}\t{dns}"));
                peers.push(format!(
                    r#"{{"ip":"{ip}","name":"{dns}","online":{online}}}"#
                ));
            }
            Ok(Output::new(
                lines.join("\n"),
                format!("[{}]", peers.join(",")),
            ))
        }
        ["identity"] => {
            let node = Network::read()?.local.node();
            Ok(Output::new(&node, format!(r#"{{"node":"{node}"}}"#)))
        }
        ["add", name, address, "--fingerprint", pin] => {
            profiles::validate_alias(name)?;
            validate_fingerprint(pin)?;
            let net = Network::read()?;
            let device = net.resolve(address)?;
            let profile = Profile::new(device, address, pin)?;
            let reply = exchange(&profile, &protocol::status(), &Op::Status)?;
            if reply.failed || reply.exit != 0 || reply.text != "running" {
                return Err(unavailable("remote did not confirm authenticated status"));
            }
            profile.save(name)?;
            Ok(Output::new(*name, format!(r#"{{"name":"{name}"}}"#)))
        }
        _ => Err(Failure::invalid(help)),
    }
}

pub(crate) fn control(args: &[String]) -> Result<Reply> {
    let (name, args) = match args {
        [flag, name, args @ ..] if flag == "--server" => (name.as_str(), args),
        [flag, args @ ..] if flag.starts_with("--server=") => (&flag["--server=".len()..], args),
        _ => return Err(Failure::invalid("use termy ctl --server NAME COMMAND")),
    };
    profiles::validate_alias(name)?;
    let (req, mut frame) = protocol::encode(args)?;
    let profile = Profile::load(name)?;
    cli::append_input(&req, args.len(), &mut frame)?;
    exchange(&profile, &frame, &req.op)
}

fn connect(
    profile: &Profile,
    protocol: &[u8],
) -> std::result::Result<(tls::ClientStream, tailscale::Identity, String), ConnectError> {
    let net = Network::read()?;
    let peer = profile.resolve(&net)?;
    let dest = SocketAddr::new(peer.address()?, PORT);
    let source = net.local.source_for(dest.ip())?;
    let socket = tls::socket(SocketAddr::new(source, 0))
        .map_err(|_| unavailable("could not bind the local Tailscale interface"))?;
    socket
        .connect_timeout(&dest.into(), Duration::from_secs(5))
        .map_err(|_| unavailable("remote unreachable; check sharing and Tailscale grants"))?;
    let tcp = socket.into();
    let stream = tls::connect_for(tcp, &profile.pin, protocol)?;
    let tcp = &stream.sock.tcp;
    let deadline = Instant::now() + Duration::from_secs(3);
    let current = Network::read_by(deadline)?;
    if tcp.local_addr()?.ip() != source
        || tcp.peer_addr()? != dest
        || current.local.source_for(dest.ip())? != source
        || net.local.node() != current.local.node()
    {
        return Err(ConnectError::Refused("Tailscale connection changed"));
    }
    let identity = profile
        .resolve(&current)?
        .peer_identity(tcp.peer_addr()?, deadline)?;
    Ok((stream, identity, current.local.node()))
}

fn exchange(profile: &Profile, request: &[u8], operation: &Op) -> Result<Reply> {
    let (mut stream, ..) = connect(profile, tls::ALPN)?;
    stream.sock.start_frame();
    wire::send(&mut stream, request)?;
    stream.flush()?;
    stream.sock.wait(match operation {
        Op::Wait(_, limit) => Some(*limit),
        Op::Create(_, Open { wait: true, .. }) => None,
        _ => Some(Duration::ZERO),
    });
    let mut status = [0; 2];
    stream
        .read_exact(&mut status[..1])
        .map_err(|_| unavailable("remote disconnected; outcome unknown, check before retrying"))?;
    stream.sock.start_frame();
    stream.read_exact(&mut status[1..])?;
    let mut buf = Vec::new();
    wire::receive(stream, &mut buf, wire::REPLY_LIMIT)
        .map_err(|_| unavailable("invalid or incomplete remote reply"))?;
    let text = String::from_utf8(buf).map_err(|_| unavailable("invalid remote reply"))?;
    if status[0] > 1
        || status[0] == 1 && status[1] == 0
        || text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
    {
        return Err(unavailable("invalid remote reply"));
    }
    Ok(Reply {
        failed: status[0] == 1,
        exit: status[1],
        text,
    })
}
