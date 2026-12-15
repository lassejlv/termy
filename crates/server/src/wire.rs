//! Length-framed local messages. Check sizes before allocating or interpreting a payload.

use std::io::{self, Read, Write};

pub const MAGIC: &[u8] = b"TERMY\x01";
pub const CONTROL: u8 = 1;
pub const ATTACH: u8 = 2;
pub const NEW_TAB: u8 = 3;
pub const SERVER_STATUS: u8 = 4;
pub const STOP_IF_EMPTY: u8 = 5;
#[cfg(target_os = "linux")]
pub const SHARE: u8 = 6;
#[cfg(target_os = "linux")]
pub const UNSHARE: u8 = 7;
pub const REQUEST_LIMIT: usize = 2 << 20;
pub const REPLY_LIMIT: usize = 32 << 20;
pub const SNAPSHOT_LIMIT: usize = 512 << 20;
pub const DELTA_LIMIT: usize = 4 << 20;
pub const COMPACT: u32 = u32::MAX;
pub const HISTORY: u32 = u32::MAX - 1;

pub fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid local server message")
}

pub fn send(mut writer: impl Write, bytes: &[u8]) -> io::Result<()> {
    let size = u32::try_from(bytes.len()).map_err(|_| invalid())?;
    writer.write_all(&size.to_le_bytes())?;
    writer.write_all(bytes)
}

pub fn receive(mut reader: impl Read, buf: &mut Vec<u8>, max: usize) -> io::Result<()> {
    let mut len = [0; 4];
    reader.read_exact(&mut len)?;
    let size = u32::from_le_bytes(len) as usize;
    if size > max {
        return Err(invalid());
    }
    buf.clear();
    buf.try_reserve(size).map_err(io::Error::other)?;
    buf.resize(size, 0);
    reader.read_exact(buf)
}

pub fn number(buf: &mut Vec<u8>, n: u32) {
    buf.extend(n.to_le_bytes());
}

pub fn text(buf: &mut Vec<u8>, s: &str) {
    number(buf, s.len() as u32);
    buf.extend(s.as_bytes());
}

pub fn args(buf: &mut Vec<u8>, values: &[String]) {
    number(buf, values.len() as u32);
    for value in values {
        text(buf, value);
    }
}

pub fn command_path(buf: &mut Vec<u8>, command: &[String]) {
    if !command.is_empty()
        && let Ok(path) = std::env::var("PATH")
    {
        text(buf, &path);
    }
}

pub struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    pub fn take(&mut self, count: usize) -> io::Result<&'a [u8]> {
        let (data, rest) = self.0.split_at_checked(count).ok_or_else(invalid)?;
        self.0 = rest;
        Ok(data)
    }

    pub fn byte(&mut self) -> io::Result<u8> {
        Ok(self.take(1)?[0])
    }

    pub fn number(&mut self) -> io::Result<u32> {
        let mut bytes = [0; 4];
        bytes.copy_from_slice(self.take(4)?);
        Ok(u32::from_le_bytes(bytes))
    }

    pub fn text(&mut self) -> io::Result<&'a str> {
        let size = self.number()? as usize;
        std::str::from_utf8(self.take(size)?).map_err(|_| invalid())
    }

    pub fn args(&mut self) -> io::Result<Vec<String>> {
        let count = self.number()?;
        if count > 4096 {
            return Err(invalid());
        }
        (0..count).map(|_| self.text().map(str::to_owned)).collect()
    }

    pub fn command_path(&mut self, command: &[String]) -> io::Result<Option<String>> {
        if command.is_empty() || self.0.is_empty() {
            return Ok(None);
        }
        self.text().map(|path| Some(path.to_owned()))
    }

    pub fn end(self) -> io::Result<()> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(invalid())
        }
    }
}
