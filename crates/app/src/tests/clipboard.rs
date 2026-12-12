//! OSC 52 reads: asking first by default, answering at once under "allow", and nothing under
//! "deny".

use termy_engine::{ClipboardPolicy, ClipboardRead};

use super::*;
use crate::tabs::Confirm;

const READ: &str = "\x1b]52;c;?\x07";
/// "secret" in base64, as the reply carries it.
const SECRET: &str = "c2VjcmV0";

#[test]
fn mime_reads_obey_permission_and_paste_only_advertises_formats() {
    let (mut rt, _board) = window(ClipboardRead::Ask);
    let read = "\x1b]5522;type=read:id=test;dGV4dC9wbGFpbg==\x07";
    feed(&mut rt, read);
    assert!(matches!(rt.state.confirm, Some(Confirm::MimeRead(..))));
    assert!(sent(&mut rt).is_empty());
    answer(&mut rt, Some(0));
    assert!(String::from_utf8(sent(&mut rt)).unwrap().contains("EPERM"));
    feed(&mut rt, read);
    answer(&mut rt, Some(1));
    rt.frame(FRAME);
    let data = String::from_utf8(sent(&mut rt)).unwrap();
    assert!(data.contains(SECRET), "{data}");
    feed(&mut rt, "\x1b[?5522h");
    press(&mut rt, Key::Command('v'), shortcut());
    rt.frame(FRAME);
    let event = String::from_utf8(sent(&mut rt)).unwrap();
    assert!(event.contains("type=read:status=OK") && event.contains(":pw="));
    assert!(!event.contains("secret") && !event.contains(SECRET));
}

#[test]
fn mime_lists_for_discovery_and_paste_agree_without_granting_an_unprompted_read() {
    let (mut rt, _board) = window(ClipboardRead::Deny);
    feed(&mut rt, "\x1b]5522;type=read;Lg==\x1b\\");
    rt.frame(FRAME);
    let types = String::from_utf8(sent(&mut rt)).unwrap();
    assert!(types.contains(";dGV4dC9wbGFpbg==\x1b\\"), "{types:?}");
    feed(&mut rt, "\x1b[?5522h");
    press(&mut rt, Key::Command('v'), shortcut());
    rt.frame(FRAME);
    let paste = String::from_utf8(sent(&mut rt)).unwrap();
    assert!(paste.contains(";dGV4dC9wbGFpbg==\x1b\\"));
    assert!(!paste.contains(SECRET));
    feed(&mut rt, "\x1b]5522;type=read;dGV4dC9wbGFpbg==\x1b\\");
    assert!(String::from_utf8(sent(&mut rt)).unwrap().contains("EPERM"));
}

#[test]
fn mime_writes_arrive_on_the_clipboard() {
    let (mut rt, _board) = window(ClipboardRead::Allow);
    feed(
        &mut rt,
        "\x1b]5522;type=write\x07\x1b]5522;type=wdata:mime=dGV4dC9wbGFpbg==;aGVsbG8=\x07\x1b]5522;type=wdata\x07",
    );
    sent(&mut rt);
    press(&mut rt, Key::Command('v'), shortcut());
    rt.frame(FRAME);
    assert_eq!(sent(&mut rt), b"hello");
}

#[test]
fn a_policy_change_revokes_pending_mime_permission() {
    let (mut rt, _board) = window(ClipboardRead::Ask);
    let read = "\x1b]5522;type=read:id=first;dGV4dC9wbGFpbg==\x07";
    feed(&mut rt, read);
    let mut config = rt.state.config.clone();
    config.clipboard.read = ClipboardRead::Deny;
    rt.update(move |s, tx| s.apply_config(config, tx.scale()));
    answer(&mut rt, Some(1));
    rt.frame(FRAME);
    feed(&mut rt, read);
    let data = String::from_utf8(sent(&mut rt)).unwrap();
    assert_eq!(data.matches("EPERM").count(), 2);
    assert!(!data.contains(SECRET));
}

#[cfg(unix)]
#[test]
fn a_real_shell_awaits_mime_consent_in_its_own_tab() {
    use std::time::Duration;
    let (mut rt, _board) = window(ClipboardRead::Ask);
    let script = r#"stty raw -echo
printf '\033]176;builder\007\033]3008;start=c;type=container;container=web\007\033]5522;type=read;dGV4dC9wbGFpbg==\007'
expected=$(printf '\033]5522;type=read:status=EPERM\033\\')
reply=$(dd bs=1 count="${#expected}" 2>/dev/null)
if [ "$reply" = "$expected" ]; then printf 'denied'; else printf 'wrong'; fi
read hold"#;
    let options = SessionOptions {
        pty: PtyOptions {
            program: Some("/bin/sh".into()),
            args: vec!["-c".into(), script.into()],
            env: Vec::new(),
            cwd: None,
            cols: 80,
            rows: 24,
        },
        terminal: rt.state.config.terminal_options(80, 24),
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let session = Session::spawn(options, move || {
        let _ = tx.send(());
    })
    .unwrap();
    rt.state.pane_mut().backend = Backend::Live(session);
    while rt.state.extras.asking.is_none() {
        rx.recv_timeout(Duration::from_secs(5))
            .expect("permission request");
        rt.frame(FRAME);
    }
    assert_eq!(rt.state.pane().program_id, "builder");
    assert_eq!(rt.state.pane().context, "web");
    answer(&mut rt, Some(0));
    while !with_terminal(&mut rt, |t| t.text().contains("denied")) {
        rx.recv_timeout(Duration::from_secs(5))
            .expect("denial reached the requesting shell");
    }
}

/// A window whose terminal reads the clipboard under `read`, with "secret" copied.
fn window(read: ClipboardRead) -> (Runtime<Term>, rune::clipboard::MemoryClipboard) {
    let mut rt = runtime_with("", move |s| {
        let policy = ClipboardPolicy {
            read,
            ..s.config.clipboard
        };
        s.config.clipboard = policy;
        s.pane_mut()
            .backend
            .with_terminal(|t| t.set_clipboard_policy(policy));
    });
    let board = rune::clipboard::memory();
    rt.use_clipboard(&board);
    rt.update(|_, tx| tx.copy("secret"));
    rt.frame(FRAME);
    (rt, board)
}

fn asking(rt: &Runtime<Term>) -> bool {
    matches!(rt.state.confirm, Some(Confirm::ClipboardRead(..)))
}

#[test]
fn a_read_waits_for_the_user_to_allow_it() {
    let (mut rt, _board) = window(ClipboardRead::Ask);
    feed(&mut rt, READ);
    assert!(asking(&rt), "the prompt is up");
    assert!(
        sent(&mut rt).is_empty(),
        "nothing is sent before the answer"
    );
    assert_eq!(rt.state.where_pane(rt.state.tab().focus), "this window");
    let dialog = rt.state.extras.asking.as_ref().expect("a native dialog");
    assert_eq!(dialog.message, "Allow reading the clipboard?");
    assert_eq!(
        dialog.detail,
        "A program in this window wants to read what you copied."
    );
    assert_eq!(dialog.buttons, ["Deny", "Allow"]);
    answer(&mut rt, Some(1));
    assert!(rt.state.confirm.is_none());
    let reply = String::from_utf8(sent(&mut rt)).unwrap();
    assert!(reply.starts_with("\x1b]52;c;"), "{reply:?}");
    assert!(reply.contains(SECRET), "{reply:?}");
}

#[test]
fn a_refused_read_sends_nothing() {
    let (mut rt, _board) = window(ClipboardRead::Ask);
    feed(&mut rt, READ);
    assert!(asking(&rt));
    answer(&mut rt, None);
    assert!(rt.state.confirm.is_none());
    assert!(sent(&mut rt).is_empty());
    let pending = rt
        .state
        .pane_mut()
        .backend
        .with_terminal(|t| t.pending_clipboard_read());
    assert_eq!(pending, Some(None), "the request is answered");
}

#[test]
fn allow_answers_without_asking_and_deny_ignores() {
    let (mut rt, _board) = window(ClipboardRead::Allow);
    feed(&mut rt, READ);
    rt.frame(FRAME);
    assert!(rt.state.confirm.is_none());
    assert!(String::from_utf8(sent(&mut rt)).unwrap().contains(SECRET));

    let (mut rt, _board) = window(ClipboardRead::Deny);
    feed(&mut rt, READ);
    rt.frame(FRAME);
    assert!(rt.state.confirm.is_none());
    assert!(sent(&mut rt).is_empty());
}
