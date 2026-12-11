//! Console I/O in these scripts goes through `CON` explicitly. Windows gives a child with null
//! std handles the pseudo-console's handles; Wine (used to run these tests on Linux) does not,
//! but routes `CON` through the pseudo-console the same way, so both exercise the pipes.

use super::*;

fn cmd(script: &str) -> Pty {
    let opts = PtyOptions {
        program: Some("cmd.exe".into()),
        args: vec!["/c".into(), script.into()],
        ..PtyOptions::default()
    };
    Pty::spawn(&opts).expect("spawn")
}

/// Reads console output until it contains `needle`. ConPTY keeps the output pipe open after
/// the child exits (until the console closes), so tests read up to a marker, not to EOF.
fn read_until(pty: &Pty, needle: &str) -> String {
    let mut out = Vec::new();
    let mut buf = [0; 4096];
    while !String::from_utf8_lossy(&out).contains(needle) {
        let n = pty.read(&mut buf).expect("read");
        assert!(
            n > 0,
            "EOF before {needle:?}: {:?}",
            String::from_utf8_lossy(&out)
        );
        out.extend_from_slice(&buf[..n]);
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[test]
fn echoes_output_and_exits() {
    let pty = cmd("echo termy-hi>CON");
    read_until(&pty, "termy-hi");
    assert_eq!(pty.wait().unwrap().code(), Some(0));
}

#[test]
fn exit_code_is_reported() {
    let pty = cmd("exit 3");
    assert_eq!(pty.wait().unwrap().code(), Some(3));
    assert_eq!(pty.try_wait().unwrap().and_then(|s| s.code()), Some(3));
}

#[test]
fn sets_terminal_environment() {
    let opts = PtyOptions {
        program: Some("cmd.exe".into()),
        args: vec![
            "/c".into(),
            "echo T=%TERMY% C=%COLORTERM% X=%TERMY_EXTRA%>CON".into(),
        ],
        env: vec![("TERMY_EXTRA".into(), "x y".into())],
        ..PtyOptions::default()
    };
    let pty = Pty::spawn(&opts).unwrap();
    read_until(&pty, "T=1 C=truecolor X=x y");
}

#[test]
fn shell_identity_comes_from_the_running_build() {
    let opts = PtyOptions {
        program: Some("cmd.exe".into()),
        args: vec![
            "/c".into(),
            "echo %TERM_PROGRAM% %TERM_PROGRAM_VERSION% %TERM% done>CON".into(),
        ],
        env: vec![
            ("term_program".into(), "previous-terminal".into()),
            ("Term_Program_Version".into(), "9.9.9".into()),
        ],
        ..PtyOptions::default()
    };
    let pty = Pty::spawn(&opts).unwrap();
    let out = read_until(&pty, "done");
    let expected = format!("Termy {} xterm-256color", env!("CARGO_PKG_VERSION"));
    assert!(out.contains(&expected), "{out:?}");
}

#[test]
fn input_reaches_the_child_and_kill_terminates() {
    let pty = cmd("set /p line=<CON& call echo got-%line%>CON& pause<CON");
    pty.write_all(b"typed\r").unwrap();
    read_until(&pty, "got-typed");
    assert!(pty.try_wait().unwrap().is_none());
    pty.kill().unwrap();
    assert_eq!(pty.wait().unwrap().code(), Some(1));
}

/// Fails under Wine 10, whose `ResizePseudoConsole` is an `E_NOTIMPL` stub.
#[test]
fn resize_is_accepted() {
    let pty = cmd("pause<CON");
    pty.resize(100, 40, 0, 0).unwrap();
    pty.resize(0, 0, 0, 0).unwrap();
    pty.kill().unwrap();
}

#[test]
fn spawn_failure_is_an_error() {
    let opts = PtyOptions {
        program: Some("termy-no-such-program.exe".into()),
        ..PtyOptions::default()
    };
    assert!(Pty::spawn(&opts).is_err());
}

#[test]
fn command_line_quoting_follows_msvc_rules() {
    let line = |program: &str, args: &[&str]| {
        let opts = PtyOptions {
            program: Some(program.into()),
            args: args.iter().map(|a| a.to_string()).collect(),
            ..PtyOptions::default()
        };
        let wide = super::windows::command_line(&opts);
        String::from_utf16(&wide[..wide.len() - 1]).unwrap()
    };
    assert_eq!(
        line("cmd.exe", &["/c", "echo hi"]),
        r#"cmd.exe /c "echo hi""#
    );
    assert_eq!(
        line(r"C:\Program Files\x.exe", &[]),
        r#""C:\Program Files\x.exe""#
    );
    assert_eq!(line("p", &[""]), r#"p """#);
    assert_eq!(line("p", &[r#"a"b"#]), r#"p "a\"b""#);
    assert_eq!(line("p", &[r"a\b"]), r"p a\b");
    assert_eq!(line("p", &[r"a b\"]), r#"p "a b\\""#);
    assert_eq!(line("p", &[r#"a\"b c"#]), r#"p "a\\\"b c""#);
}
