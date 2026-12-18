//! Selection entry points, called the way C would call them.

use std::ptr::{null, null_mut};

use termy::*;

fn text(t: *const TermyTerminal) -> String {
    let mut buf = [0u8; 256];
    let mut len = 0;
    assert_eq!(
        unsafe { termy_selection_text(t, buf.as_mut_ptr(), buf.len(), &mut len) },
        TERMY_OK
    );
    String::from_utf8(buf[..len].to_vec()).unwrap()
}

#[test]
fn a_configured_terminal_takes_the_word_separators() {
    let src = "[selection]\nword_separators = \"=\"\n";
    let mut config = null_mut();
    assert_eq!(
        unsafe { termy_config_parse(src.as_ptr().cast(), src.len(), &mut config) },
        TERMY_OK
    );
    let t = unsafe { termy_terminal_new_with_config(config, 20, 2) };
    unsafe { termy_config_free(config) };
    let line = "key=value (x)";
    assert_eq!(
        unsafe { termy_terminal_feed(t, line.as_ptr(), line.len()) },
        TERMY_OK
    );
    let top = unsafe { termy_terminal_viewport_line(t, 0) };
    assert_eq!(
        unsafe { termy_selection_start(t, top, 1, TERMY_SELECTION_WORD) },
        TERMY_OK
    );
    assert_eq!(text(t), "key");
    assert_eq!(
        unsafe { termy_selection_start(t, top, 11, TERMY_SELECTION_WORD) },
        TERMY_OK
    );
    assert_eq!(text(t), "(x)", "parentheses are not separators here");
    unsafe { termy_terminal_free(t) };
}

#[test]
fn null_handles_and_out_of_range_rows() {
    unsafe {
        assert_eq!(termy_terminal_viewport_line(null(), 0), 0);
        assert_eq!(
            termy_selection_start(null_mut(), 0, 0, TERMY_SELECTION_SIMPLE),
            TERMY_ERR_NULL
        );
        assert_eq!(termy_selection_update(null_mut(), 0, 0), TERMY_ERR_NULL);
        assert_eq!(termy_selection_clear(null_mut()), TERMY_ERR_NULL);
        assert_eq!(termy_selection_mode(null()), TERMY_SELECTION_NONE);
        assert!(!termy_selection_contains(null(), 0, 0));
        let t = termy_terminal_new(10, 2, 10);
        assert_eq!(termy_terminal_viewport_line(t, 2), 0);
        assert_eq!(
            termy_selection_start(t, 0, 0, TERMY_SELECTION_NONE),
            TERMY_ERR_INVALID
        );
        assert_eq!(
            termy_selection_range(t, null_mut(), null_mut()),
            TERMY_ERR_NOT_FOUND
        );
        assert_eq!(
            termy_selection_start(t, 0, 0, TERMY_SELECTION_LINE),
            TERMY_OK
        );
        assert_eq!(
            termy_selection_range(t, null_mut(), null_mut()),
            TERMY_ERR_NULL
        );
        assert_eq!(
            termy_selection_set_word_separators(t, null(), 1),
            TERMY_ERR_NULL
        );
        assert_eq!(
            termy_selection_set_word_separators(t, c"\xff".as_ptr(), 1),
            TERMY_ERR_INVALID
        );
        termy_terminal_free(t);
    }
}
