//! Search entry points, called the way C would call them.

use std::ptr::{null, null_mut};

use termy::*;

fn query(
    text: &str,
    case: TermySearchCase,
    regex: bool,
) -> Result<*mut TermyQuery, (TermyResult, usize)> {
    let mut q = null_mut();
    let mut pos = usize::MAX;
    match unsafe {
        termy_search_query_new(
            text.as_ptr().cast(),
            text.len(),
            case,
            regex,
            &mut q,
            &mut pos,
        )
    } {
        TERMY_OK => Ok(q),
        err => {
            assert!(q.is_null());
            Err((err, pos))
        }
    }
}

fn all(t: *const TermyTerminal, q: *const TermyQuery) -> Vec<(u64, u16, u64, u16)> {
    let mut buf = [TermyMatch::default(); 16];
    let mut len = 0;
    assert_eq!(
        unsafe { termy_search_all(t, q, buf.as_mut_ptr(), buf.len(), &mut len) },
        TERMY_OK
    );
    buf[..len]
        .iter()
        .map(|m| (m.start.line, m.start.col, m.end.line, m.end.col))
        .collect()
}

#[test]
fn literal_and_regex_queries_with_case_modes() {
    let t = termy_terminal_new(20, 3, 10);
    let text = "Error error\r\nwarn 42ms";
    assert_eq!(
        unsafe { termy_terminal_feed(t, text.as_ptr(), text.len()) },
        TERMY_OK
    );
    let lit = query("error", TERMY_SEARCH_CASE_SMART, false).unwrap();
    assert_eq!(all(t, lit), [(0, 0, 0, 4), (0, 6, 0, 10)]);
    let sensitive = query("error", TERMY_SEARCH_CASE_SENSITIVE, false).unwrap();
    assert_eq!(all(t, sensitive), [(0, 6, 0, 10)]);
    let re = query(r"\d+ms|^E\w+", TERMY_SEARCH_CASE_SENSITIVE, true).unwrap();
    assert_eq!(all(t, re), [(0, 0, 0, 4), (1, 5, 1, 8)]);

    let mut m = TermyMatch::default();
    let from = TermyPoint { line: 0, col: 0 };
    assert_eq!(
        unsafe { termy_search_next(t, re, &from, TERMY_SEARCH_FORWARD, &mut m) },
        TERMY_OK
    );
    assert_eq!((m.start.line, m.start.col), (1, 5));
    assert_eq!(
        unsafe { termy_search_next(t, re, &m.start, TERMY_SEARCH_FORWARD, &mut m) },
        TERMY_ERR_NOT_FOUND
    );
    assert_eq!(
        unsafe { termy_search_next(t, re, null(), TERMY_SEARCH_BACKWARD, &mut m) },
        TERMY_OK
    );
    assert_eq!((m.start.line, m.start.col), (1, 5));

    let mut buf = [TermyMatch::default(); 1];
    let mut len = 0;
    assert_eq!(
        unsafe { termy_search_all(t, lit, buf.as_mut_ptr(), 1, &mut len) },
        TERMY_ERR_BUFFER_TOO_SMALL
    );
    assert_eq!(
        (len, buf[0].start.col),
        (2, 0),
        "the first match is written"
    );
    assert_eq!(
        unsafe { termy_search_all(t, lit, null_mut(), 0, &mut len) },
        TERMY_ERR_BUFFER_TOO_SMALL
    );

    let (mut first, mut end) = (0, 0);
    assert_eq!(
        unsafe { termy_terminal_lines(t, &mut first, &mut end) },
        TERMY_OK
    );
    assert_eq!((first, end), (0, 3));
    for q in [lit, sensitive, re] {
        unsafe { termy_search_query_free(q) };
    }
    unsafe { termy_terminal_free(t) };
}

#[test]
fn bad_queries_and_arguments() {
    assert_eq!(
        query("ab(c", TERMY_SEARCH_CASE_SMART, true).unwrap_err(),
        (TERMY_ERR_PARSE, 2)
    );
    let message = unsafe { std::ffi::CStr::from_ptr(termy_last_error_message()) };
    assert!(
        message.to_str().unwrap().contains("unclosed group"),
        "{message:?}"
    );
    assert_eq!(
        query("", TERMY_SEARCH_CASE_SMART, false).unwrap_err().0,
        TERMY_ERR_INVALID
    );
    assert_eq!(
        query("", TERMY_SEARCH_CASE_SMART, true).unwrap_err().0,
        TERMY_ERR_PARSE
    );
    assert_eq!(query("a", 7, false).unwrap_err().0, TERMY_ERR_INVALID);
    unsafe {
        assert_eq!(
            termy_search_query_new(
                c"a".as_ptr(),
                1,
                TERMY_SEARCH_CASE_SMART,
                false,
                null_mut(),
                null_mut()
            ),
            TERMY_ERR_NULL
        );
        let mut q = null_mut();
        assert_eq!(
            termy_search_query_new(
                c"\xff".as_ptr(),
                1,
                TERMY_SEARCH_CASE_SMART,
                true,
                &mut q,
                null_mut()
            ),
            TERMY_ERR_INVALID
        );
        let q = query("a", TERMY_SEARCH_CASE_SMART, false).unwrap();
        let mut m = TermyMatch::default();
        assert_eq!(
            termy_search_next(null(), q, null(), TERMY_SEARCH_FORWARD, &mut m),
            TERMY_ERR_NULL
        );
        let t = termy_terminal_new(5, 2, 0);
        assert_eq!(
            termy_search_next(t, null(), null(), TERMY_SEARCH_FORWARD, &mut m),
            TERMY_ERR_NULL
        );
        assert_eq!(
            termy_search_next(t, q, null(), 9, &mut m),
            TERMY_ERR_INVALID
        );
        assert_eq!(
            termy_search_next(t, q, null(), TERMY_SEARCH_FORWARD, &mut m),
            TERMY_ERR_NOT_FOUND
        );
        let mut len = 0;
        assert_eq!(termy_search_all(t, q, null_mut(), 0, &mut len), TERMY_OK);
        assert_eq!(len, 0);
        assert_eq!(
            termy_terminal_lines(t, null_mut(), null_mut()),
            TERMY_ERR_NULL
        );
        termy_search_query_free(q);
        termy_search_query_free(null_mut());
        termy_terminal_free(t);
    }
}
