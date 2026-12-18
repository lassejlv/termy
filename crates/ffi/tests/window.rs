//! XTWINOPS and the security policy, called the way C would call them.

use termy::*;

fn feed(t: *mut TermyTerminal, s: &[u8]) {
    assert_eq!(
        unsafe { termy_terminal_feed(t, s.as_ptr(), s.len()) },
        TERMY_OK
    );
}

fn output(t: *mut TermyTerminal) -> Vec<u8> {
    let (mut buf, mut len) = ([0u8; 256], 0);
    assert_eq!(
        unsafe { termy_terminal_read_output(t, buf.as_mut_ptr(), buf.len(), &mut len) },
        TERMY_OK
    );
    buf[..len].to_vec()
}

#[test]
fn window_ops_state_and_title_reports() {
    let t = termy_terminal_new(20, 5, 0);
    unsafe {
        feed(t, b"\x1b[3;40;50t\x1b[10;2t");
        let mut ev = std::mem::zeroed::<TermyEvent>();
        let mut op = std::mem::zeroed::<TermyWindowOp>();
        assert!(termy_terminal_next_event(t, &mut ev));
        assert_eq!(ev.kind, TERMY_EVENT_WINDOW_OP);
        assert_eq!(termy_terminal_event_window_op(t, &mut op), TERMY_OK);
        assert_eq!((op.kind, op.x, op.y), (TERMY_WINDOW_MOVE, 40, 50));
        assert!(termy_terminal_next_event(t, &mut ev));
        assert_eq!(termy_terminal_event_window_op(t, &mut op), TERMY_OK);
        assert_eq!(op.kind, TERMY_WINDOW_FULL_SCREEN_TOGGLE);

        let state = TermyWindowState {
            iconified: false,
            has_position: true,
            x: 7,
            y: 9,
            screen_width: 0,
            screen_height: 0,
        };
        assert_eq!(termy_terminal_set_window_state(t, &state), TERMY_OK);
        feed(t, b"\x1b[13t\x1b[15t");
        assert_eq!(output(t), b"\x1b[3;7;9t");

        let mut policy = std::mem::zeroed::<TermySecurityPolicy>();
        assert_eq!(termy_terminal_security_policy(t, &mut policy), TERMY_OK);
        assert!(!policy.allow_title_report && policy.allow_font_change && !policy.allow_udk);
        feed(t, b"\x1b]0;hi\x07\x1b[21t");
        assert_eq!(output(t), b"\x1b]l\x1b\\");
        policy.allow_title_report = true;
        assert_eq!(termy_terminal_set_security_policy(t, &policy), TERMY_OK);
        feed(t, b"\x1b[20t");
        assert_eq!(output(t), b"\x1b]Lhi\x1b\\");
        let mut len = 0;
        let icon = termy_terminal_icon_name(t, &mut len);
        assert_eq!(std::slice::from_raw_parts(icon.cast::<u8>(), len), b"hi");

        let src = "[security]\nallow_log_file = true\n";
        let mut config = std::ptr::null_mut();
        assert_eq!(
            termy_config_parse(src.as_ptr().cast(), src.len(), &mut config),
            TERMY_OK
        );
        assert_eq!(termy_config_security(config, &mut policy), TERMY_OK);
        assert!(policy.allow_log_file && !policy.allow_title_report);
        termy_config_free(config);
        assert!(termy_terminal_next_event(t, &mut ev));
        assert_eq!(ev.kind, TERMY_EVENT_TITLE);
        assert_eq!(
            termy_terminal_event_window_op(t, &mut op),
            TERMY_ERR_NOT_FOUND
        );
        termy_terminal_free(t);
    }
}

#[test]
fn font_log_file_and_app_id() {
    let t = termy_terminal_new(20, 5, 0);
    unsafe {
        feed(t, b"\x1b]50;xft:Iosevka:size=13\x07\x1b]50;#+2\x07\x1b]46;/tmp/x.log\x07\x1b[?46h\x1b]176;dev.termy.work\x07");
        let mut ev = std::mem::zeroed::<TermyEvent>();
        let mut font = std::mem::zeroed::<TermyFontRequest>();
        assert!(termy_terminal_next_event(t, &mut ev));
        assert_eq!(ev.kind, TERMY_EVENT_FONT_CHANGE);
        assert_eq!(std::slice::from_raw_parts(ev.data, ev.len), b"Iosevka");
        assert_eq!(termy_terminal_event_font(t, &mut font), TERMY_OK);
        assert_eq!((font.kind, font.size), (TERMY_FONT_SET, 13.0));
        assert!(termy_terminal_next_event(t, &mut ev));
        assert_eq!(termy_terminal_event_font(t, &mut font), TERMY_OK);
        assert_eq!((font.kind, font.steps), (TERMY_FONT_STEP, 2));
        assert!(termy_terminal_next_event(t, &mut ev));
        assert_eq!(ev.kind, TERMY_EVENT_APP_ID, "log files need the policy");
        assert_eq!(
            std::slice::from_raw_parts(ev.data, ev.len),
            b"dev.termy.work"
        );

        let policy = TermySecurityPolicy {
            allow_title_report: false,
            allow_udk: false,
            allow_font_change: true,
            allow_log_file: true,
        };
        assert_eq!(termy_terminal_set_security_policy(t, &policy), TERMY_OK);
        feed(t, b"\x1b]46;/tmp/x.log\x07\x1b[?46h");
        assert!(termy_terminal_next_event(t, &mut ev));
        assert_eq!(
            (ev.kind, std::slice::from_raw_parts(ev.data, ev.len)),
            (TERMY_EVENT_LOG_FILE, &b"/tmp/x.log"[..])
        );
        assert!(termy_terminal_next_event(t, &mut ev));
        assert_eq!(
            (ev.kind, std::slice::from_raw_parts(ev.data, ev.len)),
            (TERMY_EVENT_LOGGING, &b"start"[..])
        );

        assert_eq!(
            termy_terminal_set_font(t, c"JetBrains Mono".as_ptr(), 14, 12.5),
            TERMY_OK
        );
        feed(t, b"\x1b]50;?\x1b\\");
        assert_eq!(output(t), b"\x1b]50;JetBrains Mono:size=12.5\x1b\\");
        termy_terminal_free(t);
    }
}

#[test]
fn eight_bit_controls() {
    let t = termy_terminal_new(20, 5, 0);
    unsafe {
        assert_eq!(termy_terminal_set_utf8(t, false), TERMY_OK);
        feed(t, b"\x1b G\x9b5n");
        assert_eq!(output(t), b"\x9b0n");
        assert_eq!(
            termy_terminal_set_utf8(std::ptr::null_mut(), true),
            TERMY_ERR_NULL
        );
        termy_terminal_free(t);
    }
}

#[test]
fn host_can_commit_a_synchronized_update_early() {
    let t = termy_terminal_new(20, 3, 0);
    unsafe {
        feed(t, b"\x1b[?2026hheld");
        assert!(termy_terminal_flush_sync(t));
        assert!(!termy_terminal_synchronized_output(t));
        assert!(!termy_terminal_flush_sync(t));
        assert!(!termy_terminal_flush_sync(std::ptr::null_mut()));
        termy_terminal_free(t);
    }
}

#[test]
fn synchronized_updates() {
    let t = termy_terminal_new(20, 5, 0);
    unsafe {
        assert_eq!(termy_terminal_sync_deadline_ms(t), -1);
        feed(t, b"\x1b[?2026hx");
        assert!(termy_terminal_synchronized_output(t));
        let left = termy_terminal_sync_deadline_ms(t);
        assert!((0..=150).contains(&left), "{left}");
        assert!(!termy_terminal_commit_sync_if_due(t));
        std::thread::sleep(std::time::Duration::from_millis(left as u64 + 5));
        assert!(termy_terminal_commit_sync_if_due(t));
        assert!(!termy_terminal_synchronized_output(t));
        termy_terminal_free(t);
    }
}
