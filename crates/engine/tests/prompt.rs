//! OSC 133 beyond the marks: fresh lines, prompt kinds, the prompt state, kitty's command
//! line, click-to-move (click_events, cl, special_key) and clearing the prompt on resize.

mod common;

use common::*;
use termy_engine::{Direction, ShellMarks, Terminal};

fn osc(body: &str) -> String {
    format!("\x1b]133;{body}\x1b\\")
}

fn marks(t: &Terminal, y: u16) -> ShellMarks {
    t.viewport_row(y).marks()
}

/// A terminal with `before` on screen, then a prompt (`$ ` after OSC 133;`a`) and `input`.
fn at_prompt(cols: u16, rows: u16, before: &str, a: &str, input: &str) -> Terminal {
    let mut t = term(cols, rows);
    t.feed(before.as_bytes());
    t.feed(format!("{}$ {}{input}", osc(a), osc("B")).as_bytes());
    t
}

fn line(t: &Terminal, y: u16) -> u64 {
    t.viewport_line(y)
}

#[test]
fn fresh_line() {
    let mut t = run(10, 4, "ab");
    t.feed(osc("L").as_bytes());
    assert_eq!(pos(&t), (0, 1));
    t.feed(osc("L").as_bytes());
    assert_eq!(pos(&t), (0, 1), "at the start of a line: nothing");
    t.feed(b"0123456789");
    t.feed(osc("L").as_bytes());
    assert_eq!(pos(&t), (0, 2), "a full row with a pending wrap");

    let mut t = run(10, 4, "out");
    t.feed(osc("A").as_bytes());
    assert_eq!(pos(&t), (0, 1), "A starts a fresh line");
    assert!(marks(&t, 1).contains(ShellMarks::PROMPT) && marks(&t, 0).is_empty());
    t.feed(format!("$ x{}", osc("N")).as_bytes());
    assert_eq!(pos(&t), (0, 2), "so does N");
    assert!(marks(&t, 2).contains(ShellMarks::PROMPT));
    t.feed(format!("$ {}", osc("P;k=i")).as_bytes());
    assert_eq!(pos(&t), (2, 2), "P does not");
}

#[test]
fn prompt_kinds() {
    let mut t = term(20, 6);
    t.feed(
        format!(
            "{}$ for x{}\r\n{}> do{}",
            osc("A"),
            osc("B"),
            osc("A;k=s"),
            osc("B")
        )
        .as_bytes(),
    );
    t.feed(format!("{}  right", osc("P;k=r")).as_bytes());
    t.feed(format!("\r\n{}>> {}", osc("P;k=c"), osc("B")).as_bytes());
    assert!(marks(&t, 0).contains(ShellMarks::PROMPT));
    for y in [1, 2] {
        assert!(marks(&t, y).contains(ShellMarks::CONTINUATION), "row {y}");
        assert!(!marks(&t, y).contains(ShellMarks::PROMPT), "row {y}");
    }
    assert_eq!(
        t.prompt_line(None, Direction::Backward),
        Some(0),
        "jumps skip secondary prompts"
    );
    t.feed(osc("Z").as_bytes());
    assert!(t.at_prompt(), "unknown commands are ignored");
}

#[test]
fn the_prompt_state() {
    let mut t = term(20, 6);
    assert!(!t.at_prompt());
    t.feed(osc("A").as_bytes());
    assert!(t.at_prompt());
    t.feed(format!("$ {}ls\r\n", osc("B")).as_bytes());
    assert!(t.at_prompt(), "until C");
    t.feed(osc("C").as_bytes());
    assert!(!t.at_prompt());
    t.feed(format!("a\r\n{}{}", osc("D;0;aid=7"), osc("A")).as_bytes());
    assert_eq!(
        t.viewport_row(2).exit_status(),
        Some(0),
        "options after the status"
    );
    assert!(t.at_prompt());
    t.feed(b"\x1b[?1049h");
    assert!(!t.at_prompt(), "never on the alternate screen");
    t.feed(b"\x1b[?1049l");
    assert!(t.at_prompt());
    t.feed(osc("D;aid=7").as_bytes());
    assert!(!t.at_prompt());
    assert_eq!(
        t.viewport_row(2).exit_status(),
        None,
        "D without a status records none"
    );

    // I: the command line ends with its line.
    t.feed(format!("{}$ {}a very long command", osc("A"), osc("I")).as_bytes());
    assert!(t.at_prompt(), "soft wraps stay on the line");
    t.feed(b"\r\n");
    assert!(!t.at_prompt(), "the next line is output");
    t.feed(b"\x1bc");
    assert!(!t.at_prompt());
}

#[test]
fn a_prompt_ends_output_wrapped_onto_its_row() {
    let mut t = term(10, 4);
    t.feed(b"0123456789abc\r");
    assert!(t.viewport_row(0).wrapped());
    t.feed(osc("A").as_bytes());
    assert_eq!(pos(&t), (0, 1));
    assert!(!t.viewport_row(0).wrapped());
}

#[test]
fn command_lines() {
    let mut t = term(20, 4);
    let mut cmd = |body: &str| {
        t.feed(osc(&format!("C;{body}")).as_bytes());
        t.command_line().map(str::to_owned)
    };
    assert_eq!(cmd("cmdline=echo\\ a\\;b").as_deref(), Some("echo a;b"));
    assert_eq!(
        cmd("cmdline=printf $'x\\ty\\n\\x41\\101\\e' 'it'\\''s'").as_deref(),
        Some("printf x\ty\nAA it's")
    );
    assert_eq!(
        cmd("cmdline_url=git%20log%20%2D%2Doneline").as_deref(),
        Some("git log --oneline")
    );
    assert_eq!(
        cmd("cmdline_url=a%1b%5b31mred").as_deref(),
        Some("a[31mred"),
        "controls dropped"
    );
    assert_eq!(cmd("").as_deref(), None);
    let long = cmd(&format!("cmdline={}", "é".repeat(3000))).unwrap();
    assert_eq!(long.len(), 4096);
    t.feed(b"\x1bc");
    assert_eq!(t.command_line(), None);
}

#[test]
fn click_events() {
    let mut t = at_prompt(20, 6, "out\r\n", "A;click_events=1", "ls");
    assert!(t.click_prompt(line(&t, 1), 9));
    assert_eq!(reply(&mut t), "\x1b[<0;10;2M", "screen coordinates");
    assert!(!t.click_prompt(line(&t, 0), 1), "above the prompt");
    assert!(
        t.click_prompt(line(&t, 4), 0),
        "below it: the shell decides"
    );
    assert_eq!(reply(&mut t), "\x1b[<0;1;5M");
    assert!(!t.click_prompt(line(&t, 5) + 1, 0), "off the screen");

    let mut t = at_prompt(20, 6, "out\r\n", "A;click_events=2", "for x");
    t.feed(format!("\r\n{}> {}do", osc("A;k=s"), osc("B")).as_bytes());
    assert!(t.click_prompt(line(&t, 1), 3));
    assert_eq!(reply(&mut t), "\x1b[<0;4;1M", "relative to the prompt");
    assert!(t.click_prompt(line(&t, 3), 0));
    assert_eq!(
        reply(&mut t),
        "\x1b[<0;1;2M",
        "relative to the secondary prompt above"
    );
    t.feed(b"\x1b[?25l");
    assert!(
        !t.click_prompt(line(&t, 2), 0),
        "not while the cursor is hidden"
    );
    t.feed(b"\x1b[?25h");
    t.feed(osc("C").as_bytes());
    assert!(!t.click_prompt(line(&t, 2), 0), "not while a command runs");

    let mut t = at_prompt(20, 6, "", "A", "ls");
    assert!(!t.click_prompt(line(&t, 0), 0), "the shell did not ask");
    t.feed(format!("\r{}", osc("A;click_events=0")).as_bytes());
    assert!(!t.click_prompt(line(&t, 0), 0));
    assert_eq!(reply(&mut t), "");
}

#[test]
fn cl_line_moves_with_arrows() {
    let mut t = at_prompt(20, 4, "", "A;cl=line", "hello world");
    assert!(t.click_prompt(line(&t, 0), 8));
    assert_eq!(reply(&mut t), "\x1b[D".repeat(5), "to the w");
    t.feed(b"\x1b[5D\x1b[?1h");
    assert!(t.click_prompt(line(&t, 0), 17));
    assert_eq!(
        reply(&mut t),
        "\x1bOC".repeat(5),
        "past the end: to the end, DECCKM arrows"
    );
    assert!(t.click_prompt(line(&t, 0), 0));
    assert_eq!(
        reply(&mut t),
        "\x1bOD".repeat(8),
        "on the prompt: as far as the shell lets it"
    );
    assert!(
        t.click_prompt(line(&t, 3), 0),
        "a line below: the end of this one"
    );
    assert_eq!(reply(&mut t), "\x1bOC".repeat(5));

    // Wide characters are one press, the right half included; soft wraps join rows.
    let mut t = at_prompt(10, 4, "", "A;cl=line", "a\u{4e2d}b0123456789");
    assert_eq!(pos(&t), (6, 1));
    assert!(t.click_prompt(line(&t, 0), 4));
    assert_eq!(
        reply(&mut t),
        "\x1b[D".repeat(12),
        "to the right half of the wide character"
    );
    assert!(t.click_prompt(line(&t, 0), 5));
    assert_eq!(reply(&mut t), "\x1b[D".repeat(11), "to b");

    // kitty's special keys.
    let mut t = at_prompt(20, 4, "", "A;cl=line;special_key=1", "abc");
    assert!(t.click_prompt(line(&t, 0), 2));
    assert_eq!(reply(&mut t), "\x1b[1;1u".repeat(3));
}

#[test]
fn cl_multiple_crosses_lines() {
    // fish indents continuation lines with empty cells.
    let mut t = at_prompt(20, 4, "", "A;cl=m", "if x");
    t.feed(b"\r\n\x1b[2Cb");
    assert_eq!(pos(&t), (3, 1));
    assert!(t.click_prompt(line(&t, 0), 5));
    assert_eq!(reply(&mut t), "\x1b[D".repeat(3), "b, the line break, x");
    assert!(t.click_prompt(line(&t, 1), 0));
    assert_eq!(reply(&mut t), "\x1b[D", "the indent is not text");
    t.feed(b"\x1b[3D");
    assert!(t.click_prompt(line(&t, 1), 9));
    assert_eq!(reply(&mut t), "\x1b[C", "from the indent, past b");

    let mut t = at_prompt(20, 4, "", "A;cl=line", "if x");
    t.feed(b"\r\n\x1b[2Cb");
    assert!(t.click_prompt(line(&t, 0), 5));
    assert_eq!(
        reply(&mut t),
        "\x1b[D",
        "cl=line stays on the cursor's line"
    );
}

#[test]
fn resize_clears_the_prompt_the_shell_redraws() {
    let output = "0123456789abcdef\r\n";
    let mut t = at_prompt(10, 6, output, "A", "hello");
    t.resize(8, 6);
    assert_eq!(
        grid(&t)[..3],
        ["01234567", "89abcdef", "........"],
        "output reflows, the prompt is blank"
    );
    assert!(marks(&t, 2).contains(ShellMarks::PROMPT), "marks stay");
    assert_eq!(pos(&t), (7, 2), "the cursor stays on the prompt's row");
    assert!(t.at_prompt());

    let mut t = at_prompt(10, 6, output, "A;redraw=0", "hello");
    t.resize(8, 6);
    assert_eq!(grid(&t)[2], "$ hello.", "redraw=0: kept");

    // redraw=last (bash): only the cursor's line.
    let mut t = term(10, 6);
    t.feed(format!("{}user@host\r\n$ {}hello", osc("A;redraw=last"), osc("B")).as_bytes());
    t.resize(9, 6);
    assert_eq!(grid(&t)[..2], ["user@host", "........."]);

    let mut t = at_prompt(10, 6, output, "A", "ls");
    t.feed(format!("\r\n{}files", osc("C")).as_bytes());
    t.resize(8, 6);
    assert_eq!(
        grid(&t)[2..4],
        ["$ ls....", "files..."],
        "a running command's screen is kept"
    );

    let mut t = at_prompt(10, 6, output, "A", "a long command");
    assert_eq!(pos(&t), (6, 3));
    t.resize(10, 4);
    assert_eq!(
        grid(&t)[..3],
        ["0123456789", "abcdef....", ".........."],
        "a height change clears too"
    );
    assert_eq!(pos(&t), (6, 3));
}

#[test]
fn the_prompt_keeps_its_line_through_a_resize() {
    let mut t = at_prompt(10, 6, "", "A", "x");
    t.feed(osc("I").as_bytes());
    t.resize(12, 6);
    assert!(t.at_prompt());
    t.feed(b"\r\n");
    assert!(!t.at_prompt());
}
