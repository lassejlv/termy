use std::ptr::{null, null_mut};
use termy::*;

#[test]
fn caller_buffer_and_failure_atomicity() {
    assert_eq!(termy_snapshot_version(), TERMY_SNAPSHOT_VERSION);
    let t = termy_terminal_new(10, 2, 10);
    let mut len = 0;
    unsafe {
        assert_eq!(
            termy_terminal_snapshot(null(), null_mut(), 0, &mut len),
            TERMY_ERR_NULL
        );
        assert_eq!(
            termy_terminal_snapshot(t, null_mut(), 0, null_mut()),
            TERMY_ERR_NULL
        );
        assert_eq!(
            termy_terminal_snapshot(t, null_mut(), 1, &mut len),
            TERMY_ERR_NULL
        );
        assert_eq!(
            termy_terminal_restore(null_mut(), null(), 0),
            TERMY_ERR_NULL
        );
        assert_eq!(termy_terminal_restore(t, null(), 1), TERMY_ERR_NULL);
        assert_eq!(
            termy_terminal_snapshot(t, null_mut(), 0, &mut len),
            TERMY_ERR_BUFFER_TOO_SMALL
        );
        let mut bytes = vec![0x55; len];
        assert_eq!(
            termy_terminal_snapshot(t, bytes.as_mut_ptr(), len - 1, &mut len),
            TERMY_ERR_BUFFER_TOO_SMALL
        );
        assert!(bytes.iter().all(|&b| b == 0x55));
        assert_eq!(
            termy_terminal_snapshot(t, bytes.as_mut_ptr(), len, &mut len),
            TERMY_OK
        );
        let input = b"\x07\x07\x1b[6n";
        termy_terminal_feed(t, input.as_ptr(), input.len());
        let mut ev = std::mem::zeroed();
        assert!(termy_terminal_next_event(t, &mut ev));
        let mut buf = [0; 12];
        let mut n = 0;
        termy_terminal_read_output(t, buf.as_mut_ptr(), 1, &mut n);
        assert_eq!(n, 1);
        assert_eq!(
            termy_terminal_restore(t, bytes.as_ptr(), len - 1),
            TERMY_ERR_INVALID
        );
        assert!(termy_terminal_next_event(t, &mut ev));
        termy_terminal_feed(t, input.as_ptr(), input.len());
        assert!(termy_terminal_next_event(t, &mut ev));
        assert_eq!(termy_terminal_restore(t, bytes.as_ptr(), len), TERMY_OK);
        assert!(!termy_terminal_next_event(t, &mut ev));
        termy_terminal_read_output(t, buf.as_mut_ptr(), buf.len(), &mut n);
        assert_eq!(n, 0);
        termy_terminal_free(t);
    }
}
