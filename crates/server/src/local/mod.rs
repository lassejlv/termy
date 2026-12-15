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
pub const TIMEOUT: Duration = Duration::from_secs(10);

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

pub fn connect(start: bool) -> io::Result<Stream> {
    let mut stream = match platform::connect() {
        Err(e) if start && absent(&e) => launch()?,
        other => other?,
    };
    platform::timeout(&stream, Some(TIMEOUT))?;
    stream.write_all(MAGIC)?;
    check_version(&mut stream)?;
    Ok(stream)
}

fn launch() -> io::Result<Stream> {
    let mut command = Command::new(std::env::current_exe()?);
    command
        .arg(SERVER_ARG)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    platform::detach(&mut command);
    let mut child = command.spawn()?;
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut delay = Duration::from_millis(2);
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
                if child.try_wait()?.is_some_and(|status| !status.success())
                    || Instant::now() >= deadline
                {
                    return Err(io::Error::other(format!(
                        "could not start local server: {e}"
                    )));
                }
            }
            Err(e) => return Err(e),
        }
        std::thread::sleep(delay);
        delay = (delay * 2).min(Duration::from_millis(50));
    }
}

pub fn accept(stream: &mut Stream) -> io::Result<()> {
    platform::timeout(stream, Some(TIMEOUT))?;
    stream.write_all(MAGIC)?;
    check_version(stream)
}

fn check_version(stream: &mut Stream) -> io::Result<()> {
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
