//! Scripts use `CON` for console I/O; see `pty/windows_tests.rs`.

use super::*;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use crate::PtyOptions;

const TIMEOUT: Duration = Duration::from_secs(20);

fn cmd(args: &[&str]) -> (Session, Receiver<()>) {
    let opts = SessionOptions {
        pty: PtyOptions {
            program: Some("cmd.exe".into()),
            args: args.iter().map(|a| a.to_string()).collect(),
            ..PtyOptions::default()
        },
        terminal: TerminalOptions::default(),
    };
    let (tx, rx) = mpsc::channel();
    let session = Session::spawn(opts, move || {
        let _ = tx.send(());
    })
    .expect("spawn");
    (session, rx)
}

/// Consumes wakes until the child has exited; returns the final screen.
fn wait_for_exit(session: &Session, wakes: &Receiver<()>) -> String {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let exited = !session.is_alive();
        let text = session.with_terminal(|t| t.text());
        if exited {
            return text;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(
            wakes.recv_timeout(left).is_ok(),
            "timed out; screen:\n{text}"
        );
    }
}

#[test]
fn runs_a_command_and_sees_it_exit() {
    let (session, wakes) = cmd(&["/c", "echo hello>CON& exit 7"]);
    let text = wait_for_exit(&session, &wakes);
    assert!(text.contains("hello"), "{text}");
    assert_eq!(session.exit_status().and_then(|s| s.code()), Some(7));
}

#[test]
fn input_reaches_the_child() {
    let (session, wakes) = cmd(&[
        "/c",
        "set /p line=<CON& call echo typed-%line%-%TERMY%>CON& exit 5",
    ]);
    session.write(b"abc\r");
    let text = wait_for_exit(&session, &wakes);
    assert!(text.contains("typed-abc-1"), "{text}");
    assert_eq!(session.exit_status().and_then(|s| s.code()), Some(5));
}

#[test]
fn drop_stops_a_running_session() {
    let (session, _wakes) = cmd(&["/c", "pause<CON"]);
    drop(session);
}
