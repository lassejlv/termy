# Architecture

Termy is a headless terminal engine with two front ends: a C ABI (`termy-ffi`) and a Rune desktop app (`termy`). The engine knows nothing about windows, fonts or GPUs; it turns bytes from a PTY into a screen model and turns input events into bytes for the PTY.

```
 keys/mouse ──► input::encode ──► Pty ──► child process (shell)
                                   │
                         bytes     ▼
                  Parser ──► Terminal (Perform impl) ──► Screen + Scrollback
                                   │                          │
                       replies (DA/DSR) back to Pty           ▼
                                   │                 renderer reads rows + damage
                                 events (title, bell, clipboard, cwd, notifications)
```

## Goals

- Throughput: plain ASCII output parses and lands on the grid at ≥ 1 GB/s; mixed real-world output (SGR-heavy, UTF-8) ≥ 300 MB/s. Benchmarks in `crates/engine/benches`.
- Memory: a cell is **8 bytes**. A 200×50 screen with 10 000 lines of scrollback stays under ~20 MB. Scrollback limit is configurable.
- CPU: no work without input. Damage tracking per row so renderers redraw only what changed.
- Zero external dependencies in `termy-engine` and `termy-ffi`.

## `termy-engine` modules

Everything public is re-exported from `lib.rs`. Linux, macOS and Windows (ConPTY, Windows 10 1809+) are supported; only `pty` and `session` contain platform code.

| Module | Owns | Owner |
| --- | --- | --- |
| `parser` | VT500-series state machine (Paul Williams' DEC parser), UTF-8 decoding, `Perform` trait, `Params` | core |
| `cell`, `style` | `Cell` (8 bytes), `Style`, `Color`, `StyleId`, style interning table | core |
| `grid` | `Screen` rows storage, scrollback ring, scroll regions, resize (reflow) | core |
| `terminal` | `Terminal`: implements `Perform`; cursor, modes, SGR, tabs, charsets, alt screen, OSC, DSR/DA replies, events, damage | core |
| `image` | Inline images: the kitty graphics protocol (transmission media, PNG/RGB/RGBA with hand-written zlib and PNG decoders, placements, relative and virtual placements, Unicode placeholders, deletion, animation), sixel, and iTerm2's OSC 1337 `File=` (PNG, JPEG, animated GIF decoders); one RGBA store under a byte budget; placements anchored to lines; the render API | core |
| `width` | Unicode East Asian width / zero-width and grapheme break tables generated into const arrays; `char_width(u32) -> u8`; UAX #29 cluster boundaries | core |
| `search` | Search over scrollback + screen: `Query` for text or a regular expression (case-sensitive, insensitive, smart), `Match` / `Point` in absolute line numbers; `search/regex` (parser, Thompson NFA, Pike VM, line scan) | core; `search/regex` TERB-34 |
| `selection` | The terminal's selection in absolute lines: simple, word, line and block modes, word separators, text extraction, `contains` / `columns` for renderers | TERB-34 |
| `detect` | URLs and file paths in plain text, on demand: a hand-written scanner over a logical line, `Detected` spans with `:line:col` and path candidates; no file system I/O | io |
| `pty` | `Pty`: spawn a child on a pseudo-terminal, read/write/resize/wait/kill; posix_openpt on Unix, ConPTY on Windows; raw bindings declared in `pty/unix_sys.rs` / `pty/windows_sys.rs` (no libc / windows-sys crates) | io |
| `input` | Key, mouse, paste and focus encoding (legacy xterm + kitty keyboard protocol) given `InputModes` | io |
| `config` | `Config` + a small TOML-subset parser in `config/toml.rs`, read into `Config` by `config/reader.rs` | io |
| `session` | `Session`: Pty + Terminal + event-driven IO threads (no timers) (one on Unix, reader + control on Windows), wake callback, thread-safe access | io |
| `shell_integration` | bash/zsh/fish scripts (OSC 133, OSC 7, titles) injected at spawn without touching dotfiles | io |

### parser

```rust
pub trait Perform {
    fn print(&mut self, c: char);
    fn print_ascii(&mut self, bytes: &[u8]) { for &b in bytes { self.print(b as char) } } // fast path, printable 0x20..=0x7e run
    fn print_utf8(&mut self, bytes: &[u8]) -> usize { .. }      // fast path: print the valid UTF-8 prefix (no controls), return its length
    fn execute(&mut self, byte: u8);                                   // C0 controls
    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], ignore: bool, action: u8); // intermediates include a private marker (?, >, <, =)
    fn esc_dispatch(&mut self, intermediates: &[u8], ignore: bool, byte: u8);
    fn osc_dispatch(&mut self, data: &[u8], bell_terminated: bool);    // raw payload; each command splits its own fields
    fn hook(&mut self, params: &Params, intermediates: &[u8], ignore: bool, action: u8) {}
    fn put(&mut self, byte: u8) {}
    fn put_bytes(&mut self, bytes: &[u8]) { for &b in bytes { self.put(b) } } // DCS data in runs (sixel images are megabytes)
    fn unhook(&mut self) {}
    fn apc_dispatch(&mut self, data: &[u8]) {}                         // ESC _ ... ST payload (kitty graphics); SOS and PM are ignored
}
pub struct Parser { .. }               // fixed-size param storage (32 values), OSC buffer (max 4 MiB) reused across sequences
impl Parser {
    pub fn new() -> Self;
    pub fn advance<P: Perform>(&mut self, performer: &mut P, bytes: &[u8]);
}
pub struct Params { .. }               // groups of param + colon sub-params: iter() -> &[u32], get(i), len()
```

The ground state scans for the next byte that is not printable ASCII 16 bytes at a time (SSE2 on x86_64, SWAR elsewhere) and hands the whole run to `print_ascii`; UTF-8 text goes to `print_utf8`, which the terminal decodes and places in one pass (grapheme clusters it has placed before come from a memo keyed by their raw bytes) (`parser::decode_utf8` is shared); complete CSI sequences are parsed without leaving the ground loop, and those with only digits, `;` and `:` without touching the state machine. Sequences split across `advance` calls behave identically to unsplit input (tested at every split point, and whole vs. byte-at-a-time feeds are compared cell by cell). Params support colon sub-parameters (SGR 38:2::r:g:b, 4:3 curly underline). UTF-8 environment: 8-bit C1 controls are not recognized; malformed UTF-8 prints U+FFFD per maximal subpart.

### cell, style

```rust
#[repr(C)] #[derive(Clone, Copy)]
pub struct Cell(u64);   // 8 bytes, asserted at compile time
// bits 0-31 content: Unicode scalar, or 0 for empty, or a grapheme-cluster id when flags has GRAPHEME
// bits 32-47 style id bits 0-15, bits 48-61 flags, bits 62-63 style id bits 16-17
// accessors: char(), content(), style(), flags(), is_empty(); Cell::BLANK
// flags: WIDE, WIDE_SPACER (2nd half), WRAP_SPACER (last column left empty when a wide char wrapped), GRAPHEME, HYPERLINK, PROTECTED
pub struct StyleId(pub u32);            // 18 bits; 0 = default style
pub struct Style { pub fg: Color, pub bg: Color, pub underline_color: Color, pub attrs: Attrs } // Attrs: bold, faint, italic, blink, inverse, invisible, strike, overline + underline(): Underline {None, Single, Double, Curly, Dotted, Dashed}
pub enum Color { Default, Indexed(u8), Rgb(u8, u8, u8) }
```

Styles are interned per terminal as (style, hyperlink id) so cells stay 8 bytes; a cell's hyperlink is found through its style id. Grapheme clusters and hyperlinks live in side tables keyed by id; those two hash with std's randomly keyed SipHash, since their keys are program output that could otherwise be crafted to collide, and the style table with FxHash. All three tables are reclaimed by mark and sweep (scan of live cells when a table doubles, at least cells/64 inserts apart, refused inserts included, so a table full of live ids is not rescanned for every new key), so writing cells never touches reference counts.

Hyperlinks are held to a byte budget (`TerminalOptions::link_budget`, default 16 MiB, counting URI, id and 384 bytes per link; each link's text is stored once, shared by the table's id and key sides). A new link that would pass it starts a collection; if the live links still leave no room, the links only the oldest scrollback uses are taken off their cells, oldest first, until at most three quarters of the budget is in use (the cells keep text and style), and the next collection frees them. A link that still does not fit (the screen alone holds the budget) is dropped, and the next 1024 such links without trying again. 300 000 distinct 8 KiB URIs (2.4 GB of output) through 80x24 with 10 000 lines of scrollback keep the heap growth at most 15.8 MiB with every link on screen intact (`tests/links.rs`, the full run `--ignored` in release, 6 s).

`Terminal::new` and `resize` clamp columns and rows to `Terminal::MAX_SIZE` (4096) each; the C API refuses larger sizes with `TERMY_ERR_INVALID` (NULL from `termy_terminal_new*`).

Style ids have 18 bits: 262 144 styles live at once, 4096 of them kept for the fallback below. When a collection leaves more than three quarters live, the oldest half of the primary screen's scrollback is compacted: its RGB colors become the nearest colors of the standard 256-color cube and gray ramp, so the truecolor styles only it used collapse into a few ids, while the screen and newer scrollback keep exact colors. If ids still run out (a screen with more distinct styles than ids and no scrollback to compact), a new style takes its palette reduction from the kept ids, and once those are used, the default style. 2 million distinct truecolor styles through a 200x50 terminal with 10 000 lines of scrollback feed in 0.8 s with every screen cell exact; 200 000 stay exact everywhere (`tests/styles.rs`).

### width

`char_width(u32) -> u8` from a 13.2 KB three-level trie generated by `crates/engine/tools/gen_width.py` from UCD 17.0, expanded at compile time into flat tables for the BMP and the emoji blocks (one load per lookup): East Asian Wide/Fullwidth and Emoji_Presentation = 2; Mn/Me/Cf (U+00AD too), default ignorables, controls, Hangul medial/final jamo = 0; everything else, ambiguous included, = 1. The same byte carries the code point's Grapheme_Cluster_Break class (with Extended_Pictographic and Indic_Conjunct_Break folded in, 16 classes) and two bits for the printer's fast path: *joins* (zero width, or an emoji modifier) and *regional indicator*. The 371 emoji variation bases and the 134 emoji modifier bases are sorted lists beside it.

`width::Segmenter` decides extended grapheme cluster boundaries (UAX #29, all rules) one code point at a time from two bytes of state; it passes every case of Unicode 17.0's `GraphemeBreakTest.txt` (`tests/data/`, comments stripped).

**Width policy: what TUIs lay out by.** A TUI positions everything with its own width function, so the terminal must advance the cursor exactly as that function counts, or boxes, right-aligned text and the input caret land in the wrong column. The widths below were measured from Claude Code itself (how far Ink moved its caret past each probe string), and checked against glibc's `wcswidth`, string-width 8.3/9.0 and `Bun.stringWidth`:

- Every code point with a width takes cells of its own; a code point without width joins the cell before it (dropped when there is none). So a spacing vowel sign, the second consonant of an Indic conjunct, Thai/Lao SARA AM and Hangul L before a syllable each add cells: कि = 2, हिन्दी = 5, น้ำ = 2, ᄀᄀ = 4 (Claude Code, glibc, string-width 9 agree; kitty's first-code-point rule would give 1, 2, 1, 2).
- Only emoji sequences join with a width of their own: a regional indicator pair (a lone one is 2), a pictograph after a ZWJ in an emoji sequence (GB11), an emoji modifier after a modifier base. A stray modifier is its own 2-cell swatch (a🏽 = 3).
- VS16 makes an emoji with a variation sequence 2 wide; for a keycap base (`#`, `*`, digits) the keycap U+20E3 does instead (#️ = 1, #️⃣ = 2, 1⃣ = 2). VS15 does not narrow (⌚︎ = 2: Claude Code, glibc, string-width 8, Bun; kitty and string-width 9 narrow).
- U+00AD is 0 (Claude Code, string-width, Bun, kitty; glibc says 1). Prepended concatenation marks are 0 (x؀١ = 2: Claude Code; glibc says 3).
- Claude Code's glyphs (⏺ ✻ ⎿ ✔ ✗ ● ◯ ▶ ★ ⏸ ◐), box drawing, blocks and arrows are 1; with VS16 the emoji ones are 2.

`tests/grapheme.rs` holds the measured cases. Disagreements left on purpose: glibc counts VS16 sequences, ZWJ sequences and modifiers per code point (❤️ = 1, 👨‍👩‍👧 = 6), and so does kitty 0.41 for ZWJ sequences (its own screen model gives 👨‍👩‍👧 6 cells), which puts Ink and Claude Code rows holding one out of line there; unicode-width (alacritty) gives some spacing marks 0 (U+09BE). A modifier the program prints after moving the cursor stays its own swatch (kitty joins it to the cell before), because the program laid it out as one. DECRQM 2027 reports permanently set: emoji sequences form one cluster as that mode asks, though the rest of a cluster takes the cells its code points need where mode 2027 would use the first code point's width; opencode, the one program in the corpus that asks, lays out the same either way.

### grid

Every line (scrollback first, then the screen) is a slot in one cell slab; a ring of slot indices orders them. Scrolling the full screen is an O(1) slot-index move, a region scroll rotates the region's slot indices, never a cell copy. Each slot stores how many leading cells are initialized, so recycling or clearing a row is O(1) and cells past that length read as blank. Rows carry a soft-wrap flag; resize reflows soft-wrapped lines on the primary screen and cuts/pads on the alternate screen. Scrollback has a line limit from config. Lines have absolute numbers (the oldest line's number grows as scrollback evicts it), so positions survive new output; a width change renumbers from the same first number.

```rust
pub struct RowView<'a> { .. }
impl RowView<'_> {
    pub fn cells(&self) -> &[Cell];   // initialized prefix; columns from cells().len() to cols() are Cell::BLANK
    pub fn cell(&self, x: u16) -> Cell;
    pub fn cols(&self) -> u16;
    pub fn wrapped(&self) -> bool;    // line continues on the next row
    pub fn marks(&self) -> ShellMarks;          // OSC 133: PROMPT (A), INPUT (B), OUTPUT (C), DONE (D), DONE_AT_START
    pub fn exit_status(&self) -> Option<u8>;    // OSC 133;D status (255 for 255+ and negative)
}
```

### terminal

```rust
pub struct Terminal { .. }
pub struct TerminalOptions { pub cols: u16, pub rows: u16, pub scrollback_lines: usize,
    pub cursor_shape: CursorShape, pub cursor_blink: bool, pub palette: Palette,
    pub word_separators: String, pub link_budget: usize } // Default: 80x24, 10 000 lines, DEFAULT_WORD_SEPARATORS, 16 MiB of links
impl Terminal {
    pub const MAX_SIZE: u16 = 4096;                      // new and resize clamp cols and rows to it
    pub fn new(opts: TerminalOptions) -> Self;
    pub fn feed(&mut self, bytes: &[u8]);                // parse + apply
    pub fn resize(&mut self, cols: u16, rows: u16);      // reflows primary screen
    pub fn set_cell_pixel_size(&mut self, width: u16, height: u16); // for XTWINOPS 14/16 (unanswered until set)
    pub fn cols(&self) -> u16; pub fn rows(&self) -> u16;
    pub fn cursor(&self) -> CursorState;                  // x, y (screen row; viewport row = y + display_offset), visible, shape (block/underline/bar), blinking
    pub fn input_modes(&self) -> InputModes;              // for input::encode_*
    pub fn take_output(&mut self) -> Option<Vec<u8>>;     // replies to write back to the pty (DA, DSR, OSC queries); held up to 1 MiB
    pub fn drain_events(&mut self) -> impl Iterator<Item = Event> + '_; // Title(String), Bell, ClipboardStore{selection, data}, ClipboardLoad{selection}, Cwd(String), Notification{title, body}, ResizeRequest{cols, rows}; at most 64 (8 MiB) wait, superseded ones dropped first
    pub fn title(&self) -> &str;
    pub fn is_alt_screen(&self) -> bool;
    pub fn reverse_video(&self) -> bool;                  // DECSCNM: draw the whole screen inverted
    pub fn synchronized_output(&self) -> bool;            // mode 2026: hold the previous frame
    // Rendering
    pub fn viewport_row(&self, y: u16) -> RowView<'_>;   // honours display scroll offset; panics for y >= rows
    pub fn try_viewport_row(&self, y: u16) -> Option<RowView<'_>>; // None for y >= rows
    pub fn style(&self, id: StyleId) -> &Style;
    pub fn grapheme(&self, cell: &Cell) -> Option<&str>;  // Some for GRAPHEME cells
    pub fn hyperlink(&self, cell: &Cell) -> Option<&Hyperlink>; // uri(), id()
    pub fn palette(&self) -> &Palette;                     // 256 colors + fg/bg/cursor, OSC 4/10/11/12 mutable
    pub fn damage(&self) -> &Damage;                       // is_all(), is_dirty(y), rows(): rows that differ; scroll(), redraw_rows(): see below
    pub fn clear_damage(&mut self);
    pub fn scroll_display(&mut self, delta: isize);       // scrollback viewing, positive = up into history
    pub fn display_offset(&self) -> usize;
    pub fn history_len(&self) -> usize;
    // Lines and search (active screen)
    pub fn lines(&self) -> Range<u64>;                      // absolute line numbers, oldest scrollback line .. bottom row
    pub fn viewport_line(&self, y: u16) -> u64;
    pub fn line_row(&self, line: u64) -> Option<RowView<'_>>;  // any kept line, history included, without scrolling
    pub fn line_viewport_row(&self, line: u64) -> Option<u16>;
    pub fn scroll_to_line(&mut self, line: u64);          // least scroll that shows `line`
    pub fn search(&self, q: &Query, from: Option<Point>, dir: Direction) -> Option<Match>; // next/previous from a position
    pub fn search_all(&self, q: &Query) -> Vec<Match>;
    // Shell integration (OSC 133 marks on rows: RowView::marks() -> ShellMarks, RowView::exit_status())
    pub fn prompt_line(&self, from: Option<u64>, dir: Direction) -> Option<u64>; // next/previous OSC 133;A line
    pub fn last_command(&self) -> Option<Command>;          // Command { prompt: Option<u64>, output: Range<u64>, finished, exit: Option<u8> }
    pub fn text(&self) -> String;                          // visible screen as text, for tests
}
pub fn encode_clipboard_reply(selection: u8, data: &[u8], out: &mut Vec<u8>); // answer to Event::ClipboardLoad
// OSC 52 policy (TerminalOptions::clipboard; Config [clipboard] read = "ask" by default):
pub struct ClipboardPolicy { pub read: ClipboardRead /* Allow | Ask | Deny */, pub write: bool }
impl Terminal {
    pub fn set_clipboard_policy(&mut self, policy: ClipboardPolicy);  // leaving Ask refuses a waiting read
    pub fn clipboard_policy(&self) -> ClipboardPolicy;
    pub fn pending_clipboard_read(&self) -> Option<u8>;              // selection of the read waiting under Ask
    pub fn answer_clipboard_read(&mut self, data: Option<&[u8]>) -> bool; // Some: reply via take_output; None: refuse
}
```

OSC 52 (`terminal/clipboard.rs`): writes become `Event::ClipboardStore` unless `write` is false. A read becomes, by policy: `Event::ClipboardLoad` (Allow: the embedder answers at once with `encode_clipboard_reply`); a pending request plus `Event::ClipboardReadRequest` (Ask: the newest request waits until `answer_clipboard_read`); or nothing (Deny). Raw `Terminal`s default to Allow, which keeps the decision with the embedder; `Config::terminal_options` passes the config's policy (Ask, write allowed). `Session::with_terminal` writes any reply the closure caused (such as an answer) to the child.

Shell integration: OSC 133 A/B/C/D set flag bits on the cursor row (the exit status of D lives in the row's metadata too: 6 bytes per row with the line size); marks move with their rows through scrolling and reflow, and a plain erase of whole rows (ED) drops them. `last_command` reads the newest OUTPUT mark: output runs to the DONE row (included when D came mid-line), or through the cursor row while the command runs. OSC 9 (except ConEmu's numbered OSC 9 commands) and OSC 777;notify become `Event::Notification`, title and body capped at 4 KiB.

Damage marks viewport rows touched by output; the renderer also redraws the rows its previous cursor and the current cursor are on. `rows()` lists every viewport row that differs from the last frame, moved rows included, so redrawing those is always correct. Scrolls also leave a hint: `scroll() -> Option<Scroll { top, bottom, delta }>` says viewport rows `top..=bottom` moved up by `delta` (down when negative) since the last `clear_damage`, and `redraw_rows()` lists the rows to draw after moving those pixels (changed rows plus the rows the move exposed). Consecutive scrolls of one region accumulate into one hint; scrolls of different regions, or moves that expose the whole region, drop the hint (the moved rows are then in `redraw_rows`, and a whole-viewport one sets `is_all`). Output scrolls give hints while the viewport is at the bottom (display offset 0) and the scroll region spans the full width; scrolling the viewport through history gives one too.

Coverage target: everything `vttest` main menus 1–2, 5–8 exercise; xterm SGR incl. 256/truecolor and colon forms; DECSTBM/DECSLRM; insert/delete line/char; erase variants; tab stops; DECSC/DECRC; alt screen 47/1047/1049; origin mode; autowrap with pending-wrap; charsets (DEC special graphics); bracketed paste 2004; mouse modes 1000/1002/1003/1006; focus 1004; synchronized output 2026; cursor style DECSCUSR; OSC 0/2 title, 4/10/11/12/104 colors, 7 cwd, 8 hyperlinks, 9 and 777 notifications, 52 clipboard, 133 shell marks; DA1/DA2/DSR/DECRQM replies; kitty keyboard protocol flags (CSI > u, < u, = u, ? u).

As built: vttest 2.7, driven through `Pty` + `Terminal` at 80x24 with DEC mode 40 set (so its 132-column screens get 132 columns), matches its reference screens in menus 1, 2, 4 (double-size characters, 80 and 132 columns), 6, 7, 8 (including DCH on double-width lines), 9 (known bugs A-F and L: the right half of a double-width line comes back) and 10 (RIS, DECSTR), menu 3's character-set tests as a VT220-level terminal designates them, and the ISO-6429 cursor-movement tests of menu 11. Not covered: menu 5 (keyboard; needs a person), DECTST, GR (8-bit) rows of menu 3 (shown as U+FFFD), soft fonts, and the rest of menu 11. DECCOLM always clears the screen, resets margins and homes the cursor like a VT100; programs may change the size (DECCOLM 80/132, DECSCPP, XTWINOPS 8, capped at 1000) only while DEC private mode 40 allows it, as with xterm's "allow 80/132", since `reset` sends DECCOLM. An allowed change resizes the screen at once, so the output after it lands at the new size, and `Event::ResizeRequest` asks the embedder to resize the window and PTY to match. DECDWL/DECDHL (ESC # 3/4/5/6) set a row's `LineSize`, which renderers scale by: a double row prints, wraps and moves the cursor within its first `cols / 2` columns, its cells past the middle are hidden (`RowView::cells` stops there) but kept, and show again when it is single (unlike a VT100: vttest's bug L), ED of whole rows, DECALN and new rows are single width, and the size moves with its row through scrolling, scrollback and reflow. Also implemented: DECSCA/DECSED/DECSEL, REP, DECALN, VT52 mode, G0-G3 with SS2/SS3/LS2/LS3, DECRQSS (m, r, s, SP q, " q), XTVERSION, DA3, DECREQTPARM, XTWINOPS 14/16/18/19/22/23, XTGETTCAP (TN/name, Co/colors, RGB, Tc, XT, fullkbd, Ms, Ss/Se, Cs/Cr, Smulx, Setulc, Smol/Rmol, Sync, BE/BD, PS/PE, u6-u9, kbs; one reply per name), DECRQM for every mode DECSET/SM accept, OSC 52 read requests as events. DECRQM 2027 reports permanently set (see width for what joins a cluster). Deliberately absent: 8-bit C1 controls, GR (8-bit) charsets, rectangle operations (DECFRA/DECCRA/DECERA).

TUI fidelity: 18 programs (Claude Code, Codex, opencode, an Ink and a Textual app, neovim, htop, btop, lazygit, mc, ncdu, tig, fzf, tmux, ranger, nnn, glow, gum) recorded at 80x24, 120x40 and 200x50 with scripted keys and resizes, replayed into kitty 0.41's own screen model, alacritty_terminal 0.25 and libvterm, compared cell by cell (text, width, colours, attributes, soft wrap, cursor, modes, scrollback). `tests/tui_corpus.rs` replays real Claude Code and Ink streams and one minimized stream per decision below against committed text and attribute snapshots (`tests/data/tui/`, `TERMY_BLESS=1` rewrites them). Where the references disagree, termy follows xterm and ghostty's tests:

- A wrap pending in the last column ends on EL, EL1, ICH, DCH, ECH, ED, IND, LF and RI (the next character prints in the last column of the new row); it survives DECSC/DECRC, TAB and SU/SD. A resize that moves the waiting cursor, live or saved, off the last column puts it on the next cell.
- Erasing or overwriting either half of a wide character blanks all of it.
- 47 and 1047 switch screens like 1049, without its cursor save. IL, DL, ED, EL, ECH, ICH, DCH, SU and SD fill with the current background.
- Tab stops keep their custom stops across a resize; columns a resize adds get the default stop every 8. Synchronized output (2026) never holds bytes back, it only tells the renderer to hold the frame.
- Reflow counts spaces the program wrote as text (glow pads its lines), never splits a wide character, and pulls lines back from scrollback when the screen grows (ghostty, alacritty; kitty and libvterm leave blank rows). The alternate screen is cut, never rewrapped (xterm, ghostty, alacritty; kitty and libvterm rewrap it). ED 2 doesn't push the screen into scrollback (xterm, ghostty; alacritty does).

### image

```rust
pub struct ImageId(u64);              // unique for the terminal's lifetime: a retransmission gets a new one
pub struct ImagePlacement { pub image: ImageId, pub id: u32, pub placement: u32, pub x: i32, pub y: i32,
    pub cols: u32, pub rows: u32, pub dest: [f32; 4], pub src: [f32; 4], pub z: i32 }
pub struct ImageView<'a> { pub id: ImageId, pub width: u32, pub height: u32, pub rgba: &'a [u8], pub version: u32 }
impl Terminal {
    pub fn image_placements(&self, out: &mut Vec<ImagePlacement>);   // visible in the viewport, draw order
    pub fn image(&self, id: ImageId) -> Option<ImageView<'_>>;
    pub fn image_count(&self) -> usize;
    pub fn images_generation(&self) -> u64;                       // changes with any image, placement or pixel change
    pub fn animate_images(&mut self, now_ms: u64) -> Option<u64>; // ms until the next frame; None: nothing visible animates
}
```

Every image is decoded to straight-alpha RGBA in the engine, PNG included, rather than handed to the host as an opaque blob: placement geometry (kitty sizes from pixel dimensions), animation composition and sixel painting all need the pixels, and an FFI host should only upload textures. The decoders are written for hostile input: zlib inflate with an output limit, PNG with every color type, depth, palette, tRNS and Adam7 and its size bounded from IHDR before inflating, sixel bounded by `MAX_SIDE` (10 000) and the budget as it grows. One store per terminal holds both screens' images under `TerminalOptions::image_memory_limit` (`[images] memory_limit`, 320 MiB, kitty's quota): an image costs its frames' pixels plus 256 bytes, so a flood of tiny images is bounded too; over budget, images nothing shows go first, then the least recently used. Animation frames are stored composed and share the budget (kitty allows frames five times its quota).

Placements hold an absolute line and column, so they scroll with their text, live in scrollback, reflow with the line they start on (`Grid::resize` moves anchors with the text) and go with ED 2 (screen) and ED 3 (all), RIS, the alternate screen being cleared, and once wholly past the scrollback's capacity. Within a scroll region they move only when wholly inside it and are clipped at its edges, as in kitty. Sixel images are placements too; text and erasures paint over their pixels (xterm), which costs the print path one predicted branch while no sixel is on screen.

Kitty conformance: kitty's own graphics tests are ported (`src/image/tests`, `tests/graphics`), and a differential oracle (scripts kept out of the repository) replays random command streams through kitty 0.41's own graphics manager and termy and compares replies, cursor and every drawn rectangle. Where kitty's behavior comes from its internals rather than the protocol, termy picks: `P` without `Q` and placeholders without a placement id take the oldest placement (kitty: hash-map order); placeholder images draw after other images at z = -1 (kitty: by when their line was last redrawn); a placement only touching the screen edge is not drawn (kitty: float rounding); ED 3 leaves placeholder images drawn (kitty blanks them until the line changes). termy keeps xterm's cursor model, so after EL, IND or BS at a pending wrap an image lands where the cursor is, one cell left of kitty's. Files are read only when regular and outside /proc, /sys and /dev (except /dev/shm), opened non-blocking; temporary files are deleted only with `tty-graphics-protocol` in their name inside a temp directory; POSIX shared memory is read on Linux and mapped on macOS, which supports nothing else.

iTerm2's inline images (OSC 1337 `File=`, and `MultipartFile=` / `FilePart=` / `FileEnd` as its `imgcat` sends them) go through the same store. The engine decodes PNG, JPEG (baseline, extended and progressive Huffman, any sampling, Adobe CMYK/YCCK, EXIF orientation; within 2 levels of libjpeg-turbo, with its fancy upsampling) and GIF (every disposal, local tables, interlacing; animated GIFs become animations with their delays and loop count, as in kitty), so hosts still only upload RGBA. Formats only an OS codec reads (HEIC, WebP, TIFF) are dropped, as iTerm2 drops what it can't decode. Sizes follow iTerm2: `width`/`height` in cells, `Npx`, `N%` of the session or `auto`, `preserveAspectRatio` fitting the box; an image at its own size wider than the session is narrowed to it. The image draws at exactly that many pixels at the cursor, which then ends right of its last row (`doNotMoveCursor=1` keeps it), and text paints over it cell by cell, as iTerm2 replaces image cells. Without `inline=1` the file is offered to the embedder as `Event::FileDownload` (name and bytes, at most 8 MiB), never written by the engine. One `File=` sequence is limited by the parser's 4 MiB OSC buffer; multipart transfers by the image budget.

Sixel follows xterm: color registers in RGB and DEC HLS (VT340 palette, register 3 by default), raster attributes, P2 = 1 transparency (else register 0 fills), DECSDM (80) draws at the top-left without moving the cursor, 8452 leaves the cursor right of the image, otherwise it ends on the image's last row at its first column, scrolling as needed. Colors are fixed when a pixel is drawn (foot, WezTerm), not when the register changes later (VT340). DA1 reports 4 (sixel) and 22; XTSMGRAPHICS answers 1024 registers and the screen's (or the 10 000 px) geometry.

### search

```rust
pub struct Point { pub line: u64, pub col: u16 }          // absolute line number, column
pub struct Match { pub start: Point, pub end: Point }      // first and last cell, inclusive
pub enum Case { Sensitive, Insensitive, Smart }           // Smart: insensitive unless the text has an uppercase letter
pub enum Direction { Forward, Backward }
impl Query {
    pub fn new(text: &str, case: Case) -> Option<Query>;                    // None for empty text
    pub fn regex(pattern: &str, case: Case) -> Result<Query, RegexError>;   // empty pattern is an error
}
pub struct RegexError { pub pos: usize, pub msg: String }   // byte offset into the pattern; Display: "msg at byte pos"
```

Lines are searched as text: a cell contributes its character or grapheme cluster, a blank cell inside a row's written part a space, wide and wrap spacers nothing, and soft-wrapped rows continue their line, so a match can span rows. Matches start and end on cell boundaries (a cluster is matched whole). Case-insensitive search folds each code point to its lowercase form when that is a single code point. `search` scans row by row from its starting position, by the row a match starts on, and stops at the first match, so stepping from match to match costs the rows passed even inside one logical line that fills the scrollback. Printable-ASCII text is matched straight from the cells: 16 cells at a time are tested for the first character (SSE2 on x86_64) and rows are prefetched ahead, about 1 GB/s of text over 100 000 lines of scrollback on capy-box (`cargo bench -p termy-engine`), close to the memory bandwidth of reading 8-byte cells.

**Regular expressions** (`search/regex`: `parse`, `compile`, `vm`, `scan`) are hand-written and linear: the pattern compiles to a Thompson NFA (at most 10 000 instructions; `{m,n}` counts up to 1000) and a Pike VM runs every thread in lockstep over the code points of a logical line, so a run costs the text times the program's size and no pattern backtracks; one search does at most 2^28 thread steps (about a second) and ends early past that. The syntax is the subset of Rust's `regex` crate people type into a search field: literals and escapes (`\.`, `\t`, `\x41`, `\x{e9}`, `\u{..}`), `.`, classes with ranges, negation, `\d \w \s` (Unicode: Nd digits, letters/numbers/marks/connector punctuation, White_Space) and ASCII POSIX classes, the anchors `^ $ \A \z` (the logical line's start and end) `\b \B \< \>`, plain, non-capturing and named groups, alternation, `* + ? {m} {m,} {m,n}` greedy or lazy (stacked ones too), and the `i` flag (`(?i)`, `(?-i)`, `(?i:..)`; `m` and `s` are accepted and change nothing). A `{` or `}` that doesn't form a quantifier is a literal, unlike Rust; backreferences, lookaround, `\p{..}`, nested classes and set operations are errors with a byte position. Matches are leftmost-first and non-overlapping exactly as Rust's `find_iter` (empty matches are skipped), over the same text model as the literal search, starting and ending only on cell boundaries. Smart case is insensitive unless a literal or class bound in the pattern is uppercase (`\W` doesn't count). `search` scans the whole logical line around its starting point, because where a match starts depends on where the previous one ended.

Speed comes from not running the VM where no match can start: a single literal prefix (`error\d+`, `\bcursor\b`) is found with the literal search's SSE2 scan (extended to flag clusters, and the Kelvin sign under folding) and, when it can't overlap itself, the VM starts past it; several literal prefixes (`error|warn`) or the set of possible first code points (`[A-Z]{3,}`, `\d+ms`) are tested cell by cell from an ASCII bitmap; a pattern that is plain text that can't overlap itself is handed to the literal search. Over the 100 040-line bench (`cargo bench -p termy-engine`, 7.2 MB of text): a plain-text pattern 997 MB/s, a prefixed pattern that doesn't occur 610 MB/s (either case), `[A-Z]{3,}` 410 MB/s, `\d{4}-\d\d` 200 MB/s, and patterns that match on most lines 135–275 MB/s (`\bcursor\b` 47 509 matches 274, `cursor\s+\w+` 199, `error|warn(ing)?` 135; the literal search itself is 459 MB/s at that density). Correctness: a 107-case conformance table generated from Rust's `regex` (`tests/regex.rs`), 1 800 000 random pattern × text comparisons against it with no mismatch (run outside the repository), the prefix scan checked against the plain VM, and random patterns, valid or not, over random screens: no panic, ordered, apart, and equal to stepping with `search`.

### selection

```rust
pub enum SelectionMode { Simple, Word, Line, Block }
pub const DEFAULT_WORD_SEPARATORS: &str = "\"'`()[]{}<>|;,│";   // besides whitespace
impl Selection {                                           // Copy
    pub fn mode(&self) -> SelectionMode;
    pub fn range(&self) -> Option<(Point, Point)>;          // first and last cell (a block's corners); None while it covers nothing
    pub fn contains(&self, p: Point) -> bool;               // O(1)
    pub fn columns(&self, line: u64, cols: u16) -> Option<(u16, u16)>; // selected columns of a line, start..end
}
impl Terminal {
    pub fn select(&mut self, at: Point, mode: SelectionMode);
    pub fn select_to(&mut self, to: Point);
    pub fn selection(&self) -> Option<&Selection>;
    pub fn clear_selection(&mut self);
    pub fn selection_text(&self) -> String;
    pub fn set_word_separators(&mut self, separators: &str); pub fn word_separators(&self) -> &str;
}
```

One selection per terminal, in absolute line numbers, so it stays on its text while the view scrolls and while a full scrollback drops lines. `Simple` runs from cell to cell and takes a wide character whole; `Word` grows both ends to whole words, following a word across soft wraps (a word is a run of cells that are neither blank nor one of the word separators; a separator or blank selects itself); `Line` grows to whole logical lines; `Block` is the rectangle between the start and the end. The text takes clusters and wide characters whole, joins soft-wrapped rows (keeping the blanks at the wrap, dropping wrap spacers), ends every other line with `\n` without its trailing blanks, and gives a block's columns per line. The terminal ends a selection when its first line leaves the scrollback, when the screen switches (alternate screen) or resets (RIS, which keeps the separators), and when a resize changes the width, because reflow renumbers lines; a height change keeps it. Clearing it when output overwrites selected text is the renderer's call (the app does it with its row fingerprints). Nothing on the feed path touches it.

### detect

```rust
pub struct DetectOptions { pub urls: bool, pub paths: bool }      // default: both
pub enum Kind { Url, Path }
pub struct Detected { pub kind: Kind, pub start: Point, pub end: Point /* inclusive */, pub target: String,
                      pub candidates: Vec<String>, pub line: Option<u32>, pub column: Option<u32> }
pub fn candidates(path: &str, cwd: Option<&str>) -> Vec<String>;
impl Terminal {
    pub fn detect_at(&self, at: Point, options: DetectOptions) -> Option<Detected>; // the link covering a cell
    pub fn detect_viewport(&self, options: DetectOptions) -> Vec<Detected>;         // every link with a cell on screen
    pub fn cwd(&self) -> Option<&str>;                                               // last OSC 7 directory, kept across RIS
}
```

Detection runs only when asked (the pointer over a cell, or the viewport while the open modifier is held); the feed path only stores the OSC 7 directory. The text is the row's logical line, read like search reads it (clusters whole, wide and wrap spacers skipped, soft-wrapped rows joined), at most 4096 characters around the row, and scanned by hand without regular expressions (`detect/scan.rs`). URLs: `scheme://` for a fixed list of schemes, `mailto:`-style schemes, and `www.` (opened as `https://`); bracketed IPv6 hosts; trailing punctuation and unbalanced closing brackets and quotes are trimmed, like kitty and iTerm2. Paths: absolute, `~/`, `./`, `../`, Windows `C:\` and `C:/`, a relative path with a slash, or a bare name with a known extension or a known file name (`Makefile`, `.gitignore`); quoted paths may contain spaces; a location follows as `:line[:col]`, `(line[,col])` (tsc, MSBuild) or `", line N` (Python). Prose like `and/or`, `1/2` and `TCP/IP` is not a path. A span touching an OSC 8 hyperlink cell is dropped: explicit links win. Paths are only candidates: the engine does no file system I/O, so `candidates` lists where one may be (as written when absolute or `~/`, else joined to the OSC 7 directory and normalized, and without a diff header's `a/` / `b/` prefix), and the embedder checks existence off the UI thread before underlining or opening it. On capy-box a 120x40 screen of compiler and log output takes about 0.1 ms for the whole viewport and 0.6 µs for one cell; the worst case, one 4800-character soft-wrapped line with nothing to find, 0.25 ms and 0.15 ms (`cargo bench -p termy-engine`).

### input

```rust
#[derive(Clone, Copy, Default)]
pub struct InputModes { pub app_cursor: bool, pub app_keypad: bool, pub bracketed_paste: bool, pub focus_events: bool,
    pub mouse: MouseMode, pub mouse_encoding: MouseEncoding, pub kitty_flags: u8, pub alt_screen: bool, pub newline: bool }  // newline = LNM: Enter sends CR LF (legacy only)
pub enum MouseMode { None, X10, Normal, ButtonEvent, AnyEvent }   // 9 / 1000 / 1002 / 1003
pub enum MouseEncoding { X10, Sgr, Urxvt }                           // default / 1006 / 1015
pub struct KittyFlags;  // DISAMBIGUATE, REPORT_EVENT_TYPES, REPORT_ALTERNATE_KEYS, REPORT_ALL_KEYS, REPORT_ASSOCIATED_TEXT (u8 consts)
pub struct Mods(u8);    // SHIFT=1 ALT=2 CTRL=4 SUPER=8 CAPS_LOCK=64 NUM_LOCK=128 (kitty bit values)
pub struct KeyEvent<'a> { pub key: Key, pub mods: Mods, pub action: KeyAction, pub text: &'a str,
    pub shifted_key: Option<char>, pub base_layout_key: Option<char> }
pub struct MouseEvent { pub action: MouseAction, pub button: Option<MouseButton>, pub col: u16, pub row: u16, pub mods: Mods }
pub fn encode_key(ev: &KeyEvent, modes: &InputModes, out: &mut Vec<u8>);
pub fn encode_mouse(ev: &MouseEvent, modes: &InputModes, out: &mut Vec<u8>) -> bool;   // false = not reported, caller may use it
pub fn encode_paste(text: &str, modes: &InputModes, out: &mut Vec<u8>);
pub fn encode_focus(focused: bool, modes: &InputModes, out: &mut Vec<u8>);
```

`Key` is platform-neutral: `Char(c)` (the key's unshifted character on the active layout), Enter, Tab, Backspace, Escape, arrows, Home/End/PageUp/PageDown, Insert/Delete, `F(1..=35)`, `Keypad(Keypad)`, lock keys, PrintScreen, Pause, Menu, `Modifier(ModifierKey)`. `text` is what the key typed with the current layout and modifiers; macOS Option-as-Alt is the app's call (clear ALT and pass the composed text, or keep ALT).

Legacy encoding follows the kitty spec's legacy section and xterm-256color terminfo (F13–F24 = shifted F1–F12); combinations with no legacy form (ctrl+shift+letter, super+key) use `CSI code ; mods u`. With Ctrl, a non-ASCII key whose `base_layout_key` is a legacy key encodes as that key, so Ctrl+С on a Russian layout sends ^C. With any kitty flag set, unmodified Enter/Tab/Backspace and plain text keep their legacy bytes unless REPORT_ALL_KEYS is set, cursor keys always use the CSI form, and lock modifiers are reported only with REPORT_ALL_KEYS. Paste converts `\n`/`\r\n` to `\r` and removes bracket markers from bracketed pastes.

### pty

```rust
pub struct PtyOptions { pub program: Option<String>, pub args: Vec<String>, pub env: Vec<(String, String)>, pub cwd: Option<PathBuf>, pub cols: u16, pub rows: u16 }
pub struct Pty { .. }
impl Pty {                                                  // all platforms
    pub fn spawn(opts: &PtyOptions) -> io::Result<Pty>;
    pub fn read(&self, buf: &mut [u8]) -> io::Result<usize>;   // Ok(0) = child side closed
    pub fn write(&self, bytes: &[u8]) -> io::Result<usize>;
    pub fn write_all(&self, bytes: &[u8]) -> io::Result<()>;
    pub fn resize(&self, cols: u16, rows: u16, px_w: u16, px_h: u16) -> io::Result<()>;
    pub fn try_wait(&self) -> io::Result<Option<ExitStatus>>;  // std::process::ExitStatus
    pub fn wait(&self) -> io::Result<ExitStatus>;
    pub fn kill(&self) -> io::Result<()>;                   // SIGKILL / TerminateProcess(1)
    pub fn pid(&self) -> u32;
}
impl Pty {                                                  // Unix only
    pub fn set_nonblocking(&self, nonblocking: bool) -> io::Result<()>;
    pub fn raw_fd(&self) -> RawFd;
    pub fn exit_fd(&self) -> BorrowedFd<'_>;                // pollable child-exit fd: pidfd / kqueue (EVFILT_PROC/NOTE_EXIT) / helper-thread pipe
}
pub fn default_shell() -> PathBuf;                          // $SHELL / passwd / /bin/sh; Windows: %COMSPEC% / cmd.exe
```

Layout: `pty/mod.rs` (options, re-exports), `unix.rs` + `unix_exit.rs` + `unix_sys.rs` + `unix_shell.rs`, `windows.rs` + `windows_sys.rs`. The sys files declare by hand only the symbols, constants and structs used, each cited against its header (`sys/event.h`; Windows SDK `wincon.h`, `winbase.h`, `processthreadsapi.h`, `synchapi.h`).

The child gets `TERM=xterm-256color`, `COLORTERM=truecolor`, `TERMY=1`, then `PtyOptions::env`; cwd is `cwd`, else `$HOME` / `%USERPROFILE%`.

- **Unix:** `posix_openpt`/`grantpt`/`unlockpt`/`ptsname_r` (`TIOCPTYGNAME` on macOS); `LINES`/`COLUMNS` removed; the default shell runs as a login shell (`argv[0] = "-zsh"`). Fork/exec goes through `std::process::Command` with a `pre_exec` hook doing only `setsid`, `ioctl(TIOCSCTTY)` and `signal(SIG_DFL)` (std builds argv/envp before forking and reports exec failures). EINTR is retried; EIO (Linux) reads as EOF. Child exit is always pollable: a pidfd on Linux, a kqueue on macOS, or (pidfd blocked by a sandbox or a kernel before 5.3) a pipe that a helper thread closes after `waitpid`. Drop never blocks and never leaks a thread for good. It sends SIGHUP; a child still running gets 3 s on a detached reaper thread, which then SIGKILLs its process group (the child is a session leader) and reaps it.
- **Windows:** two anonymous pipes, `CreatePseudoConsole`, then `CreateProcessW` with `EXTENDED_STARTUPINFO_PRESENT`, a `PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE` attribute list, `STARTF_USESTDHANDLES` with null handles (so the child gets the console's, not ours), and a sorted UTF-16 environment block. The command line is quoted by MSVC rules. Exit status comes from `WaitForSingleObject` + `GetExitCodeProcess`. Drop closes the output pipe, then `ClosePseudoConsole` (which can block until output is read, and terminates attached processes).

### config

TOML file at `$XDG_CONFIG_HOME/termy/config.toml` (fallback `~/.config/termy/config.toml`; macOS also `~/Library/Application Support/termy/config.toml`). Missing file → defaults. Unknown keys → warnings, not errors. Parse errors report line and column.

```toml
[font]
family = "Menlo"          # default: Menlo on macOS, Consolas on Windows, monospace elsewhere
size = 14.0
line_height = 1.4

[window]
padding = { x = 12, y = 8 }
opacity = 1.0

[cursor]
style = "block"   # block | bar | underline
blink = true

[keyboard]
option_as_alt = "none"   # macOS: none | left | right | both

[scrollback]
lines = 10000

[images]
memory_limit = 320        # MiB of decoded inline images per terminal; 0 turns them off

[selection]
word_separators = "\"'`()[]{}<>|;,│"   # besides whitespace

[shell]
program = "/bin/zsh"
args = ["-l"]

[theme]
foreground = "#c0caf5"
background = "#1a1b26"
cursor = "#c0caf5"
selection = "#33467c"
palette = ["#15161e", "#f7768e", ...]   # 16 entries
```

```rust
pub struct Config { pub font: FontConfig, pub window: WindowConfig, pub cursor: CursorConfig, pub keyboard: KeyboardConfig, pub scrollback: ScrollbackConfig, pub selection: SelectionConfig, pub shell: ShellConfig, pub theme: Theme }
// FontConfig { family: String, size: f32, line_height: f32 }   WindowConfig { padding: Padding { x: u16, y: u16 }, opacity: f32 }
// CursorConfig { shape: CursorShape, blink: bool } (TOML key `cursor.style`)   KeyboardConfig { option_as_alt: OptionAsAlt }  (None | Left | Right | Both)   ScrollbackConfig { lines: usize }  (≤ MAX_SCROLLBACK = 100 000)   SelectionConfig { word_separators: String }
// ShellConfig { program: Option<String>, args: Vec<String>, env: Vec<(String, String)> }
// Theme { foreground, background, cursor, selection: Rgb, palette: [Rgb; 16] }   (terminal's Rgb)
// plus general: GeneralConfig, tabs: TabsConfig, mouse: MouseConfig, clipboard: ClipboardPolicy, keybindings, light_theme
impl Config {
    pub fn load() -> (Config, Vec<ConfigWarning>);          // default path; unreadable/invalid file = defaults + warning
    pub fn from_path(path: &Path) -> Result<(Config, Vec<ConfigWarning>), ConfigError>;
    pub fn from_toml_str(src: &str) -> Result<(Config, Vec<ConfigWarning>), ConfigError>;
    pub fn default_path() -> Option<PathBuf>;
    pub fn terminal_options(&self, cols: u16, rows: u16) -> TerminalOptions;   // scrollback, cursor, theme -> Palette
}
pub struct ConfigWarning { pub pos: Option<Pos>, pub message: String }   // Display: "line:col: message"
pub enum ConfigError { Io(io::Error), Parse(ParseError) }                 // ParseError { pos: Pos, message }
```

`config.example.toml` at the repository root documents every key with its default; a test keeps it in sync with `Config::default()`. Sections: `[general]`, `[font]`, `[window]`, `[cursor]`, `[keyboard]`, `[scrollback]`, `[images]`, `[selection]`, `[mouse]`, `[links]`, `[shell]`, `[clipboard]`, `[tabs]`, `[theme]`, `[keybindings]`. `config/sections.rs` holds the app-side ones (`GeneralConfig`, `TabsConfig`, `MouseConfig`, `LinksConfig`) and their enums (each with every old spelling in `NAMES`), and `NOT_SUPPORTED`: keys of Termy's previous config whose features don't exist yet, which parse and warn.

Themes (`config/themes.rs`): Termy's old built-ins as data, `themes/termy.tsv` (termy, termy-light, tokyo-night, solarized-dark, one-dark, monokai, palenight) and `themes/collection.tsv` (818 iTerm2-Color-Schemes themes, MIT), one line each; then the rewrite's own (`THEMES`) for ids the old set lacks. `Theme::named` matches any spelling the old `normalize_theme_id` did; an id in both sets keeps the old colors. 148 KiB of binary.

Migration (`config/legacy.rs`): `Config::load` finds no `config.toml` but the old `config.txt` (same folder; `%APPDATA%\termy` on Windows) and writes `config.toml` from it, leaving `config.txt` alone. Every old key maps (`SIMPLE` plus special cases: theme pair, padding, pane focus to `inactive_pane_dim`, `auto_hide_tabbar`, `macos_option_as_alt`, `[colors]`); keybinds become chords (`secondary` = Cmd on macOS, Ctrl elsewhere; old action names mapped, later binds of a chord win, `clear` kept); unsupported keys are written as `# not supported yet:` comments; anything else (unknown keys, actions without an equivalent, key sequences, tasks) is listed in the header. Golden tests migrate the old `default_config.txt` and a heavily customised sample. The TOML subset (`config/toml.rs`) supports comments, bare/quoted/dotted keys, `[tables]`, basic and literal strings with escapes, integers (dec/hex/oct/bin, `_` separators), floats (incl. `inf`/`nan`), booleans, multi-line arrays and inline tables; multi-line strings, dates and `[[arrays of tables]]` are rejected with an error. Nesting (arrays, inline tables, dotted-key parts) is capped at 64 levels and a table at 1024 keys, so any input parses in linear time without overflowing the stack.

### session

```rust
pub struct SessionOptions { pub pty: PtyOptions, pub terminal: TerminalOptions }
impl SessionOptions { pub fn from_config(config: &Config, cols: u16, rows: u16) -> Self; }
pub struct Session { .. }
impl Session {
    pub fn spawn(opts: SessionOptions, wake: impl Fn() + Send + 'static) -> io::Result<Session>;
    pub fn from_config(config: &Config, cols: u16, rows: u16, wake: impl Fn() + Send + 'static) -> io::Result<Session>;
    pub fn with_terminal<R>(&self, f: impl FnOnce(&mut Terminal) -> R) -> R;   // locks; re-arms the wake
    pub fn write(&self, bytes: &[u8]);                                         // never blocks; queues what the pty won't take
    pub fn resize(&self, cols: u16, rows: u16, px_w: u16, px_h: u16) -> io::Result<()>;  // terminal, then pty (SIGWINCH)
    pub fn is_alive(&self) -> bool;
    pub fn exit_status(&self) -> Option<ExitStatus>;
    pub fn pid(&self) -> u32;
}
```

No timers and no busy loops on any platform; an idle session measures ~0 CPU. `wake` fires on an IO thread when output lands and no earlier wake is unconsumed; `with_terminal` consumes it. Output is fed in chunks of up to 64 KiB per terminal lock; `take_output()` replies join the input queue unless 16 MiB is already queued for the child (a program flooding queries without reading its input). Exit is published only after all output has been fed, followed by a final wake. Layout: `session/mod.rs` (API, shared state, `feed`/`finish`), `io_unix.rs`, `io_windows.rs`.

- **Unix:** one IO thread sleeps in `poll` on the non-blocking master, a wake-up socket pair and the child-exit fd. Master EOF is not exit: a child that closes its tty keeps the session alive until it exits. Input the master does not take immediately is flushed on `POLLOUT`. After child exit it reads to EOF once the master reports `POLLHUP` (all slave fds closed: the kernel delivers pending output first). It waits at most 100 ms while another process, such as a background job, still holds the pty. Then it reaps and fires the final wake. Drop stops the thread through the socket and returns at once; the `Pty` drop hangs up the child and leaves the rest to the reaper.
- **Windows:** ConPTY pipes are synchronous and not pollable.
  - A reader thread blocks in `ReadFile` and feeds output.
  - A control thread blocks in `WaitForMultipleObjects` on an auto-reset input event and the process handle. On the event it writes the queued input; on process exit it calls `ClosePseudoConsole`, which flushes the console host so the reader drains the last output, sees EOF, and publishes the exit.
  - `write()` always queues and signals the event, because pipe writes can block.
  - Drop sets shutdown, signals the event, and closes the console.

Measured on capy-box: the kernel pty, not the session, bounds throughput (a bare blocking `read` loop: `seq 1 5000000` 4.6 s, 200 MB of `yes` 3.7 s; through `Session` with the real `Terminal`: 5.3 s and 4.3 s, of which `Terminal::feed` is 0.45 s and 0.49 s).

### shell_integration

```rust
pub struct Features { pub cwd: bool, pub title: bool }          // OSC 133 marks are always on
pub enum Shell { Bash, Zsh, Fish }
pub fn apply(opts: &mut PtyOptions, features: Features) -> Option<Shell>;  // called by SessionOptions::from_config
```

Scripts in `crates/engine/shell-integration/` are embedded with `include_str!` and written once per process to `$XDG_CACHE_HOME/termy/shell-integration-<content hash>/` (else `~/.cache`, `~/Library/Caches` on macOS), each file through a temporary name. `apply` rewrites the pty options, never a dotfile:

- **zsh:** `ZDOTDIR` points at our `zsh/` directory (the user's value, from `[shell] env` or the environment, travels in `TERMY_ZDOTDIR`). Its `.zshenv` restores `ZDOTDIR`, sources the user's `.zshenv`, and loads the hooks into interactive shells; zsh then reads the user's `.zprofile`/`.zshrc`/`.zlogin` itself. The hooks:
  - `precmd` sends `D;status` (only after a command ran), OSC 7, the title and `A`, and appends `B` to `PS1`.
  - `preexec` sends `C` and the command as the title, and moves the precmd hook last, so themes that rebuild `PS1` in their own precmd keep `B`.
  - Until then (the first prompt), a `zle-line-init` hook sends `B` when `PS1` lacks it.
- **bash:** `bash --posix` with `ENV` naming `bash/termy.bash` and `TERMY_BASH_INJECT=login|1` (the default shell and `-l`/`--login` are login shells; other arguments disable the integration).
  - The script turns posix mode off and sources what bash would have: for a login shell, `/etc/profile` and the first of `~/.bash_profile`, `~/.bash_login`, `~/.profile`; otherwise `/etc/bash.bashrc` and `~/.bashrc`.
  - It then wraps `PROMPT_COMMAND` (a string or, in 5.1+, an array): first a function that saves `$?` and returns it, so the user's commands still see it; last the hook. The hook sends `D`, OSC 7 and the title, and wraps `PS1` in `A`/`B` again whenever the user's code rebuilt it.
  - `C` comes from `PS0` on 4.4+, whose `${a[ran=1]}` subscript sets a flag without printing. On older bash (3.2 on macOS) it comes from a DEBUG trap, unless the user has one.
- **fish:** our directory goes first in `XDG_DATA_DIRS` (the user's value in `TERMY_XDG_DATA_DIRS`). `fish/vendor_conf.d/termy-shell-integration.fish` restores it and, on the first prompt, wraps `fish_prompt` to send `B`. fish 4 sends `A`/`C`/`D` and OSC 7 itself; on fish 3 the script adds them.

`TERMY_SHELL_FEATURES` (`cwd,title`) tells the scripts which optional parts to run. Tests drive every installed shell (bash, zsh, fish, starship, plus `/bin/bash`, which is 3.2 on macOS) through a pty and a `Session`. They check the raw marks, exit statuses, URL-encoded OSC 7, the engine's `last_command()`/`Event::Cwd`, and that the user's startup files and prompt hooks still run and see `$?`.

## `termy-ffi`

C ABI over the engine in the spirit of libghostty: a native front end (Swift/AppKit, C, Zig, ...) embeds the engine without Rust. Library name `termy` (cdylib + staticlib + rlib), zero dependencies besides `termy-engine`. The header `crates/ffi/include/termy.h` is hand-written and is the contract: it documents ownership, lifetimes and threading for every function.

| Module | Owns |
| --- | --- |
| `abi` | `termy_result_t` codes, per-thread `termy_last_error_message`, the panic guard, null/slice/UTF-8 checks, caller-buffer copy |
| `terminal` | `termy_terminal_t`: new/free, feed, resize, cursor, title, replies (`read_output`), events (`next_event`), modes, text, scrollback, OSC 52 policy (`clipboard_policy`, `set_clipboard_policy`, `pending_clipboard_read`, `answer_clipboard_read`; `termy_config_clipboard`) |
| `render` | packed rows, styles, graphemes, hyperlinks, style runs, damage |
| `image` | `termy_placement_t`, `termy_image_t`: `termy_image_placements`, `termy_image_get` (borrowed RGBA), `termy_image_count`, `termy_image_generation`, `termy_image_animate` |
| `selection` | `termy_selection_*` on the terminal handle: start/update/clear, mode, range, `contains`, text, word separators; `termy_terminal_viewport_line` |
| `detect` | `termy_detect_at` (a cell's link, its target and path candidates as NUL-terminated strings in one buffer), `termy_detect_viewport` (spans only), `termy_terminal_cwd` |
| `search` | `termy_query_t` (`termy_search_query_new`: text or regex, sensitive/insensitive/smart, parse errors with a byte position), `termy_search_next` (forward/backward from a point), `termy_search_all` into a caller buffer, `termy_terminal_lines` |
| `palette` | `termy_rgb_t`, `termy_palette_t` get/set |
| `input` | `termy_encode_key/mouse/paste/focus/clipboard_reply` |
| `config` | `termy_config_t`: default/load/load_file/parse, warnings, accessors |
| `session` | `termy_session_t` (Unix): new with wake callback, `with_terminal`, write, resize, liveness, exit status |

Conventions:
- Opaque handles `termy_terminal_t`, `termy_session_t`, `termy_config_t` with explicit `_new`/`_free`. Enumerations are `typedef uint32_t` (or `uint8_t` inside packed render structs) with `#define` constants. `TERMY_ABI_VERSION` / `termy_abi_version()`.
- Fallible functions return `termy_result_t` (`TERMY_OK`, `_ERR_NULL`, `_INVALID`, `_BUFFER_TOO_SMALL`, `_NOT_FOUND`, `_IO`, `_PARSE`, `_BUSY`, `_PANIC`); pure queries return values and 0/false/NULL for a NULL handle. Every pointer is null-checked, every index range-checked, every `const char *` and text buffer UTF-8-checked, so no argument reaches a panic.
- Caller buffers take `(buf, cap, len*)`: `*len` is always the size needed, `TERMY_ERR_BUFFER_TOO_SMALL` when it exceeds `cap`. Borrowed pointers (rows, titles, events, config strings) live until the next mutating call on the handle.
- Panics: every entry runs under `catch_unwind` and returns `TERMY_ERR_PANIC` where panics unwind (debug/test); the workspace release profile is `panic = "abort"` (Cargo cannot override it per crate), so release builds abort on an internal bug.

Rendering copies nothing: `termy_terminal_row` hands out a pointer to the engine's own cells. `termy_cell_t` is `{ uint32_t content; uint16_t style; uint16_t flags; }`, which is the engine's packed `u64` (content | style << 32 | flags << 48, style id bits 16-17 in the top two flag bits; `TERMY_CELL_STYLE(cell)` reassembles the id) on little-endian targets; both sides assert size 8, and Rust also asserts little-endian. Styles resolve per id to `termy_style_t` with the palette applied (each color keeps its tag and index too). `termy_terminal_row_runs` coalesces a row into UTF-8 style runs for simple front ends.

A `termy_terminal_t *` is a small FFI struct: the terminal (owned, or borrowed from a session for the duration of a callback) plus an event queue, so events can be polled one at a time with their payload borrowed until the next poll, and a reply buffer, so `read_output` works with any buffer size. Sessions expose their terminal only through `termy_session_with_terminal(s, fn, userdata)`, which holds the session lock for the call; a guard/unlock pair would let C forget the unlock. Re-entrant `with_terminal`/`resize` on the same session return `TERMY_ERR_BUSY` instead of deadlocking, and `termy_session_free` from inside the session's own callback or wake is ignored instead of joining the IO thread from itself. The wake callback runs on the IO thread without the terminal lock.

Verification: Rust integration tests call every entry point as C would, including NULL and invalid arguments (`tests/{terminal,input,config,session,selection,search}.rs`). `tests/c_abi.rs` builds `tests/c/smoke.c` with the system `cc` (`-std=c11 -Wall -Wextra -Werror -pedantic`) against the header and `libtermy.a` and runs it (terminal, styles, graphemes, runs, events, replies, palette, keys, mouse, paste, config, a session running `printf hi` with a wake, selection modes and text, regex and literal search), and compiles the header as C++17. `tests/header.rs` keeps the header in sync: declared functions equal exported ones and all link, every `#define` equals its Rust constant, and a generated C program prints `sizeof`/`_Alignof`/`offsetof` for every struct and typedef, compared with Rust's.

Sizes (release, x86_64 Linux): `libtermy.so` 913 KB (717 KB stripped, 62 exported functions); `libtermy.a` 26 MB as an archive (it carries std), and a C program statically linked against it with `--gc-sections` and stripped is 709 KB.

## `termy` app

Rune desktop app: windows of one terminal surface each. Core `rune` with hand-built UI (no rune-kit): the app is a terminal surface, not a forms UI. Its only dependencies are `termy-engine` and `rune`, pinned to one commit of `lassejlv/rune`: a fork of Rune `dev` at d49e7d6 plus the grid fast path below, to be upstreamed (`crates/app/Cargo.toml`; Rune's `[patch.crates-io]` table is repeated at the workspace root, as Rune requires, at the same fork commit) with only `accessibility`, `dbus`, `metal-backend`, `svg` (the tab and find bar icons) and `x11` of its features: spellcheck, PDF preview, web video, macOS media, the web JSPI runner, embedded Inter, PNG images and Wayland client-side decorations are off (the window draws its own titlebar and neither grid nor chrome uses Inter), and every scene renders pixel-identically without them. `rune::set_app_id("com.lassevestergaard.termy")`, first in `main`, makes the Wayland `app_id` and X11 `WM_CLASS` the bundle id, which names the desktop entry (`crates/app/assets/linux/com.lassevestergaard.termy.desktop`). One asset ships in the binary: Symbols Nerd Font Mono 3.5.1 (`crates/app/assets/`, MIT with the icon sets' own licences, 2.6 MB), registered as the window's font in place of Rune's Inter and named only by icon cells after the configured family, because icon TUIs (lazygit, starship, nvim trees) otherwise draw tofu on any system without a Nerd Font, as kitty, Ghostty and WezTerm avoid the same way; `font.builtin_symbols = false` leaves it out.

| Module | Owns |
| --- | --- |
| `app` | `Term` (the window's state: config, metrics, tabs), `AppSpec`/`App` wiring with the titlebar, `poll` (wake → the panes on screen), mode 2026 hold, cursor and text blink, events from every pane, focus, IME, paste, copy, the close request |
| `tabs` | `Tab` (panes, split tree, focus, zoom); opening, switching, moving and closing tabs; splitting, focusing, resizing, zooming and closing panes; the close confirmation; laying the current tab out |
| `pane` | `Pane`: one terminal (backend, screen, size, rectangle, its own cell metrics and font zoom, modes, hover, cwd, title, search, pointer); refresh, regrid, the running foreground program |
| `layout` | the split tree: pane and divider rectangles, the neighbour on a side, resizing, equalizing, adding and removing panes (pure geometry) |
| `chrome` | the band across the top: titlebar on macOS (traffic lights), caption buttons on Windows and frameless Linux, a plain tab bar under a server frame (pure geometry) |
| `actions` | what `[keybindings]` actions do: font size, new window, page/top/bottom/prompt scrolling, last output selection, clear scrollback |
| `reload` | the config watch, applying a changed config, the light/dark theme switch, the notice |
| `backdrop` | `[window] translucent` and `opacity`: the blur each platform asks for, the frost over it, the solid fallback, the appearance the theme gives the window |
| `notify` | programs asking for attention (OSC 9/777/99, the bell): the tab's mark until viewed, the background window's attention request, OSC 99 occasion, close and liveness queries |
| `searchbar` | the find panel: query, count, case toggle, previous/next and close, material or surface with a shadow |
| `scrollbar` | a pane's scrollbar: when it shows, the thumb's place and length, dragging along it |
| `status` | what programs report: OSC 9;4 progress (lapsing after 15 s) and OSC 7501 status per pane, the taskbar/Dock progress and badge, the background notice for a program that needs the person |
| `tabbar` | the tab row: titles, status marks, progress bars, close buttons and widths as `[tabs]` says, the new-tab button |
| `title` | tab titles from `[tabs] tab_title_*`: explicit, shell (prompt and command formats under OSC 133), fallback |
| `clipboard` | OSC 52 reads: answering at once under `read = "allow"`, the question under `"ask"`, the answer to the pane that asked |
| `editor` | `open_config`: writing the example config when the file is missing, handing it to the system's text editor, or an editor in a new tab |
| `search` | the search bar: query, current match and count, visible matches for highlighting |
| `trace` | `TERMY_TRACE`: frame CPU, update gaps and key-to-frame latency of a live window; `TERMY_STARTUP`: the first frame's time after `main`, on stderr |
| `backend` | `Backend`: `Pending`, `Live(Session)`, or `Local` (a `Terminal` with no child: scenes, tests, the spawn-error message) |
| `screen` | `Screen`: terminal rows → `rune::GridRow`s, damage, content hashing and row reuse, double-width/height rows; `screen/row.rs` builds one row (spans, fills, pinned cells, decorations, box drawing) |
| `caret` | the cursor as drawn: cell, shape, colors, the glyph under a block |
| `boxdraw` | box drawing (U+2500–257F), block elements (U+2580–259F), braille, sextants, dashes, powerline separators and agent marks (⏴⏵⏶⏷⏸⏹⏺ ⧉ ⎿) as vector shapes |
| `colors` | palette, SGR 7 and DECSCNM resolution; sRGB bytes → Rune's linear colour |
| `metrics` | cell size and decoration geometry from the configured font |
| `keys` | chords → `[keybindings]` actions, else Rune key events → `input::encode_key` |
| `links` | `[links]`: the detected URL or path under the pointer while the open modifier is held (paths checked on disk on a thread, never on the UI thread), underlined; a click with the modifier opens it (http/https/mailto through Rune, other schemes, files and directories with the system's opener, files under `file_opener = "editor"` in the editor template or `$VISUAL`/`$EDITOR` in a new tab at the line) |
| `mouse` | selection gestures (the engine's `selection`), mouse reports, middle-click paste, wheel |
| `view` | the element tree: the tab row, each pane's grid, cursor, preedit and IME anchor, the veil over panes without the keyboard, the dividers, the search bar, notice and close confirmation |
| `scenes` | canned byte streams for headless renders |

**Windows, tabs and panes.** A window holds tabs; a tab holds a tree of splits (`layout::Node`: a pane, or two children along a row or column at a ratio) and a pane per leaf, each with its own `Session`. Only the current tab is drawn: its panes' rectangles come from the tree laid out in the area below the band, each pane's grid fits its rectangle (and resizes its pty), and a zoomed tab lays its focused pane out alone. `poll` drains events from every pane (titles name the tabs, bells and notifications reach the window) but reads and builds rows only for the panes on screen, so background tabs cost nothing until shown. Input goes to the focused pane; pointer events go to the pane under the pointer (`Term::on_pane`), and a press focuses it. The band (`chrome`) is the titlebar where the window draws its own (`App::titlebar`: the macOS traffic lights at its leading end, Rune's caption buttons at its trailing end on Windows and frameless Linux; `Cx::chrome_insets` says what they take), so the panes never sit under the window's controls; under a server-drawn frame it is a tab bar shown by `[window] tab_bar`.

**Rendering.** The screen is one `rune::grid` element, Rune's terminal primitive: per row one line (narrow cells with colour, weight and italic spans), cells pinned to their columns (wide CJK and emoji, grapheme clusters, and glyphs whose advance isn't one cell, found once per character with `rune::text::advance`), background and selection fills, and a vector layer (underline styles, strikethrough, overline, box drawing, blocks). Cell width is the font's advance and cell height `font.size` × `font.line_height` (Termy's previous meaning), both snapped to whole device pixels as kitty and Ghostty do, the padding too, so every row and column starts on a pixel. The row's line is tracked by what the width snapping added (`TextStyle::tracking`) so its glyphs land on their columns; the fork's ASCII fast path lays tracked rows out by table too (lassejlv/rune bf99c25b; before it, tracking sent every row to shaping and a dense 200x50 frame took 12 ms instead of 3). The family list is `"<font.family>", ui-monospace`, so a missing font falls back to the platform's monospace font, never a proportional one. Cells turn off `liga`, `clig`, `calt` and `dlig` (one glyph per cell: no `->` arrows); the shared line also turns off `ccmp`, which only acts on combining marks (those cells are pinned clusters, which keep it) and whose contextual rules would keep the fast path below off for JetBrains Mono. A pinned glyph shrinks only when its ink overflows its cells. A run of Brahmic or Southeast Asian letters, whose vowel signs have cells of their own, is pinned as one text over all its cells so the word shapes together. Characters fonts draw badly in a cell (box drawing, blocks, braille, sextants, dashes, powerline separators, and the media symbols and ⎿ that Claude Code marks lines with, which most Linux systems only have as colour emoji or em-wide CJK glyphs) are vector shapes in the text colour. A line of printable ASCII in a fixed-pitch face isn't shaped: the fork lays it out from a template of the face's 95 printable glyphs per style and scale, used only after the shaper reproduced every character and every ordered pair and the font's tables showed nothing (ligatures, contextual rules) that could act on a longer run. It draws the same pixels as the shaped line. Other rows (non-ASCII text, a font with programming ligatures) are shaped by Parley as before.

**Damage and reuse.** `poll` locks the terminal once per wake. It drains events and reads only damaged rows. Each row is first fingerprinted: a hash of its cells, their resolved colours and attributes, grapheme clusters, the hovered link and the wrap flag (selected columns are mixed in separately). A row whose hash matches one of the previous frame's rows (at any position: a scroll reuses every moved row) or one of a screenful of rows that recently left the screen (leaving vim or less, paging back) reuses that `Rc<GridRow>`, so Rune keeps its shaping and drawn instances. Only a miss reads the row into spans, fills, pinned cells and shapes and allocates a `GridRow`. Then the damage is cleared. Nothing allocates per cell: scratch buffers are reused.

**Frame cost** (200×50, release, headless, JetBrains Mono; `cargo test -p termy --release -- --ignored frame_timings --nocapture`): with every cell its own colour and every 7th bold, a full screen of new content takes 3.0 ms: rows 0.5 ms, glyph emission 2.3 ms, layout the rest. Word-coloured output takes 1.9 ms: rows 0.22 ms, emission 1.6 ms. Before the grid fast path these were 11.9 and 5.8 ms, nearly all Parley shaping; glyph emission is now the main cost. A screen seen before (the screen under vim when it exits) takes 0.25–0.37 ms. A one-line scroll takes 0.3–0.46 ms, one changed row 0.3–0.37 ms, and nothing changed 0.05 ms.

**Events.** The title goes to the window. OSC 52 writes go to the clipboard; reads are refused. OSC 7 stores the shell's working directory (for windows opened later) and sets the macOS represented file. BEL tints a focused window for 120 ms (one wake, no animation) and asks for attention (urgency hint, Dock bounce) when unfocused, cleared on focus.

**Idle.** The session's wake calls Rune's `Waker`; there is no timer. A blinking cursor (window focused, terminal asks for blink) arms `Tx::wake_after` for the next phase and stops blinking 15 s after the last input (GTK's blink timeout), so an idle window draws nothing. Synchronized output (2026) holds the frame until the mode resets or 150 ms pass.

**Input.** `App::on_key_capture` takes every key before Rune's focus navigation, so Tab reaches the shell; `on_key_up_capture` sends releases only when kitty's event-type flag is on, and never for a key whose press a keybinding or the search bar took. Chords in `[keybindings]` run their action first (see below); a paste is bracketed by `encode_paste`. IME commits are typed, the preedit is drawn at the cursor, and an `ime_cursor` anchor (purpose `Terminal`) places the candidate window; it stays at the cursor's cell while an application hides the cursor and on the bottom row while the view is scrolled back, because Rune turns the input method off without one. Lone modifier keys reach the application under kitty's "report all keys" (Rune's `App::modifier_keys` opt-in, delivered to the window's `on_key`). On macOS, `keyboard.option_as_alt` picks which Option keys act as Alt (Rune's `ime_option_as_alt_mode` on the IME anchor). Pointer: drag selects (double-click words, triple-click lines, both across wrapped rows; Alt+drag a block); dragged past the top or bottom it scrolls history every 50 ms (`Tx::drag_repeat_after`), faster further out, and stops when the pointer comes back. A finished selection is offered as the X11/Wayland primary selection, and middle-click pastes it. An OSC 8 link under the pointer is underlined with a pointer cursor; Ctrl+click (⌘+click on macOS) opens http(s), mailto, ftp and file links with the platform opener (`Tx::open_url`). When the application enables mouse reporting, presses, drags, releases (and motion in 1003) are reported instead, and Shift forces selection. The wheel reports to such applications (one report per notch, as xterm and kitty send; Shift scrolls instead), sends arrow keys on the alternate screen, and otherwise scrolls history, three lines per notch or one per cell of trackpad travel. Typed input (keys, pastes, input-method text) scrolls back to the bottom; focus and mouse reports leave a scrolled-back view where it is.

**Selection** is the engine's (`selection`): it stays on its text while the view scrolls and while a full scrollback drops lines, and ends when its first line leaves the scrollback, the screen switches, or the width changes. The app also ends it when output changes a selected line (the row's fingerprint changed at the same absolute line). Word separators come from `[selection] word_separators` and change live.

**Keybindings and actions.** `keys::binding` names a key by the character it types without modifiers (so Ctrl+Shift+C is `ctrl+shift+c`; a chord without Shift also matches what Shift types: `ctrl+plus`; a key that types a non-ASCII character also matches as the US key at its place, so Ctrl+Shift+С on a Russian layout copies) and finds it in `config.keybindings` before anything is encoded for the application. History and prompt actions act on the main screen only. The font size actions remeasure the cells at a new size and regrid: the window keeps its size, the grid gains or loses cells and the engine reflows. New windows are Rune windows (`open_window`) with their own `Term` and `Session`, in the cwd OSC 7 reported; the app ends with the last one.

**Live config.** Each window watches the config file with `config::watch` (inotify / kqueue on a thread, no polling) and reloads through its `AppHandle`. `Term::apply_config` redoes only what changed: font or padding remeasure and regrid, a theme replaces the terminal's palette (`Terminal::set_palette`) and drops the row cache, a cursor change sets the terminal's default cursor (`set_default_cursor`, which leaves an application's DECSCUSR alone), keybindings swap. A file that no longer parses keeps the config; problems (and startup warnings) show as a notice for 8 s, an overlay that takes no input. With `[theme] name = { light, dark }` a zero-size element keyed by `Cx::system_dark` remounts when the appearance changes, and its `on_mount` switches the palette.

**Search.** The bar is an overlay; while it is open, keys and pastes edit its text. Each sync finds the matches on screen with `Terminal::search` from the line above the screen (at most 4096), and a row's match columns (and whether one is current) are part of its cache key, so moving between matches rebuilds only the rows whose highlights change. The count walks all matches with repeated searches, capped at 9999. A current match off screen or under the bar is scrolled to the middle (`View::Line`, applied inside `refresh` after the selection bookkeeping).

**Shell integration and notifications.** Prompt jumps use `Terminal::prompt_line` and select-last-output uses `Terminal::last_command` (OSC 133 marks). OSC 9 / 777 notifications become a notice and, when the window isn't focused, an attention request: `rune` re-exports no desktop notification API at the pin. The terminal gets the cell size in device pixels on every regrid, for XTWINOPS 14/16.

**Double-width and double-height rows** (DECDWL, DECDHL; `RowView::line_size`) use only their first `cols / 2` cells. The grid shows a blank row in their place, and an overlay draws the row's own `GridRow` in a grid scaled 2x across (`El::scale_xy`, an affine layer) or 2x both ways for DECDHL, uniform and crisp. That layer is clipped to the row and shifted up one row for the bottom half. The line size is part of the row's fingerprint. Pointer columns on such a row are halved, and the cursor draws at twice the column and width.

**Program resizes** (DECCOLM, DECSCPP, XTWINOPS 8; the engine allows them only under DEC mode 40 and has already resized the screen) follow this policy: the window is resized to fit the requested grid at the current font size if that window fits on one of the displays Rune reports (`rune::displays`). The next layout then resizes the pty. Otherwise, or when no display is known (headless), `Terminal::resize` undoes the change and the window's grid stays. The window is never resized past a display, and a request never changes the font.

**Blinking text.** SGR 5/6 text hides every other 0.8 s while some is on screen and the window is focused. The phase is part of a blinking row's fingerprint, so only those rows rebuild, and the poll asks for one wake per phase only while blinking text is visible.

**Live measurements.** `TERMY_TRACE=FILE` appends, when the shell exits, the window's frame count, frame CPU (poll to the end of the draw) p50/p95/max, the longest wait between frames showing new output, and key-to-frame latency. Under Xvfb with lavapipe on capy-box (release, 1300×860 window, bash): `cat` of a 100 MB log takes 1.37–1.64 s against 1.26–1.51 s for a bare pty read loop (the pty is the limit, about 70–80 MB/s); a 500 MB flood keeps frame CPU at p50 1.75 ms, p95 9.9 ms, max 26 ms, and the search bar opens and searches mid-flood; key-to-frame latency at a bash prompt is p50 6.0 ms, p95 6.8 ms, max 7.1 ms (43 keys); idle afterwards: 1–3 CPU ticks (10–30 ms) in 20 s and 200–220 MB RSS, most of it lavapipe's software Vulkan.

**Lifetime.** The shell (`shell.program`, else the login shell) starts in `AppSpec::setup` at the initial 80×24 grid; the first layout resizes it to the window. When it exits the window closes, as most terminals do by default. If it can't start, the window shows the error. Headless runs never start a shell.

## Packaging

One script per platform builds every release artifact from a checkout; [docs/RELEASING.md](docs/RELEASING.md) has the exact commands. Packages use the `dist` profile (`Cargo.toml`: `release` plus fat LTO, one codegen unit, `strip = true`); `release` keeps thin LTO and 16 codegen units because it builds in half the time.

| Script | Artifacts | Tested |
| --- | --- | --- |
| `scripts/package-linux.sh` | `termy-V-linux-ARCH.tar.gz` (prefix tree + `install.sh`), `termy_V_ARCH.deb` (`dpkg-deb`), `Termy-V-ARCH.AppImage` (`appimagetool`) | on capy-box: each installed in a scratch prefix and launched under Xvfb |
| `scripts/package-macos.sh` | universal `Termy.app` (`lipo`), hardened runtime + `packaging/macos/termy.entitlements`, notarized and stapled DMG and ZIP; `--no-sign` is an ad-hoc dry run | no (no Mac here) |
| `scripts/package-windows.ps1` | zip; setup.exe from `packaging/windows/termy.iss` when Inno Setup is installed | no |

`packaging/` holds what the packages add to the binary: hicolor icons cut from the old Termy icon, `termy.icns` and `termy.ico`, `Info.plist` (bundle id `com.lassevestergaard.termy`, macOS 13+, the `termy` URL scheme, folder and executable document types), and `terminfo/termy.terminfo`. The desktop entry lives with the app (`crates/app/assets/linux/`).

The Linux binary links only libc (glibc 2.35+), libm and libgcc_s; Vulkan or EGL, X11 or Wayland, xkbcommon and fontconfig are opened with `dlopen`. `package-linux.sh` fails when a new `DT_NEEDED` appears, so the .deb's `Depends` (libc6, libgcc-s1, libfontconfig1, libxkbcommon0, a Vulkan loader or EGL, Wayland or X11) can't drift.

**Terminfo.** `termy` (alias `xterm-termy`) is xterm-256color plus what Termy implements beyond it: `Tc`/`setrgbf`/`setrgbb`, `Smulx` and `Setulc` (styled, colored underlines), `Ss`/`Se`, `Sync` (2026), `BE`/`BD`/`PS`/`PE`, `fe`/`fd`, `Ms` (OSC 52) and the title. It ships with every package but stays opt-in (`[shell] term = "termy"`): `TERM` defaults to `xterm-256color` as the old Termy's did, because hosts reached over ssh rarely have the entry and their programs would fall back to a dumb terminal.

**Startup.** `TERMY_STARTUP=1` prints when the first frame was presented; `scripts/startup-bench.sh` launches a window N times (under Xvfb when there is no display) and reports the launch-to-first-frame median. On capy-box (Xvfb, lavapipe) it is 57 ms, about 50 ms of it after `main`. 22 ms of those are the first text measurement (`Metrics::measure`: fontconfig and the font files), which sizes the window and so runs before it opens; the config parse is 0.1–2 ms, and themes are read on demand (`Theme::named` parses only the matching line of the 818-theme table). A headless `--snap` (release with `tooling`) takes about 550 ms end to end, mostly lavapipe and the PNG.
