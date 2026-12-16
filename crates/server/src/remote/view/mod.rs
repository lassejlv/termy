use std::io;

use crate::wire::{self, Reader};

mod client;
mod frames;
#[cfg(target_os = "linux")]
mod host;

pub(crate) use client::run;
#[cfg(target_os = "linux")]
pub(super) use host::serve;

const NEW: u8 = 1;
const EXACT: u8 = 2;
const RESUME: u8 = 3;
const ACCEPTED: u8 = 0;
const MISSING: u8 = 1;
const BUSY: u8 = 2;
const RESTARTED: u8 = 3;
const LIMIT: u8 = 4;
const FAILED: u8 = 5;
const DRAINING: u8 = 6;
const FULL: u8 = 7;
const HELLO_LIMIT: usize = 1 + 16 + 4 + 16;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
struct Attachment {
    instance: [u8; 16],
    session: u32,
    owner: [u8; 16],
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Request {
    New((u16, u16)),
    Exact(u32),
    Resume(Attachment),
}

#[cfg(target_os = "linux")]
pub(crate) fn grid(packed: u32) -> io::Result<(u16, u16)> {
    let (cols, rows) = (packed as u16, (packed >> 16) as u16);
    if !(1..=2048).contains(&cols)
        || !(1..=2048).contains(&rows)
        || usize::from(cols) * usize::from(rows) > 256 * 1024
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unsupported remote terminal size",
        ));
    }
    Ok((cols, rows))
}

fn id(r: &mut Reader<'_>) -> io::Result<u32> {
    match r.number()? {
        0 | u32::MAX => Err(wire::invalid()),
        n => Ok(n),
    }
}

impl Request {
    fn encode(self) -> Vec<u8> {
        let mut out = Vec::with_capacity(HELLO_LIMIT);
        match self {
            Self::New((cols, rows)) => {
                out.push(NEW);
                out.extend(cols.to_le_bytes());
                out.extend(rows.to_le_bytes());
            }
            Self::Exact(session) => {
                out.push(EXACT);
                wire::number(&mut out, session);
            }
            Self::Resume(at) => {
                out.push(RESUME);
                at.write(&mut out);
            }
        }
        out
    }

    #[cfg(target_os = "linux")]
    fn read(mut r: Reader<'_>) -> io::Result<Self> {
        let request = match r.byte()? {
            NEW => Self::New(grid(r.number()?)?),
            EXACT => Self::Exact(id(&mut r)?),
            RESUME => Self::Resume(Attachment::read(&mut r)?),
            _ => return Err(wire::invalid()),
        };
        r.end()?;
        Ok(request)
    }

    fn accept(self, mut r: Reader<'_>) -> io::Result<Attachment> {
        let reason = match r.byte()? {
            ACCEPTED => {
                let at = Attachment::read(&mut r)?;
                r.end()?;
                return match self {
                    Self::Exact(session) if session != at.session => Err(wire::invalid()),
                    Self::Resume(expected) if expected != at => Err(wire::invalid()),
                    _ => Ok(at),
                };
            }
            MISSING => "Session not found. Check the session ID with ctl.",
            BUSY => "Session already open. Close its other window first.",
            DRAINING | FULL if matches!(self, Self::Resume(_)) => {
                r.end()?;
                return Err(io::ErrorKind::WouldBlock.into());
            }
            FULL => "Remote window limit reached. Close another remote window first.",
            RESTARTED => "Server restarted. Check the new sessions before connecting again.",
            LIMIT => "Session exceeds the remote display limits.",
            FAILED => "The server could not open the session.",
            _ => return Err(wire::invalid()),
        };
        r.end()?;
        Err(io::Error::new(io::ErrorKind::ConnectionRefused, reason))
    }
}

impl Attachment {
    fn read(r: &mut Reader<'_>) -> io::Result<Self> {
        let mut instance = [0; 16];
        instance.copy_from_slice(r.take(16)?);
        let session = id(r)?;
        let mut owner = [0; 16];
        owner.copy_from_slice(r.take(16)?);
        Ok(Self {
            instance,
            session,
            owner,
        })
    }

    fn write(self, out: &mut Vec<u8>) {
        out.extend(self.instance);
        wire::number(out, self.session);
        out.extend(self.owner);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn attach_never_accepts_launch_data_or_a_different_resume_identity() {
        let at = Attachment {
            instance: [1; 16],
            session: 4,
            owner: [3; 16],
        };
        for request in [
            Request::New((80, 24)),
            Request::Exact(4),
            Request::Resume(at),
        ] {
            let mut data = request.encode();
            assert_eq!(Request::read(Reader(&data)).unwrap(), request);
            for end in 0..data.len() {
                assert!(Request::read(Reader(&data[..end])).is_err());
            }
            data.extend(b"PATH=client");
            assert!(Request::read(Reader(&data)).is_err());
        }
        let mut reply = vec![ACCEPTED];
        at.write(&mut reply);
        assert!(Request::Exact(3).accept(Reader(&reply)).is_err());
        reply[4] ^= 1;
        assert!(Request::Resume(at).accept(Reader(&reply)).is_err());
        for bad in [Request::Exact(0), Request::New((u16::MAX, u16::MAX))] {
            assert!(Request::read(Reader(&bad.encode())).is_err());
        }
    }
}
