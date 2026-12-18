//! Right-to-left display order, called the way C would call it.

use std::ptr::null_mut;

use termy::*;

#[test]
fn a_row_with_hebrew_comes_back_in_display_order() {
    let t = termy_terminal_new(6, 2, 100);
    let text = "ab \u{5d0}(\u{5d1}\r\nplain";
    assert_eq!(
        unsafe { termy_terminal_feed(t, text.as_ptr(), text.len()) },
        TERMY_OK
    );
    let mut logical = [0u16; 6];
    let mut flags = [0u8; 6];
    let mut rtl = true;
    let call = |y, logical: &mut [u16], flags: &mut [u8], rtl: &mut bool| unsafe {
        termy_terminal_visual_row(
            t,
            y,
            logical.as_mut_ptr(),
            flags.as_mut_ptr(),
            logical.len(),
            rtl,
        )
    };
    assert_eq!(call(0, &mut logical, &mut flags, &mut rtl), TERMY_OK);
    assert!(!rtl);
    assert_eq!(logical, [0, 1, 2, 5, 4, 3]);
    assert_eq!(flags[3], TERMY_VISUAL_RTL);
    assert_eq!(flags[4], TERMY_VISUAL_RTL | TERMY_VISUAL_MIRRORED);
    assert_eq!(flags[0], 0);
    assert_eq!(
        call(1, &mut logical, &mut flags, &mut rtl),
        TERMY_ERR_NOT_FOUND,
        "logical order"
    );
    assert_eq!(
        unsafe { termy_terminal_visual_row(t, 0, null_mut(), null_mut(), 3, &mut rtl) },
        TERMY_ERR_BUFFER_TOO_SMALL
    );
    assert_eq!(termy_bidi_mirror('(' as u32), ')' as u32);
    assert_eq!(termy_bidi_mirror('a' as u32), 0);
    unsafe { termy_terminal_free(t) };
}
