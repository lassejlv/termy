use std::fs::OpenOptions;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(unix)]
use crate::local::private::{file, state};
use crate::local::{Access, Mode};
use crate::output::{Failure, Output, Reply, Result, quote};
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows::{Watch, file, state};

const LIMIT: u64 = 1 << 20;

pub enum Event {
    Started(Mode),
    Sessions(usize),
    Idle,
    Stopped,
    Failed,
}

fn path(access: Access) -> io::Result<PathBuf> {
    let base = state(access)?;
    let Some(runtime) = std::env::var_os("TERMY_RUNTIME_DIR") else {
        return Ok(base.join("server.log"));
    };
    let mut hash = DefaultHasher::new();
    runtime.hash(&mut hash);
    Ok(base.join(format!("server-{:016x}.log", hash.finish())))
}

pub fn record(event: Event) -> io::Result<()> {
    let mut log = file(
        &path(Access::Create)?,
        OpenOptions::new().create(true).write(true).truncate(false),
    )?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let event = match event {
        Event::Started(mode) => format!("started mode={}", mode.as_str()),
        Event::Sessions(count) => format!("sessions={count}"),
        Event::Idle => "stopped reason=idle".into(),
        Event::Stopped => "stopped reason=requested".into(),
        Event::Failed => "stopped reason=error".into(),
    };
    let line = format!(
        "{}.{:03} pid={} {event}\n",
        now.as_secs(),
        now.subsec_millis(),
        std::process::id()
    );
    #[cfg(unix)]
    let limit = LIMIT.min(crate::local::private::file_size_limit()?);
    #[cfg(windows)]
    let limit = LIMIT;
    let Some(room) = limit.checked_sub(line.len() as u64) else {
        return Ok(());
    };
    if log.seek(SeekFrom::End(0))? > room {
        log.set_len(0)?;
        log.rewind()?;
    }
    log.write_all(line.as_bytes())
}

#[derive(Default)]
struct Cursor {
    offset: u64,
    tail: Vec<u8>,
}

fn read_since(path: &Path, cursor: &mut Cursor) -> Result<String> {
    let mut log = match file(path, OpenOptions::new().read(true)) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            *cursor = Cursor::default();
            return Ok(String::new());
        }
        Err(e) => return Err(e.into()),
    };
    let mut recent = [0; 64];
    if !cursor.tail.is_empty() {
        log.seek(SeekFrom::Start(cursor.offset - cursor.tail.len() as u64))?;
        let previous = &mut recent[..cursor.tail.len()];
        if log.read_exact(previous).is_err() || previous != cursor.tail {
            log.rewind()?;
            *cursor = Cursor::default();
        }
    }
    let mut text = String::new();
    let bytes = log
        .take(LIMIT + 1)
        .read_to_string(&mut text)
        .map_err(|e| Failure::new("log_read_failed", e.to_string()))? as u64;
    if bytes > LIMIT {
        return Err(Failure::new("too_large", "server log exceeds 1 MiB"));
    }
    if bytes != 0 {
        cursor.offset += bytes;
        cursor.tail.clear();
        cursor
            .tail
            .extend_from_slice(&text.as_bytes()[text.len().saturating_sub(recent.len())..]);
    }
    Ok(text)
}

fn reply(text: &str, json: bool) -> Reply {
    let text = text.trim_end_matches('\n');
    let body = if json {
        format!(r#"{{"text":{}}}"#, quote(text))
    } else {
        String::new()
    };
    Reply::render(Ok(Output::new(text, body)), json)
}

pub fn read(json: bool) -> Result<Reply> {
    match path(Access::Inspect) {
        Ok(path) => Ok(reply(&read_since(&path, &mut Cursor::default())?, json)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(reply("", json)),
        Err(e) => Err(e.into()),
    }
}

pub fn follow(json: bool) -> Result<Reply> {
    let path = path(Access::Create)?;
    let changes = Watch::new(&path)?;
    let mut cursor = Cursor::default();
    loop {
        let text = read_since(&path, &mut cursor)?;
        if !text.is_empty() {
            writeln!(io::stdout().lock(), "{}", reply(&text, json).text)
                .map_err(|e| Failure::new("write_failed", e.to_string()))?;
        }
        changes.wait()?;
    }
}

#[cfg(unix)]
struct Watch {
    _watch: termy_engine::config::Watch,
    changes: std::sync::mpsc::Receiver<()>,
}

#[cfg(unix)]
impl Watch {
    fn new(path: &Path) -> io::Result<Self> {
        let (send, changes) = std::sync::mpsc::sync_channel(1);
        let watch = termy_engine::config::watch(path, move || {
            let _ = send.try_send(());
        })?;
        Ok(Self {
            _watch: watch,
            changes,
        })
    }

    fn wait(&self) -> io::Result<()> {
        self.changes
            .recv()
            .map_err(|_| io::Error::other("server log watch ended"))
    }
}
