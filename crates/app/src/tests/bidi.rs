//! Right-to-left rows in the window: clicks, selection and the cursor follow the cells as
//! displayed.

use super::*;

#[test]
fn a_double_click_selects_the_word_drawn_under_the_pointer() {
    // "ab שלום עולם": logical columns 3-6 hold שלום, 8-11 עולם; displayed, עולם takes
    // columns 3-6 and שלום 8-11.
    let mut rt = runtime("ab \u{5e9}\u{5dc}\u{5d5}\u{5dd} \u{5e2}\u{5d5}\u{5dc}\u{5dd}");
    click(&mut rt, (4, 0), 2);
    assert_eq!(rt.state.selected_text(), "\u{5e2}\u{5d5}\u{5dc}\u{5dd}");
    click(&mut rt, (10, 0), 2);
    assert_eq!(rt.state.selected_text(), "\u{5e9}\u{5dc}\u{5d5}\u{5dd}");
    click(&mut rt, (1, 0), 2);
    assert_eq!(rt.state.selected_text(), "ab");
}

#[test]
fn the_cursor_sits_on_its_cell_as_displayed() {
    // A right-to-left paragraph: the cursor after "אב" (logical column 2) shows left of them,
    // an I-beam on the right side of its cell when the cell reads right to left.
    let rt = runtime("\x1b[2 k\u{5d0}\u{5d1}\x1b[D");
    let caret = rt.state.pane().screen.caret.clone().unwrap();
    let cols = rt.state.pane().size.0;
    assert_eq!(caret.col, cols - 2);
    assert!(caret.rtl);
    let rt = runtime("plain");
    let caret = rt.state.pane().screen.caret.clone().unwrap();
    assert_eq!((caret.col, caret.rtl), (5, false));
}
