//! Real and minimized TUI output streams replayed into the engine, each checked against its committed
//! text, attribute, cursor and mode snapshot. Streams live in `tests/data/tui/<name>.txt`: `#` comment
//! lines, then `size C R`, `cell W H` (pixels), `out <bytes>` (escapes \e \r \n \t \\ \xNN) and
//! `resize C R` lines, then `--- snapshot` and the expected snapshot. Set `TERMY_BLESS=1` to rewrite
//! the snapshots from the current engine.

use std::fmt::Write;
use std::path::PathBuf;

use termy_engine::{
    Attrs, CellFlags, Color, CursorShape, LineSize, MouseEncoding, MouseMode, RowView, Style,
    Terminal, TerminalOptions, Underline,
};

const SEPARATOR: &str = "--- snapshot";

fn unescape(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            let mut buf = [0; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            continue;
        }
        match chars.next() {
            Some('e') => out.push(0x1b),
            Some('r') => out.push(b'\r'),
            Some('n') => out.push(b'\n'),
            Some('t') => out.push(b'\t'),
            Some('\\') => out.push(b'\\'),
            Some('x') => {
                let hex: String = chars.by_ref().take(2).collect();
                out.push(u8::from_str_radix(&hex, 16).expect("bad \\x escape"));
            }
            other => panic!("unknown escape \\{other:?}"),
        }
    }
    out
}

fn size(args: &str) -> (u16, u16) {
    let mut it = args.split(' ').map(|v| v.parse().expect("bad size"));
    (it.next().unwrap(), it.next().unwrap())
}

/// Replays a stream and returns the terminal it leaves.
fn replay(stream: &str) -> Terminal {
    replay_steps(stream, |_| {})
}

fn replay_steps(stream: &str, mut step: impl FnMut(&mut Terminal)) -> Terminal {
    let mut term: Option<Terminal> = None;
    for line in stream
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        let (cmd, args) = line.split_once(' ').unwrap_or((line, ""));
        match cmd {
            "size" => {
                let (cols, rows) = size(args);
                term = Some(Terminal::new(TerminalOptions {
                    cols,
                    rows,
                    scrollback_lines: 100,
                    ..Default::default()
                }));
            }
            "out" => term
                .as_mut()
                .expect("out before size")
                .feed(&unescape(args)),
            "cell" => {
                let (w, h) = size(args);
                term.as_mut()
                    .expect("cell before size")
                    .set_cell_pixel_size(w, h);
            }
            "resize" => {
                let (cols, rows) = size(args);
                term.as_mut()
                    .expect("resize before size")
                    .resize(cols, rows);
            }
            _ => panic!("unknown stream line {line:?}"),
        }
        step(term.as_mut().unwrap());
    }
    term.expect("stream without size")
}

fn color(c: Color) -> String {
    match c {
        Color::Default => String::new(),
        Color::Indexed(i) => i.to_string(),
        Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
    }
}

fn describe(style: &Style, link: Option<&str>) -> String {
    let mut d = String::new();
    for (name, c) in [
        ("fg", style.fg),
        ("bg", style.bg),
        ("ul", style.underline_color),
    ] {
        if c != Color::Default {
            let _ = write!(d, " {name}={}", color(c));
        }
    }
    for (flag, name) in [
        (Attrs::BOLD, "bold"),
        (Attrs::FAINT, "faint"),
        (Attrs::ITALIC, "italic"),
        (Attrs::BLINK, "blink"),
        (Attrs::INVERSE, "inverse"),
        (Attrs::INVISIBLE, "invisible"),
        (Attrs::STRIKE, "strike"),
        (Attrs::OVERLINE, "overline"),
    ] {
        if style.attrs.contains(flag) {
            let _ = write!(d, " {name}");
        }
    }
    d.push_str(match style.attrs.underline() {
        Underline::None => "",
        Underline::Single => " underline",
        Underline::Double => " double-underline",
        Underline::Curly => " curly",
        Underline::Dotted => " dotted",
        Underline::Dashed => " dashed",
    });
    if let Some(uri) = link {
        let _ = write!(d, " link={uri}");
    }
    d
}

/// One row as `label|text` (wide characters once, trailing blanks trimmed; `~` after the label marks
/// a soft-wrapped row), then a line of `@x0-x1 style` runs when any cell is styled or linked.
fn row(t: &Terminal, label: &str, row: RowView<'_>, out: &mut String) {
    let mut text = String::new();
    let mut runs: Vec<(u16, u16, String)> = Vec::new();
    for x in 0..row.cols() {
        let cell = row.cell(x);
        if !cell.flags().contains(CellFlags::WIDE_SPACER) {
            match t.grapheme(&cell) {
                Some(g) => text.push_str(g),
                None => text.push(cell.char().unwrap_or(' ')),
            }
        }
        let desc = describe(t.style(cell.style()), t.hyperlink(&cell).map(|l| l.uri()));
        match runs.last_mut() {
            Some((_, end, d)) if *end + 1 == x && *d == desc => *end = x,
            _ => runs.push((x, x, desc)),
        }
    }
    let size = match row.line_size() {
        LineSize::Single => "",
        LineSize::DoubleWidth => " double-width",
        LineSize::DoubleHeightTop => " double-height-top",
        LineSize::DoubleHeightBottom => " double-height-bottom",
    };
    let wrap = if row.wrapped() { '~' } else { ' ' };
    let _ = writeln!(out, "{label}{wrap}|{}{size}", text.trim_end());
    let styled: Vec<String> = runs
        .into_iter()
        .filter(|(_, _, d)| !d.is_empty())
        .map(|(a, b, d)| format!("@{a}-{b}{d}"))
        .collect();
    if !styled.is_empty() {
        let _ = writeln!(out, "     {}", styled.join(";"));
    }
}

fn snapshot(t: &Terminal) -> String {
    let mut out = String::new();
    let c = t.cursor();
    let shape = match c.shape {
        CursorShape::Block => "block",
        CursorShape::Underline => "underline",
        CursorShape::Bar => "bar",
    };
    let _ = writeln!(
        out,
        "cursor {},{} {} {shape}{}",
        c.x,
        c.y,
        if c.visible { "visible" } else { "hidden" },
        if c.blinking { " blinking" } else { "" }
    );
    let m = t.input_modes();
    let mouse = match m.mouse {
        MouseMode::None => "none",
        MouseMode::X10 => "x10",
        MouseMode::Normal => "normal",
        MouseMode::ButtonEvent => "button",
        MouseMode::AnyEvent => "any",
    };
    let encoding = match m.mouse_encoding {
        MouseEncoding::X10 => "x10",
        MouseEncoding::Sgr => "sgr",
        MouseEncoding::Urxvt => "urxvt",
        MouseEncoding::Utf8 => "utf8",
        MouseEncoding::SgrPixels => "sgr-pixels",
    };
    let flag = |on: bool| u8::from(on);
    let _ = writeln!(
        out,
        "modes alt={} sync={} app-cursor={} app-keypad={} paste={} focus={} mouse={mouse}/{encoding} kitty={}",
        flag(t.is_alt_screen()),
        flag(t.synchronized_output()),
        flag(m.app_cursor),
        flag(m.app_keypad),
        flag(m.bracketed_paste),
        flag(m.focus_events),
        m.kitty_flags
    );
    let _ = writeln!(out, "title {:?}", t.title());
    let lines = t.lines();
    let history = t.history_len();
    let _ = writeln!(out, "history {history}");
    for (i, line) in (lines.start..lines.start + history as u64).enumerate() {
        let label = format!("h{:02}", history - i);
        row(t, &label, t.line_row(line).expect("history line"), &mut out);
    }
    let _ = writeln!(out, "screen {}x{}", t.cols(), t.rows());
    for y in 0..t.rows() {
        row(t, &format!("{y:03}"), t.viewport_row(y), &mut out);
    }
    images(t, &mut out);
    out
}

/// When the stream left images: each visible placement in draw order, with an FNV-1a hash of
/// the pixels it shows.
fn images(t: &Terminal, out: &mut String) {
    if t.image_count() == 0 {
        return;
    }
    let mut placements = Vec::new();
    t.image_placements(&mut placements);
    let _ = writeln!(
        out,
        "images {} placements {}",
        t.image_count(),
        placements.len()
    );
    for p in &placements {
        let img = t.image(p.image).expect("placed image");
        let hash = img.rgba.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| {
            (h ^ b as u64).wrapping_mul(0x100_0000_01b3)
        });
        let [dl, dt, dw, dh] = p.dest;
        let [sx, sy, sw, sh] = p.src;
        let _ = writeln!(
            out,
            "  {}/{} at {},{} {}x{} z={} dest={dl},{dt},{dw},{dh} src={sx},{sy},{sw},{sh} image={}x{} {hash:016x}",
            p.id, p.placement, p.x, p.y, p.cols, p.rows, p.z, img.width, img.height
        );
    }
}

fn check(name: &str) {
    let path: PathBuf = [env!("CARGO_MANIFEST_DIR"), "tests", "data", "tui"]
        .iter()
        .collect::<PathBuf>()
        .join(format!("{name}.txt"));
    let file = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let marker = format!("\n{SEPARATOR}\n");
    let (stream, expected) = match file.split_once(&marker) {
        Some((s, e)) => (s, Some(e)),
        None => (file.as_str(), None),
    };
    let actual = snapshot(&replay(stream));
    if std::env::var_os("TERMY_BLESS").is_some() {
        std::fs::write(&path, format!("{}{marker}{actual}", stream.trim_end())).unwrap();
        return;
    }
    let expected =
        expected.unwrap_or_else(|| panic!("{name}: no snapshot; run with TERMY_BLESS=1"));
    if actual != expected {
        let line = actual
            .lines()
            .zip(expected.lines())
            .position(|(a, e)| a != e);
        panic!(
            "{name}: snapshot differs at line {line:?}\n--- actual\n{actual}--- expected\n{expected}"
        );
    }
}

macro_rules! corpus {
    ($($test:ident => $name:literal),* $(,)?) => {
        const RECORDINGS: &[&str] = &[$($name),*];

        $(#[test]
        fn $test() {
            check($name);
        })*
    };
}

#[test]
fn display_stream_tracks_recorded_tuis_and_images_at_each_step() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/tui");
    for name in RECORDINGS {
        let file = std::fs::read_to_string(dir.join(format!("{name}.txt"))).unwrap();
        let (stream, _) = file.split_once(SEPARATOR).unwrap();
        let mut mirror = Terminal::new(Default::default());
        let mut encoder = termy_engine::DisplayEncoder::default();
        replay_steps(stream, |source| {
            let mut frame = Vec::new();
            encoder.encode(source, &mut frame).unwrap();
            mirror
                .apply_display(&frame)
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(mirror.cursor(), source.cursor(), "{name}");
            assert_eq!(mirror.input_modes(), source.input_modes(), "{name}");
            assert_eq!(mirror.text(), source.text(), "{name}");
            assert_eq!(mirror.lines(), source.lines(), "{name}");
            for line in source.lines() {
                let a = source.line_row(line).unwrap();
                let b = mirror.line_row(line).unwrap();
                assert_eq!(a.wrapped(), b.wrapped(), "{name} line {line}");
                assert_eq!(a.cells().len(), b.cells().len(), "{name} line {line}");
                for (c, d) in a.cells().iter().zip(b.cells()) {
                    assert_eq!(source.style(c.style()), mirror.style(d.style()), "{name}");
                    assert_eq!(c.char(), d.char(), "{name}");
                    assert_eq!(source.grapheme(c), mirror.grapheme(d), "{name}");
                    assert_eq!(c.flags().without(CellFlags::HYPERLINK), d.flags(), "{name}");
                }
            }
            let (mut expected, mut actual) = (Vec::new(), Vec::new());
            source.image_placements(&mut expected);
            mirror.image_placements(&mut actual);
            assert_eq!(actual, expected, "{name}");
            for p in actual {
                let original = source.image(p.image).unwrap();
                let copy = mirror.image(p.image).unwrap();
                assert_eq!((copy.width, copy.height), (original.width, original.height));
                assert_eq!(copy.rgba, original.rgba, "{name}");
            }
        });
    }
}

corpus! {
    alt_screen => "alt-screen",
    bce => "bce",
    claude_code => "claude-code",
    declrmm => "declrmm",
    image_chafa_kitty => "image-chafa-kitty",
    image_chafa_sixel => "image-chafa-sixel",
    image_icat_anim => "image-icat-anim",
    image_icat_place => "image-icat-place",
    image_icat_png => "image-icat-png",
    image_icat_unicode => "image-icat-unicode",
    image_icat_zlib => "image-icat-zlib",
    image_imgcat_gif => "image-imgcat-gif",
    image_imgcat_jpeg => "image-imgcat-jpeg",
    image_imgcat_multipart => "image-imgcat-multipart",
    image_img2sixel => "image-img2sixel",
    image_timg_kitty => "image-timg-kitty",
    image_timg_sixel => "image-timg-sixel",
    ink => "ink",
    kitty_keyboard_alt => "kitty-keyboard-alt",
    kitty_keyboard_main => "kitty-keyboard-main",
    pending_wrap => "pending-wrap",
    pending_wrap_resize => "pending-wrap-resize",
    pending_wrap_resize_alt => "pending-wrap-resize-alt",
    reflow => "reflow",
    regions => "regions",
    rep => "rep",
    sync_2026 => "sync-2026",
    tabs_resize => "tabs-resize",
    wide_erase => "wide-erase",
}
