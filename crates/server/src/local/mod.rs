//! The server is the installed executable in a non-windowed mode. Never start a
//! replacement for a listener that responded with a different protocol or a timeout.

use std::io::{self, Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use crate::wire::MAGIC;

#[cfg(unix)]
pub mod private;
#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as platform;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as platform;

pub use platform::{Listener, Stream};

pub const SERVER_ARG: &str = "--termy-server";
pub const PERSISTENT_ARG: &str = "--persistent";
pub const TIMEOUT: Duration = Duration::from_secs(10);
const READY: &[u8] = b"ready\n";
const START_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Automatic,
    Persistent,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Inspect,
    Create,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Automatic => "auto",
            Self::Persistent => "kept",
        }
    }
}

pub fn absent(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
    )
}

pub fn resource_limit(err: &io::Error) -> bool {
    if matches!(
        err.kind(),
        io::ErrorKind::OutOfMemory | io::ErrorKind::WouldBlock
    ) {
        return true;
    }
    #[cfg(unix)]
    const LIMITS: &[i32] = &[23, 24];
    #[cfg(windows)]
    const LIMITS: &[i32] = &[4, 8, 1450];
    err.raw_os_error()
        .is_some_and(|code| LIMITS.contains(&code))
}

pub fn connect(start: Option<Mode>) -> io::Result<Stream> {
    match open(start) {
        Err(e) if start.is_some() && retired(&e) => open(start),
        result => result,
    }
}

pub fn retired(error: &io::Error) -> bool {
    use io::ErrorKind::{BrokenPipe, ConnectionAborted, ConnectionReset, UnexpectedEof};

    absent(error)
        || matches!(
            error.kind(),
            BrokenPipe | ConnectionAborted | ConnectionReset | UnexpectedEof
        )
}

fn open(start: Option<Mode>) -> io::Result<Stream> {
    let mut stream = match (start, platform::connect()) {
        (Some(mode), Err(e)) if absent(&e) => launch(mode)?,
        (_, other) => other?,
    };
    platform::timeout(&stream, Some(TIMEOUT))?;
    check_version(&mut stream)?;
    stream.write_all(MAGIC).map_err(io::Error::other)?;
    Ok(stream)
}

fn launch(mode: Mode) -> io::Result<Stream> {
    let mut command = Command::new(std::env::current_exe()?);
    command
        .arg(SERVER_ARG)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if mode == Mode::Persistent {
        command.arg(PERSISTENT_ARG);
    }
    platform::detach(&mut command);
    let mut child = command.spawn()?;
    let mut pipe = child.stdout.take().expect("piped server stdout");
    let (notify, ready) = mpsc::channel();
    std::thread::Builder::new()
        .name("termy-server-wait".into())
        .spawn(move || {
            let mut ack = [0; READY.len()];
            let bound = pipe.read_exact(&mut ack).is_ok() && ack == READY;
            drop(pipe);
            if bound {
                let _ = notify.send(true);
            }
            let status = child.wait();
            if !bound {
                let _ = notify.send(status.is_ok_and(|s| s.success()));
            }
        })?;
    if ready.recv_timeout(START_TIMEOUT) != Ok(true) {
        return Err(io::Error::other("could not start local server"));
    }
    platform::connect()
}

pub fn report_bound() -> io::Result<()> {
    let mut pipe = io::stdout().lock();
    pipe.write_all(READY)?;
    pipe.flush()
}

pub fn accept(stream: &mut Stream) -> io::Result<()> {
    platform::timeout(stream, Some(TIMEOUT))?;
    stream.write_all(MAGIC)?;
    check_version(stream)
}

fn check_version(stream: &mut Stream) -> io::Result<()> {
    let mut bytes = [0; MAGIC.len()];
    stream.read_exact(&mut bytes[..1])?;
    stream
        .read_exact(&mut bytes[1..])
        .map_err(|e| io::Error::other(format!("incomplete Termy server greeting: {e}")))?;
    if bytes != MAGIC {
        return Err(io::Error::other("incompatible Termy server protocol"));
    }
    Ok(())
}

pub fn streaming(stream: &Stream) -> io::Result<()> {
    platform::timeout(stream, None)
}

pub fn disconnect(stream: &Stream) {
    platform::disconnect(stream);
}

#[cfg(unix)]
pub use unix::wake_listener;
#[cfg(windows)]
pub fn wake_listener(_: &()) -> io::Result<()> {
    platform::connect().map(drop)
}
