//! Shell integration entry points, called the way C would call them.

use termy::*;

fn feed(t: *mut TermyTerminal, s: &str) {
    assert_eq!(
        unsafe { termy_terminal_feed(t, s.as_ptr(), s.len()) },
        TERMY_OK
    );
}

fn output(t: *mut TermyTerminal) -> String {
    let (mut buf, mut len) = ([0u8; 256], 0);
    assert_eq!(
        unsafe { termy_terminal_read_output(t, buf.as_mut_ptr(), buf.len(), &mut len) },
        TERMY_OK
    );
    String::from_utf8(buf[..len].to_vec()).unwrap()
}

#[test]
fn marks_prompts_and_commands() {
    let t = termy_terminal_new(20, 6, 100);
    feed(t, "\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n");
    feed(t, "\x1b]133;C;cmdline=ls\\ -l\x07a\r\n\x1b]133;D;2\x07");
    feed(t, "\x1b]133;A;cl=line\x07$ \x1b]133;B\x07abc");
    unsafe {
        let (mut marks, mut exit) = (0, 0);
        assert_eq!(
            termy_terminal_line_marks(t, 0, &mut marks, &mut exit),
            TERMY_OK
        );
        assert_eq!((marks, exit), (TERMY_MARK_PROMPT | TERMY_MARK_INPUT, -1));
        assert_eq!(
            termy_terminal_line_marks(t, 2, &mut marks, &mut exit),
            TERMY_OK
        );
        assert_eq!(
            (marks, exit),
            (
                TERMY_MARK_DONE | TERMY_MARK_DONE_AT_START | TERMY_MARK_PROMPT | TERMY_MARK_INPUT,
                2
            )
        );
        assert_eq!(
            termy_terminal_line_marks(t, 99, &mut marks, &mut exit),
            TERMY_ERR_NOT_FOUND
        );

        let mut line = 0;
        assert_eq!(
            termy_terminal_prompt_line(t, -1, false, &mut line),
            TERMY_OK
        );
        assert_eq!(line, 2);
        assert_eq!(termy_terminal_prompt_line(t, 2, false, &mut line), TERMY_OK);
        assert_eq!(line, 0);
        assert_eq!(
            termy_terminal_prompt_line(t, 2, true, &mut line),
            TERMY_ERR_NOT_FOUND
        );

        let mut c = std::mem::zeroed::<TermyCommand>();
        assert_eq!(termy_terminal_last_command(t, &mut c), TERMY_OK);
        assert_eq!(
            (
                c.prompt,
                c.output_start,
                c.output_end,
                c.finished,
                c.exit_status
            ),
            (0, 1, 2, true, 2)
        );

        assert!(termy_terminal_at_prompt(t));
        let (mut text, mut len) = (std::ptr::null(), 0);
        assert_eq!(
            termy_terminal_command_line(t, &mut text, &mut len),
            TERMY_OK
        );
        assert_eq!(std::slice::from_raw_parts(text.cast::<u8>(), len), b"ls -l");

        assert!(termy_terminal_click_prompt(t, 2, 3));
        assert_eq!(output(t), "\x1b[D".repeat(2));
        assert!(!termy_terminal_click_prompt(t, 0, 3), "above the prompt");
        assert!(!termy_terminal_click_prompt(std::ptr::null_mut(), 2, 3));
        assert!(!termy_terminal_at_prompt(std::ptr::null()));
        assert_eq!(
            termy_terminal_last_command(t, std::ptr::null_mut()),
            TERMY_ERR_NULL
        );
        termy_terminal_free(t);
    }
}

#[test]
fn iterm_user_vars_badge_marks_and_session_status() {
    let t = termy_terminal_new(20, 4, 100);
    feed(
        t,
        "\x1b]1337;SetUserVar=branch=bWFpbg==\x07\x1b]1337;SetMark\x07",
    );
    feed(
        t,
        "\x1b]1337;SetBadgeFormat=Y2k=\x07\x1b]1337;RequestAttention=once\x07",
    );
    feed(t, "\x1b]21337;status=Thinking;indicator=#102030\x07");
    unsafe {
        let (mut text, mut len) = (std::ptr::null(), 0);
        assert_eq!(
            termy_terminal_user_var(t, c"branch".as_ptr(), 6, &mut text, &mut len),
            TERMY_OK
        );
        assert_eq!(std::slice::from_raw_parts(text.cast::<u8>(), len), b"main");
        assert_eq!(
            termy_terminal_user_var(t, c"nope".as_ptr(), 4, &mut text, &mut len),
            TERMY_ERR_NOT_FOUND
        );
        assert_eq!(termy_terminal_badge(t, &mut text, &mut len), TERMY_OK);
        assert_eq!(std::slice::from_raw_parts(text.cast::<u8>(), len), b"ci");
        let (mut marks, mut exit) = (0, 0);
        assert_eq!(
            termy_terminal_line_marks(t, 0, &mut marks, &mut exit),
            TERMY_OK
        );
        assert_eq!(marks, TERMY_MARK_BOOKMARK);

        let mut ev = std::mem::zeroed::<TermyEvent>();
        let mut kinds = Vec::new();
        while termy_terminal_next_event(t, &mut ev) {
            let data = if ev.len == 0 {
                &[][..]
            } else {
                std::slice::from_raw_parts(ev.data, ev.len)
            };
            kinds.push((ev.kind, data.to_vec()));
        }
        assert_eq!(
            kinds,
            [
                (TERMY_EVENT_USER_VAR, b"branch".to_vec()),
                (TERMY_EVENT_BADGE, b"ci".to_vec()),
                (TERMY_EVENT_ATTENTION, b"once".to_vec()),
                (TERMY_EVENT_PROGRAM_STATUS, Vec::new()),
            ]
        );
        let mut record = std::mem::zeroed::<TermyStatusRecord>();
        assert_eq!(termy_terminal_status_record(t, 0, &mut record), TERMY_OK);
        assert_eq!((record.indicator, record.title_color), (0x102030, -1));
        termy_terminal_free(t);
    }
}

#[test]
fn osc_3008_contexts() {
    let t = termy_terminal_new(20, 3, 100);
    unsafe {
        feed(
            t,
            "\x1b]3008;start=a1;type=elevate;user=lasse;targetuser=root\x1b\\",
        );
        assert_eq!(termy_terminal_context_count(t), 1);
        let mut c = std::mem::zeroed::<TermyContext>();
        assert_eq!(termy_terminal_context(t, 0, &mut c), TERMY_OK);
        assert_eq!(c.kind, TERMY_CONTEXT_ELEVATE);
        let s = |s: TermyStr| {
            (!s.ptr.is_null()).then(|| {
                let bytes = std::slice::from_raw_parts(s.ptr.cast::<u8>(), s.len);
                String::from_utf8_lossy(bytes).into_owned()
            })
        };
        assert_eq!(s(c.id).as_deref(), Some("a1"));
        assert_eq!(s(c.target_user).as_deref(), Some("root"));
        assert_eq!(s(c.cwd), None);
        let mut ev = std::mem::zeroed::<TermyEvent>();
        assert!(termy_terminal_next_event(t, &mut ev));
        assert_eq!(ev.kind, TERMY_EVENT_CONTEXTS);
        assert_eq!(termy_terminal_context(t, 1, &mut c), TERMY_ERR_NOT_FOUND);
        assert_eq!(termy_terminal_context_count(std::ptr::null()), 0);
        termy_terminal_free(t);
    }
}
