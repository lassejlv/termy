use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, sync_channel};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use termy_engine::Session;

use crate::backend::Backend;
use crate::platform::Dirs;

const LOG_BYTES: usize = 64 << 20;
const MAX_FILES: u8 = 32;

#[derive(Default)]
pub struct Logging {
    active: bool,
    files: u8,
}

impl Logging {
    pub fn update(&mut self, backend: &Backend, enabled: bool, rotate: bool) {
        let Backend::Live(session) = backend else {
            return;
        };
        if self.active && (!enabled || rotate) {
            session.set_output_tap(None);
            self.active = false;
        }
        if !enabled || self.active || self.files >= MAX_FILES {
            return;
        }
        let Some(dirs) = Dirs::get() else { return };
        self.files += 1;
        match attach(session, dirs.logs) {
            Ok(_) => self.active = true,
            Err(e) => eprintln!("termy: cannot start output log: {e}"),
        }
    }

    pub fn active(&self) -> bool {
        self.active
    }
}

fn attach(session: &Session, dir: PathBuf) -> io::Result<thread::JoinHandle<()>> {
    let (tx, rx) = sync_channel::<Vec<u8>>(16);
    let worker = thread::Builder::new()
        .name("termy-log".into())
        .spawn(move || {
            if let Err(e) = write_log(&dir, rx) {
                eprintln!("termy: output logging stopped: {e}");
            }
        })?;
    let mut sender = Some(tx);
    let mut budget = LOG_BYTES;
    session.set_output_tap(Some(Box::new(move |bytes| {
        if let Some(tx) = &sender {
            let chunk = &bytes[..bytes.len().min(budget)];
            budget -= chunk.len();
            if tx.try_send(chunk.to_vec()).is_err() || budget == 0 {
                sender = None;
            }
        }
    })));
    Ok(worker)
}

fn write_log(dir: &Path, chunks: Receiver<Vec<u8>>) -> io::Result<()> {
    let mut file = new_log(dir)?;
    for bytes in chunks {
        file.write_all(&bytes)?;
    }
    file.flush()
}

fn new_log(dir: &Path) -> io::Result<File> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    if !dir.is_absolute() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut dirs = fs::DirBuilder::new();
    let mut file = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        dirs.mode(0o700);
        file.mode(0o600);
    }
    dirs.recursive(true).create(dir)?;
    if !dir.symlink_metadata()?.is_dir() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let name = format!("session-{stamp}-{}-{n}.log", std::process::id());
    file.create_new(true).write(true).open(dir.join(name))
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::sync::mpsc::channel;
    use std::time::Duration;

    use termy_engine::{Config, Event, SessionOptions};

    use super::*;

    #[test]
    fn a_real_pty_logs_only_after_the_permitted_request_and_never_to_the_child_path() {
        let root = std::env::temp_dir().join(format!("termy-output-test-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let logs = root.join("logs");
        let target = root.join("not-a-log");
        fs::write(&target, b"keep").unwrap();
        symlink(&root, &logs).unwrap();
        assert!(new_log(&logs).is_err());
        fs::remove_file(&logs).unwrap();
        let mut config = Config::default();
        assert!(!config.security.allow_log_file);
        config.security.allow_log_file = true;
        config.shell.program = Some("/bin/sh".into());
        config.shell.integration = false;
        config.shell.args = vec!["-c".into(), r#"printf '\033]46;../not-a-log\007\033[?46h'; read a; printf 'logged-output\033[?46l'; read b; printf 'after-stop'"#.into()];
        let (tx, rx) = channel();
        let session = Session::spawn(SessionOptions::from_config(&config, 80, 24), move || {
            let _ = tx.send(());
        })
        .unwrap();
        let wait = |event: Event| {
            loop {
                if session.with_terminal(|t| t.drain_events().any(|e| e == event)) {
                    return;
                }
                rx.recv_timeout(Duration::from_secs(5)).expect("PTY output");
            }
        };
        wait(Event::Logging(true));
        let worker = attach(&session, logs.clone()).unwrap();
        session.write(b"first\n");
        wait(Event::Logging(false));
        session.set_output_tap(None);
        session.write(b"last\n");
        worker.join().unwrap();
        let files = fs::read_dir(&logs)
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(files.len(), 1);
        let path = files[0].path();
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        let bytes = fs::read_to_string(path).unwrap();
        assert!(bytes.contains("logged-output") && !bytes.contains("after-stop"));
        assert_eq!(fs::read(&target).unwrap(), b"keep");
        fs::remove_dir_all(root).unwrap();
    }
}
