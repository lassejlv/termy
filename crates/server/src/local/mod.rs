//! The server is the installed executable in a non-windowed mode. Never start a
//! replacement for a listener that responded with a different protocol or a timeout.

use std::io::{self, Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::wire::MAGIC;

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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Automatic,
    Persistent,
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
    use io::ErrorKind::{BrokenPipe, ConnectionAborted, ConnectionReset, UnexpectedEof};

    match open(start) {
        Err(e)
            if matches!(
                e.kind(),
                BrokenPipe | ConnectionAborted | ConnectionReset | UnexpectedEof
            ) =>
        {
            open(start)
        }
        result => result,
    }
}

fn open(start: Option<Mode>) -> io::Result<Stream> {
    let mut stream = match (start, platform::connect()) {
        (Some(mode), Err(e)) if absent(&e) => launch(mode)?,
        (_, other) => other?,
    };
    handshake(&mut stream)?;
    Ok(stream)
}

struct Startup {
    deadline: Instant,
    delay: Duration,
}

impl Startup {
    fn new() -> Self {
        Self {
            deadline: Instant::now() + Duration::from_secs(5),
            delay: Duration::from_millis(2),
        }
    }

    fn retry(&mut self) -> bool {
        if Instant::now() >= self.deadline {
            return false;
        }
        std::thread::sleep(self.delay);
        self.delay = (self.delay * 2).min(Duration::from_millis(50));
        true
    }
}

fn launch(mode: Mode) -> io::Result<Stream> {
    let mut command = Command::new(std::env::current_exe()?);
    command
        .arg(SERVER_ARG)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if mode == Mode::Persistent {
        command.arg(PERSISTENT_ARG);
    }
    platform::detach(&mut command);
    let mut child = command.spawn()?;
    let mut startup = Startup::new();
    loop {
        match platform::connect() {
            Ok(stream) => {
                let _ = std::thread::Builder::new()
                    .name("termy-server-wait".into())
                    .spawn(move || {
                        let _ = child.wait();
                    });
                return Ok(stream);
            }
            Err(e) if absent(&e) => {
                if child.try_wait()?.is_some_and(|status| !status.success()) || !startup.retry() {
                    return Err(io::Error::other(format!(
                        "could not start local server: {e}"
                    )));
                }
            }
            Err(e) => return Err(e),
        }
    }
}

pub fn handshake(stream: &mut Stream) -> io::Result<()> {
    platform::timeout(stream, Some(TIMEOUT))?;
    stream.write_all(MAGIC)?;
    let mut bytes = [0; MAGIC.len()];
    stream.read_exact(&mut bytes)?;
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

pub fn wake_listener() -> io::Result<()> {
    platform::connect().map(drop)
}
