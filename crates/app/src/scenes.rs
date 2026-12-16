//! Canned screens for headless renders (`--scene NAME`): a real `Terminal` fed byte streams
//! like the ones programs write, with no shell behind it.

use std::fmt::Write;

use termy_engine::{Point, SelectionMode};

use crate::app::{Term, View};
use crate::layout::Axis;
use crate::tabs::Confirm;

/// A scene's name and how it changes the first state.
pub type Scene = (&'static str, fn(&mut Term));

pub const SCENES: &[Scene] = &[
    ("ls", |s| s.show(ls().as_bytes())),
    ("remote", |s| {
        s.show(ls().as_bytes());
        s.remote = Some(crate::remote::Window {
            alias: "build".into(),
            session: Some(1),
            paused: None,
        });
    }),
    ("reconnecting", |s| {
        s.show(ls().as_bytes());
        s.remote = Some(crate::remote::Window {
            alias: "build".into(),
            session: Some(1),
            paused: Some("Reconnecting… Input paused.".into()),
        });
    }),
    ("vim", |s| s.show(vim(false).as_bytes())),
    ("vim-insert", |s| s.show(vim(true).as_bytes())),
    ("unicode", |s| s.show(unicode().as_bytes())),
    ("tui", |s| s.show(tui().as_bytes())),
    ("sgr", |s| s.show(sgr().as_bytes())),
    ("colors", |s| s.show(colors().as_bytes())),
    ("links", |s| s.show(links().as_bytes())),
    ("bidi", |s| s.show(bidi().as_bytes())),
    ("line-sizes", |s| s.show(LINE_SIZES.as_bytes())),
    // A recorded byte stream, for comparing renders of real programs: TERMY_REPLAY=FILE, and
    // TERMY_REPLAY_GRID=COLSxROWS for the grid the program drew at (with a `--size` that fits it).
    ("replay", |s| {
        let grid = std::env::var("TERMY_REPLAY_GRID").unwrap_or_default();
        if let Some((cols, rows)) = grid.split_once('x')
            && let (Ok(cols), Ok(rows)) = (cols.parse(), rows.parse())
        {
            s.pane_mut().size = (cols, rows);
        }
        let path = std::env::var_os("TERMY_REPLAY").unwrap_or_default();
        match std::fs::read(&path) {
            Ok(bytes) => {
                // Fed after the theme, so colours the program sets (OSC 4, 10-12) stay set.
                s.show(b"");
                s.pane_mut().backend.with_terminal(|t| t.feed(&bytes));
                s.refresh(View::Keep, true);
            }
            Err(err) => s.show(format!("TERMY_REPLAY={}: {err}", path.display()).as_bytes()),
        }
    }),
    ("selection", selection),
    ("scrollback", scrollback),
    ("splits", splits),
    ("braille", |s| s.show(BRAILLE.as_bytes())),
    ("search", |s| {
        s.show(ls().as_bytes());
        s.toggle_search();
        s.search_type("staff");
    }),
    ("clipboard-ask", |s| {
        s.show(ls().as_bytes());
        s.confirm = Some(Confirm::ClipboardRead(s.tab().focus, b'c'));
    }),
    ("typing", |s| {
        s.show(PROMPT.as_bytes());
        if let crate::backend::Backend::Local(local) = &mut s.pane_mut().backend {
            local.echo = true;
        }
    }),
    ("update", crate::platform_scenes::update),
    ("update-latest", crate::platform_scenes::update_latest),
    ("themes", crate::platform_scenes::themes),
    ("debug-overlay", crate::platform_scenes::debug),
    ("link-preview", crate::platform_scenes::link_preview),
    ("scrollbar", crate::platform_scenes::scrollbar),
];

/// DECDHL, DECDWL and DECSWL rows, as vttest's banner pages draw them.
const LINE_SIZES: &str = "\x1b#3\x1b[1;33mDouble height\x1b[0m and width\r\n\
    \x1b#4\x1b[1;33mDouble height\x1b[0m and width\r\n\
    \x1b#6Double width \x1b[7m reverse \x1b[0m \x1b[4munderlined\x1b[0m\r\n\
    \x1b#5Single width, as every row is by default\r\n\
    \x1b#6\x1b[32m\u{2554}\u{2550}\u{2550}\u{2557} \x1b[0m box \u{2502} \u{2588}\u{2591}\r\n\
    \x1b[1;32mlasse@termy\x1b[0m:\x1b[1;34m~\x1b[0m$ ";

/// Diagonals meeting corner to corner, braille spinners (the font's dots) and braille graphs
/// (drawn, joining across cells), as TUIs and plotting tools write them.
const BRAILLE: &str = "\x1b[36m╱╲╱╲╱╲╱╲\x1b[0m  ╳╳╳╳  ╱╱╱  ╲╲╲\r\n\
    \x1b[36m╲╱╲╱╲╱╲╱\x1b[0m  ╳╳╳╳  ╱╱╱  ╲╲╲\r\n\r\n\
    \x1b[33m⠋\x1b[0m Building   \x1b[33m⠙⠹\x1b[0m Linking\r\n\r\n\
    \x1b[32m⢀⣀⣀⡠⠤⠒⠊⠉⠉⠑⠒⠤⢄⣀⣀⡀⢀⣀⣀⡠⠤⠒⠊⠉⠉⠑⠒⠤⢄⣀⣀⡀\x1b[0m  cpu\r\n\
    \x1b[35m⣿⣿⣷⣶⣦⣤⣄⣀⣀⣠⣤⣴⣶⣾⣿⣿⣿⣿⣷⣶⣦⣤⣄⣀⣀⣠⣤⣴⣶⣾⣿⣿\x1b[0m  mem\r\n\r\n\
    \x1b[1;32mlasse@termy\x1b[0m:\x1b[1;34m~\x1b[0m$ ";

pub const PROMPT: &str = "\x1b[1;32mlasse@termy\x1b[0m:\x1b[1;34m~/src/termy\x1b[0m$ ";

pub fn ls() -> String {
    let mut out = String::from(PROMPT);
    out.push_str("ls -la\r\ntotal 64\r\n");
    let entries = [
        (
            "drwxr-xr-x",
            " 9",
            "  288",
            "Dec 11 09:12",
            "\x1b[1;34m.\x1b[0m",
        ),
        (
            "drwxr-xr-x",
            "31",
            "  992",
            "Dec 10 18:40",
            "\x1b[1;34m..\x1b[0m",
        ),
        (
            "drwxr-xr-x",
            "13",
            "  416",
            "Dec 11 09:10",
            "\x1b[1;34m.git\x1b[0m",
        ),
        ("-rw-r--r--", " 1", " 1834", "Dec 10 21:02", "AGENTS.md"),
        (
            "-rw-r--r--",
            " 1",
            "19033",
            "Dec 10 23:51",
            "ARCHITECTURE.md",
        ),
        ("-rw-r--r--", " 1", "41272", "Dec 11 09:12", "Cargo.lock"),
        ("-rw-r--r--", " 1", " 1310", "Dec 11 09:12", "Cargo.toml"),
        ("-rw-r--r--", " 1", "  563", "Dec 10 20:17", "README.md"),
        (
            "-rwxr-xr-x",
            " 1",
            " 2190",
            "Dec 10 20:17",
            "\x1b[1;32mbuild.sh\x1b[0m",
        ),
        ("-rw-r--r--", " 1", " 1675", "Dec 10 22:44", "config.toml"),
        (
            "drwxr-xr-x",
            " 5",
            "  160",
            "Dec 10 20:17",
            "\x1b[1;34mcrates\x1b[0m",
        ),
        (
            "lrwxr-xr-x",
            " 1",
            "   11",
            "Dec 10 20:17",
            "\x1b[1;36mlatest\x1b[0m -> crates/app",
        ),
        (
            "drwxr-xr-x",
            "12",
            "  384",
            "Dec 10 20:16",
            "\x1b[1;34mold\x1b[0m",
        ),
        (
            "-rw-r--r--",
            " 1",
            "88412",
            "Dec 11 08:58",
            "\x1b[1;31mrelease.tar.gz\x1b[0m",
        ),
    ];
    for (mode, links, size, date, name) in entries {
        let _ = write!(out, "{mode} {links} lasse staff {size} {date} {name}\r\n");
    }
    out.push_str(PROMPT);
    out.push_str("git log --oneline -3\r\n");
    for (sha, msg) in [
        (
            "984f4866",
            "engine/session: drain output that lands after the child's exit",
        ),
        ("f208e2f5", "engine: behaviour, robustness and reflow tests"),
        (
            "eb0abc73",
            "engine/session: Pty + Terminal + one poll-driven IO thread",
        ),
    ] {
        let _ = write!(out, "\x1b[33m{sha}\x1b[0m {msg}\r\n");
    }
    out.push_str(PROMPT);
    out
}

/// A full-screen editor on the alternate screen: numbered, highlighted lines, the `~` filler,
/// an inverse status line and the cursor where the editor puts it (block in normal mode, bar in
/// insert mode).
pub fn vim(insert: bool) -> String {
    let mut out = String::from("\x1b]2;vim src/lib.rs\x07\x1b[?1049h\x1b[H\x1b[2J");
    let code: [&str; 14] = [
        "\x1b[35muse\x1b[0m std::io::{\x1b[33mself\x1b[0m, Read};",
        "",
        "\x1b[90m/// Counts the lines a reader yields.\x1b[0m",
        "\x1b[35mpub fn\x1b[0m \x1b[34mcount_lines\x1b[0m(r: &\x1b[35mmut impl\x1b[0m Read) -> io::Result<\x1b[33musize\x1b[0m> {",
        "    \x1b[35mlet mut\x1b[0m buf = [\x1b[33m0u8\x1b[0m; \x1b[33m64\x1b[0m * \x1b[33m1024\x1b[0m];",
        "    \x1b[35mlet mut\x1b[0m lines = \x1b[33m0\x1b[0m;",
        "    \x1b[35mloop\x1b[0m {",
        "        \x1b[35mlet\x1b[0m n = r.read(&\x1b[35mmut\x1b[0m buf)?;",
        "        \x1b[35mif\x1b[0m n == \x1b[33m0\x1b[0m { \x1b[35mreturn\x1b[0m Ok(lines); }",
        "        lines += buf[..n].iter().filter(|&&b| b == \x1b[32mb'\\n'\x1b[0m).count();",
        "    }",
        "}",
        "",
        "\x1b[4:3;58:2::255:85:85mcount_lnes\x1b[0m(&\x1b[35mmut\x1b[0m io::stdin())",
    ];
    for (i, line) in code.iter().enumerate() {
        let _ = write!(out, "\x1b[{};1H\x1b[90m{:>3} \x1b[0m{line}", i + 1, i + 1);
    }
    for row in code.len() + 1..=22 {
        let _ = write!(out, "\x1b[{row};1H\x1b[34m~\x1b[0m");
    }
    let mode = if insert {
        "\x1b[1m-- INSERT --\x1b[0m"
    } else {
        ""
    };
    let _ = write!(
        out,
        "\x1b[23;1H\x1b[7m{:<62}{:<18}\x1b[0m",
        " src/lib.rs [+]", "8,17          All"
    );
    let _ = write!(out, "\x1b[24;1H{mode}");
    let shape = if insert { 6 } else { 2 };
    let _ = write!(out, "\x1b[{shape} q\x1b[8;21H");
    out
}

/// Wide CJK and emoji, combining marks, right-to-left text, box drawing and block elements.
/// Right-to-left text as `cat` shows it: Hebrew and Arabic in English sentences, numbers and
/// brackets, a wrapped paragraph, right-to-left and autodetected paragraphs, and the other
/// joining scripts.
pub fn bidi() -> String {
    let mut out = String::from(PROMPT);
    out.push_str("cat bidi.txt\r\n");
    for line in [
        "Hebrew:   the word שלום means peace, עולם is world.",
        "Arabic:   مرحبا بالعالم means hello world (joined letters).",
        "Numbers:  פרק 12 עמוד 345 / الصفحة ١٢٣ من ٤٥٦",
        "Brackets: [עברית (מוטה) כאן] and «النص (العربي)»",
        "Mixed:    car is AUTO in hebrew: מכונית is מכונית.",
        "Syriac:   ܫܠܡܐ ܥܠܡܐ   Thaana: ދިވެހި   N'Ko: ߒߞߏ ߞߊ߲",
        "Wrapped:  זוהי שורה ארוכה בעברית שנמשכת אל מעבר לרוחב המסוף ונעטפת לשורה הבאה בלי שבירה.",
    ] {
        out.push_str(line);
        out.push_str("\r\n");
    }
    // A right-to-left paragraph (SCP 2), then autodetection (DECSET 2501) back on the default.
    out.push_str("\x1b[2 kשלום, world! זו פסקה מימין לשמאל.\r\n\x1b[0 k");
    out.push_str(
        "\x1b[?2501hمرحبا: autodetected right to left.\r\nplain English stays left.\r\n\x1b[?2501l",
    );
    out.push_str(PROMPT);
    out
}

pub fn unicode() -> String {
    let mut out = String::from(PROMPT);
    out.push_str("cat unicode.txt\r\n");
    for line in [
        "CJK:      漢字かなカナ 한국어 — 全角ＡＢＣ",
        "Emoji:    🦀 Rust  🚀 fast  ✅ done  👍🏽 skin tone  🇩🇰 flag  👨‍👩‍👧 family",
        "Accents:  café naïve e\u{301} a\u{308} Å ñ ø ß  Ελληνικά  Кириллица",
        "Symbols:  → ← ↑ ↓ ⇒ ∀ ∃ ∑ √ ∞ ≠ ≤ ≥ ± × ÷ • … € £ ¥ © ®",
        "Hebrew:   שלום עולם (laid out right to left)",
    ] {
        out.push_str(line);
        out.push_str("\r\n");
    }
    out.push_str("\r\n");
    for line in [
        "╭──────────────┬─────────────╮  ┏━━━━━━┓  ╔══════╗",
        "│ \x1b[1mcrate\x1b[0m        │ \x1b[1mlines\x1b[0m       │  ┃ bold ┃  ║ twin ║",
        "├──────────────┼─────────────┤  ┗━━━━━━┛  ╚══════╝",
        "│ engine       │ 9 214       │  ░░▒▒▓▓██  ▁▂▃▄▅▆▇█",
        "│ app          │ 1 702       │  ▏▎▍▌▋▊▉█  ▀▄▌▐",
        "╰──────────────┴─────────────╯",
    ] {
        out.push_str(line);
        out.push_str("\r\n");
    }
    out.push_str(PROMPT);
    out
}

/// The marks agent TUIs draw (Claude Code's logo, tool calls, spinner and footer), powerline
/// caps, Nerd Font icons with and without a blank cell after them, and words of scripts that
/// shape across their cells.
pub fn tui() -> String {
    let mut out = String::from(PROMPT);
    out.push_str("claude\r\n");
    let (ok, err, warm, dim, off) = (
        "\x1b[38;2;95;215;95m",
        "\x1b[38;2;255;107;128m",
        "\x1b[38;2;215;119;87m",
        "\x1b[2m",
        "\x1b[0m",
    );
    for line in [
        format!("{warm} ▐▛███▜▌{off}   \x1b[1mClaude Code\x1b[0m v2.1"),
        format!("{warm}▝▜█████▛▘{off}  Opus · ~/src/termy"),
        format!("{warm}  ▘▘ ▝▝{off}"),
        format!("{dim}{}{off}", "╌".repeat(60)),
        format!("{dim}>{off} fix the failing test in search.rs"),
        format!("{ok}⏺{off} Read(\x1b[1mcrates/app/src/search.rs{off})"),
        format!("  {dim}⎿{off}  Read 200 lines {dim}(ctrl+r to expand){off}"),
        format!("{ok}⏺{off} Update(\x1b[1msearch.rs{off})"),
        format!(
            "  {dim}⎿{off}  \x1b[48;2;61;28;28m 42 -  let top = t.viewport_line(0);      {off}"
        ),
        format!("     \x1b[48;2;28;61;28m 42 +  let top = t.viewport_line(0).max(1); {off}"),
        format!("{err}⏺{off} Bash(cargo test)"),
        format!("  {dim}⎿{off}  {err}error: 1 test failed{off}  ☐ fix it  ☒ read it  ✔ ✗"),
        format!(
            "{warm}✻ Thinking…{off} {dim}(3s · ↑ 296 tokens · esc to interrupt){off}  · ✢ ✳ ✶ ✽"
        ),
        format!("{dim}{}{off}", "─".repeat(60)),
        format!("> \x1b[7m {off}"),
        format!("{dim}{}{off}", "─".repeat(60)),
        format!(
            "  \x1b[38;2;95;135;255m⏵⏵ accept edits on{off} {dim}(shift+tab to cycle){off}  ⧉ In search.rs"
        ),
        format!("  \x1b[38;2;72;150;140m⏸ plan mode on{off}  ⏴ ⏶ ⏷ ⏹"),
        format!(
            "\x1b[34m\u{e0b6}\x1b[30;44m termy {off}\x1b[34;42m\u{e0b0}\x1b[30m main {off}\x1b[32m\u{e0b4}{off}"
        ),
        format!(
            "\x1b[34m\u{f07b}{off} ~/src/termy \x1b[35m\u{e0a0} main{off} \x1b[38;2;222;165;132m\u{e7a8}{off} 1.92 \u{f09b} github \u{f00c}ok \u{f00d}no \u{f071}warn"
        ),
        "हिन्दी नमस्ते  ภาษาไทย น้ำ กำลัง  বাংলা  ភាសាខ្មែរ".to_owned(),
    ] {
        out.push_str(&line);
        out.push_str("\r\n");
    }
    out.push_str(PROMPT);
    out
}

/// Every SGR attribute the renderer draws.
pub fn sgr() -> String {
    let mut out = String::from(PROMPT);
    out.push_str("./sgr-test\r\n");
    for (seq, name) in [
        ("1", "bold"),
        ("2", "faint"),
        ("3", "italic"),
        ("1;3", "bold italic"),
        ("4", "underline"),
        ("4:2", "double underline"),
        ("4:3", "curly underline"),
        ("4:4", "dotted underline"),
        ("4:5", "dashed underline"),
        ("4:3;58:5:196", "curly red underline"),
        ("9", "strikethrough"),
        ("53", "overline"),
        ("7", "inverse"),
        ("8", "invisible"),
        ("1;4;9;31", "bold underline strike red"),
        ("30;47", "black on white"),
        ("97;44", "bright white on blue"),
        ("38;2;255;128;0;48;2;30;30;60", "truecolor orange on navy"),
    ] {
        let _ = write!(out, "  {seq:<28} \x1b[{seq}m{name}\x1b[0m\r\n");
    }
    out.push_str(PROMPT);
    out
}

/// The 16 ANSI colours, the 256-colour cube and ramp, and a truecolor gradient.
pub fn colors() -> String {
    let mut out = String::from(PROMPT);
    out.push_str("./colors\r\n");
    for base in [0, 8] {
        for i in base..base + 8 {
            let _ = write!(out, "\x1b[48;5;{i}m  {i:>2}  \x1b[0m");
        }
        out.push_str("\r\n");
    }
    out.push_str("\r\n");
    for row in 0..6 {
        for col in 0..36 {
            let i = 16 + row * 36 + col;
            let _ = write!(out, "\x1b[48;5;{i}m  ");
        }
        out.push_str("\x1b[0m\r\n");
    }
    for i in 232..256 {
        let _ = write!(out, "\x1b[48;5;{i}m   ");
    }
    out.push_str("\x1b[0m\r\n\r\n");
    for i in 0..80u32 {
        let t = i * 255 / 79;
        let _ = write!(out, "\x1b[48;2;{};{};{}m ", t, 255 - t, 128);
    }
    out.push_str("\x1b[0m\r\n");
    for i in 0..80u32 {
        let t = i * 255 / 79;
        let _ = write!(out, "\x1b[38;2;{};{};255m█", 255 - t, t);
    }
    out.push_str("\x1b[0m\r\n");
    out.push_str(PROMPT);
    out
}

/// Output with OSC 8 hyperlinks: a compiler's file links and a URL.
pub fn links() -> String {
    let link = |uri: &str, text: &str| format!("\x1b]8;;{uri}\x1b\\{text}\x1b]8;;\x1b\\");
    let mut out = String::from(PROMPT);
    out.push_str("cargo build\r\n");
    out.push_str("\x1b[1;33mwarning\x1b[0m\x1b[1m: unused variable: `cols`\x1b[0m\r\n");
    out.push_str(&format!(
        "  \x1b[1;34m-->\x1b[0m {}\r\n",
        link(
            "file:///home/lasse/src/termy/crates/app/src/view.rs",
            "crates/app/src/view.rs:14:10"
        )
    ));
    out.push_str("   \x1b[1;34m|\x1b[0m\r\n");
    out.push_str("\x1b[1;34m14\x1b[0m \x1b[1;34m|\x1b[0m     let (cols, rows) = (s.size.0, s.screen.rows().len() as u16);\r\n");
    out.push_str("   \x1b[1;34m|\x1b[0m          \x1b[1;33m^^^^\x1b[0m\r\n\r\n");
    out.push_str(&format!(
        "Docs: {}\r\n",
        link(
            "https://github.com/anomalyco/rune",
            "github.com/anomalyco/rune"
        )
    ));
    out.push_str(&format!(
        "Report: {}\r\n",
        link(
            "https://github.com/lassejlv/termy/pull/489",
            "lassejlv/termy#489"
        )
    ));
    out.push_str(PROMPT);
    out
}

/// `ls` with lines 3 to 5 selected across a line break, as a drag leaves it.
/// Three tabs, the second split right: `ls` beside vim, the vim pane focused.
fn splits(s: &mut Term) {
    s.show(PROMPT.as_bytes());
    s.pane_mut().title = "cargo test".to_owned();
    s.new_tab();
    s.show(ls().as_bytes());
    s.split(Axis::Row);
    s.show(vim(false).as_bytes());
    s.new_tab();
    s.show(PROMPT.as_bytes());
    s.select_tab(1);
}

fn selection(s: &mut Term) {
    s.show(ls().as_bytes());
    s.select_start(Point { line: 4, col: 11 }, SelectionMode::Simple);
    s.select_extend(Point { line: 7, col: 46 });
}

/// Three hundred lines of output, the view scrolled back twenty lines into history.
fn scrollback(s: &mut Term) {
    let mut out = String::new();
    for i in 1..=300 {
        let _ = write!(
            out,
            "\x1b[90m{i:>4}\x1b[0m  line {i} of the build log: \x1b[32mok\x1b[0m compiling crate-{i}\r\n"
        );
    }
    out.push_str(PROMPT);
    s.show(out.as_bytes());
    s.refresh(View::By(20), false);
}
