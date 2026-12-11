# Terminal protocols

What termy's engine understands, sequence by sequence, measured against Ghostty's VT reference
(<https://ghostty.org/docs/vt/reference> and its control, ESC, CSI and OSC pages), Ghostty's
external protocols page (<https://ghostty.org/docs/vt/external>), and what xterm, kitty,
WezTerm, foot and iTerm2 document that real programs send. The engine parses and keeps state;
anything shown outside the grid (notifications, progress, pointer shapes, clipboard) reaches the
embedder as an `Event` or a query on `Terminal`, and the same through `termy.h`.

Status: **yes** supported, **partial** (see notes), **planned** (being built), **no** with the
reason. Spec links point at the document the behavior follows.

## C0 controls and ESC

| Sequence | Spec | Status | Notes |
| --- | --- | --- | --- |
| BEL, BS, HT, LF/VT/FF, CR, SO/SI | [ghostty control](https://ghostty.org/docs/vt/control/bel) | yes | LNM makes LF a CR LF. |
| CAN, SUB | [vt100.net](https://vt100.net/emu/dec_ansi_parser) | yes | Abort a sequence. |
| 8-bit C1 controls | xterm ctlseqs | yes, behind config | xterm's rule: recognized only when UTF-8 is off (`[terminal] utf8 = false`, `Terminal::set_utf8`, `TerminalOptions::utf8`). Then 0x80-0x9f act as ESC and the byte minus 0x40 in every state (0x9b CSI, 0x9d OSC, 0x90 DCS, 0x9c ST, 0x84 IND, 0x85 NEL, 0x8d RI, ...) and 0xa0-0xff are Latin-1 text (OSC text kept as UTF-8). In UTF-8 (the default) raw C1 bytes are stray continuation bytes, as before. Split invariance and a fuzz round cover the 8-bit path; the UTF-8 feed path is unchanged (one branch per feed call). |
| DECSC / DECRC `ESC 7` / `ESC 8` | [ghostty](https://ghostty.org/docs/vt/esc/decsc) | yes | Per screen. |
| IND, NEL, HTS, RI `ESC D/E/H/M` | [ghostty](https://ghostty.org/docs/vt/esc/ind) | yes | |
| RIS `ESC c` | [ghostty](https://ghostty.org/docs/vt/esc/ris) | yes | Also clears program status records, pointer shapes, color stacks. |
| DECKPAM / DECKPNM `ESC =` / `ESC >` | [ghostty](https://ghostty.org/docs/vt/esc/deckpam) | yes | |
| DECALN, DECDHL, DECSWL, DECDWL `ESC # 8/3/4/5/6` | [ghostty](https://ghostty.org/docs/vt/esc/decaln) | yes | |
| SCS `ESC ( ) * + - . / F` | xterm ctlseqs | yes | ASCII, DEC special graphics, UK. |
| SS2, SS3, LS2, LS3 `ESC N/O/n/o` | xterm ctlseqs | yes | |
| DECID `ESC Z` | xterm ctlseqs | yes | Answers like DA1. |
| VT52 mode (DECANM, `CSI ? 2 l`) | vttest | yes | |
| S7C1T / S8C1T `ESC SP F/G`, DECSCL `CSI Pl ; Pc " p` | xterm ctlseqs, VT510 RM | yes | After S8C1T (or DECSCL 62-65 with Pc 0/2) every reply's `ESC [`, `ESC ]`, `ESC P`, `ESC \`, `ESC _` become C1: single bytes without UTF-8, UTF-8 encoded with it (as xterm). S7C1T, DECSCL 61 or Pc 1, and RIS go back to 7-bit; DECSCL also soft-resets. Keys and mouse reports the embedder encodes stay 7-bit. |

## CSI

| Sequence | Spec | Status | Notes |
| --- | --- | --- | --- |
| CUU CUD CUF CUB CNL CPL CHA CUP HVP HPA HPR VPA VPR | [ghostty CSI](https://ghostty.org/docs/vt/csi/cuu) | yes | |
| CHT, CBT, TBC | [ghostty](https://ghostty.org/docs/vt/csi/cht) | yes | |
| ED, EL, DECSED, DECSEL, ECH, ICH, DCH, IL, DL | [ghostty](https://ghostty.org/docs/vt/csi/ed) | yes | ED 3 clears scrollback. |
| SU, SD, REP | [ghostty](https://ghostty.org/docs/vt/csi/su) | yes | |
| DECSTBM, DECSLRM (with DECLRMM 69) | [ghostty](https://ghostty.org/docs/vt/csi/decstbm) | yes | |
| SGR incl. 38/48/58 colon forms, 4:x underline styles, 53/55 overline | xterm, kitty [underlines](https://sw.kovidgoyal.net/kitty/underlines/) | yes | |
| SCOSC / SCORC `CSI s` / `CSI u` | xterm ctlseqs | yes | `CSI s` is DECSLRM while DECLRMM is set. |
| DA1, DA2, DA3, DSR 5/6, DECXCPR, DSR 15/25/26 | xterm ctlseqs | yes | |
| DECMSR `CSI ? 62 n`, DECCKSR `CSI ? 63 ; Pid n` | VT510 RM | yes | There is no macro memory (VT510 DECDMAC macros, which xterm doesn't implement either): no space left (`CSI 0 * {`) and the checksum of nothing (`DCS Pid ! ~ 0000 ST`). |
| DECRQDE `CSI " v` | VT510 RM | yes | The whole page: `CSI rows ; cols ; 1 ; 1 ; 1 " w`. |
| DECRQUPSS `CSI & u`, DECAUPSS `DCS Ps ! u Dscs ST` | VT510 RM | yes | ISO Latin-1 (`DCS 1 ! u A ST`), the only supplemental set: 8-bit text (`[terminal] utf8 = false`) is Latin-1, so DECAUPSS has nothing else to choose and is ignored. |
| DECSCUSR `CSI Ps SP q` | [ghostty](https://ghostty.org/docs/vt/csi/decscusr) | yes | |
| DECSCA, DECSTR, DECREQTPARM, XTVERSION | xterm ctlseqs | yes | |
| SM/RM, DECSET/DECRST, DECRQM | xterm ctlseqs | yes | DECRQM answers every mode below. |
| XTSHIFTESCAPE `CSI > Ps s` | [ghostty](https://ghostty.org/docs/vt/csi/xtshiftescape) | yes | `InputModes::mouse_shift`; the embedder decides whether Shift still selects. |
| XTMODKEYS `CSI > Pp ; Pv m`, XTQMODKEYS `CSI ? Pp m`, reset `CSI > Pp n` | xterm ctlseqs | yes | modifyOtherKeys (Pp 4) levels 0-2 drive the legacy key encoder: level 2 as Ghostty and xterm decide (modified letters even with only Shift, anything with another modifier, Shift+Space, modified Enter/Tab/Backspace/Escape), level 1 only keys without a legacy form. The other resources are fixed and reported as the encoder behaves (modifyCursorKeys/FunctionKeys 2, the rest 0). The kitty protocol wins when both are on. |
| XTFMTKEYS `CSI > 4 ; Pv f`, XTQFMTKEYS `CSI > Pp g` | xterm ctlseqs | yes | The query answers `CSI > Pp ; Pv f`, 0 for the fixed resources. formatOtherKeys: 0 sends `CSI 27 ; m ; k ~`, 1 sends `CSI k ; m u`. |
| XTPUSHSGR / XTPOPSGR / XTREPORTSGR `CSI # {`, `CSI # }`, `CSI # p/q`, `CSI # \|` | xterm ctlseqs | yes | Stack of 10 (the oldest falls off). A push lists what pop restores (1 bold, 2 faint, 3 italic, 4/21 underline and its color, 5 blink, 7 inverse, 8 invisible, 9 strikeout, 30 foreground, 31 background), none or 0 for everything. XTREPORTSGR `CSI Pt;Pl;Pb;Pr # \|` answers `CSI 0 ; ... m` with what every cell of the rectangle shares. |
| XTPUSHCOLORS / XTPOPCOLORS / XTREPORTCOLORS `CSI # P/Q/R` | xterm ctlseqs, [kitty](https://sw.kovidgoyal.net/kitty/color-stack/) | yes | The whole palette (256 colors, dynamic and special colors), 10 slots; a slot number stores or restores without moving the stack; the report is `CSI depth ; stored # Q`. kitty's OSC 30001/30101 are the same stack. |
| Rectangles: DECCRA `$ v`, DECFRA `$ x`, DECERA `$ z`, DECSERA `$ {`, DECCARA `$ r`, DECRARA `$ t`, DECSACE `* x` | VT510 RM, xterm ctlseqs | yes | 1-based, relative to the margins in origin mode and clipped to them (or the page). One page: DECCRA's page numbers are ignored; overlapping copies copy what was there. DECFRA takes 32-126 and 160-255 in the pen's rendition; DECERA erases with BCE; DECSERA keeps DECSCA-protected cells. DECCARA sets or resets 0, 1, 2, 3, 4, 5, 7, 8, 9, 21 and 22-29; DECRARA reverses 1, 4, 5, 7, 8 (0: all). DECSACE 0/1 stream (default: whole rows between the corners, cells nothing was drawn on untouched), 2 rectangle (empty cells become spaces). Wide characters cut by an edge are blanked whole. |
| DECRQCRA `CSI Pi;Pg;Pt;Pl;Pb;Pr * y`, XTCHECKSUM `CSI Ps # y` | VT510 RM, xterm ctlseqs | yes | `DCS Pi ! ~ xxxx ST`: the negated 16-bit sum of the characters (masked to 8 bits; cells nothing was written to count as spaces) plus 0x80 bold, 0x40 blink, 0x20 inverse, 0x10 underline. XTCHECKSUM bits 0 (don't negate), 1 (no attributes), 3 (skip cells nothing was written to) and 4 (don't mask) as xterm; bit 2 has nothing to do here since blanks always count. |
| DECIC `CSI Pn ' }`, DECDC `CSI Pn ' ~`, DECBI `ESC 6`, DECFI `ESC 9` | VT510 RM | yes | Columns inside the scroll region and the left/right margins; DECBI and DECFI move the cursor, or at the margin shift the columns. |
| DECRQPSR `CSI 1 $ w` (DECCIR), `CSI 2 $ w` (DECTABSR), DECRSPS `DCS 1/2 $ t` | VT510 RM | yes | DECCIR carries position, page, rendition, protection, origin mode, pending wrap, single shift, GL/GR and G0-G3 (94/96 sets); DECRSPS puts back what a report said, malformed fields are skipped. Tab stops as `9/17/...`. |
| DECST8C `CSI ? 5 W` | VT510 RM | yes | Tab stops every eight columns. |
| XTSAVE / XTRESTORE `CSI ? Pm s` / `CSI ? Pm r` | xterm ctlseqs | yes | Any DEC private mode DECRQM knows; one saved value per mode, 64 modes. |
| XTSMTITLE / XTRMTITLE `CSI > Pm t` / `CSI > Pm T` | xterm ctlseqs | yes | 0 sets titles in hex (decoded up to the first bad pair), 1 reports them (XTWINOPS 20/21) in hex; 2 and 3 (UTF-8) always hold. No parameters restore the defaults. |
| XTTITLEPOS `CSI # S` | xterm ctlseqs | yes | `CSI depth ; 16 # S`. |
| XTSMPOINTER `CSI > Ps p` | xterm ctlseqs | yes | `Terminal::pointer_mode`, `termy_terminal_pointer_hide`: whether the embedder hides the mouse pointer while the user types (0 never, 1 unless the program tracks the mouse (default), 2 always, 3 also after the pointer leaves). |
| DECSWBV / DECSMBV `CSI Ps SP t` / `CSI Ps SP u` | VT520 RM, xterm ctlseqs | yes | `Terminal::bell_volume`, `termy_terminal_bell_volume`: 0-1 off, 2-4 low, 5-8 high (8 by default) for the embedder's bell. No margin bell rings; its volume is kept for DECRQSS. |
| DECAC `CSI 1 ; Pf ; Pb , \|` | VT525, xterm ctlseqs | yes | Normal text takes palette entries Pf / Pb as its default colors. Item 2 (the window frame) is the embedder's and ignored. |
| DECATC `CSI Ps ; Pf ; Pb , }`, DECSTGLT `CSI Ps ) {` | VT525 | no | They pick a VT525 color lookup table and color attribute combinations on it; termy always uses ANSI SGR color and draws every attribute itself, in true color. |
| XTMARGINS `CSI > Pm e`, report `CSI ? e` | xterm ctlseqs | partial | Options 1 (CR to the left margin also from left of it) and 2 (CR to column one from right of the right margin). Option 4 (left/right margins applied outside the scroll region) is not kept: margins work as on DEC terminals. |
| DECSASD / DECSSDT `CSI Ps $ }` / `CSI Ps $ ~` | VT510 RM | no | No status line: DECRQSS answers main display and none, a host-writable status line can't be selected, and text meant for it lands on the main display. |
| DECLL `CSI Ps q` | VT100 | no | Keyboard LEDs belong to the system, not to a program in a terminal. |
| Media copy `CSI Ps i`, `CSI ? Ps i`, DECPFF (18), DECPEX (19), DECGEPM / DECGPCM / DECGPCS / DECGRPM (43-46) | VT510 RM | no | No printer: the embedder can print or save the screen itself. 45 and 46 are xterm's reverse wraparound and logging, below. |
| DECSCPP `$ \|`, DECCOLM, DECSLPP / XTWINOPS 8, 4 and 24+, DECSNLS `* \|` | xterm ctlseqs | yes | Only while mode 40 allows program resizes. XTWINOPS 4 (pixels) needs the cell size; a 0 means the screen's size (`Terminal::set_window_state`); an empty parameter reads as 0 (the parser doesn't tell them apart). |
| XTWINOPS `CSI Ps t` 14/16/18/19 size reports, 22/23 title stack | xterm ctlseqs | yes | 22/23 with 0 (both), 1 (icon label) or 2 (title). 19 answers the screen in cells once the embedder told the screen size. |
| XTWINOPS 1 2 3 5 6 9 10 (iconify, move, raise, lower, maximize, full screen), 7 refresh | xterm ctlseqs | yes | `Event::WindowOp` (`TERMY_EVENT_WINDOW_OP`), never executed by the engine: the embedder does what its user allows. 7 redraws everything. |
| XTWINOPS 11, 13, 15 (state, position, screen size) | xterm ctlseqs | yes | From `Terminal::set_window_state`: 11 answers iconified or not; 13 and 15 are answered only once the embedder gave the position or screen size. |
| XTWINOPS 20 / 21 (report icon label / title) | xterm ctlseqs | yes, behind config | A known injection vector: a title set by a program, or by a file shown with `cat`, would be typed back into the shell. `[security] allow_title_report = false` by default: the reports are then empty (`OSC L ST`, `OSC l ST`), as xterm's default. Allowed, control characters are still removed. |
| XTSMGRAPHICS `CSI ? Pi ; Pa ; Pv S` | [xterm ctlseqs](https://invisible-island.net/xterm/ctlseqs/ctlseqs.html) | yes | 1024 color registers; sixel geometry is the screen's, at most 10000x10000. |
| Kitty keyboard `CSI > u`, `CSI < u`, `CSI = u`, `CSI ? u` | [kitty](https://sw.kovidgoyal.net/kitty/keyboard-protocol/) | yes | Per screen, stack of 8. |
| In-band size report `CSI 48 ; rows ; cols ; h ; w t` (mode 2048) | [in-band resize](https://gist.github.com/rockorager/e695fb2924d36b2bcf1fff4a3704bd83) | yes | On every enable (also when already on), after every resize and cell size change; pixels are the text area from the cell size (0 until set). A `Session` sends it after resizing the pty. |
| Color scheme `CSI ? 996 n` → `CSI ? 997 ; 1/2 n` (mode 2031) | [contour](https://contour-terminal.org/vt-extensions/color-palette-update-notifications/) | yes | The embedder sets the scheme (`set_color_scheme`, `termy_terminal_set_color_scheme`), else it follows the background's luminance; mode 2031 reports scheme and palette (`set_palette`) changes. |

## Modes (DECSET / DECRST / DECRQM)

| Mode | Spec | Status | Notes |
| --- | --- | --- | --- |
| 1 DECCKM, 3 DECCOLM, 5 DECSCNM, 6 DECOM, 7 DECAWM, 12, 25 DECTCEM, 40, 66 DECNKM, 69 DECLRMM | xterm ctlseqs | yes | |
| 45 reverse wraparound (XTREVWRAP), 1045 extended (XTREVWRAP2) | xterm ctlseqs, [ghostty](https://ghostty.org/docs/vt/reference) | yes | With autowrap, BS and CUB past the left margin continue at the right margin of the line above when it wrapped onto this one (a pending wrap takes one step); 1045 crosses any line and goes from the top margin to the bottom. DECSTR resets both. |
| 67 DECBKM | VT510 RM | yes | Backspace sends BS (Ctrl+Backspace DEL) instead of DEL in the legacy encoding; `InputModes::backarrow_bs`. |
| 95 DECNCSM | VT510 RM | yes | DECCOLM keeps the screen. |
| 8 DECARM, 4 DECSCLM, 38 DECTEK, 42 DECNRCM | VT510 RM, xterm ctlseqs | yes (fixed) | DECRQM answers permanently set for autorepeat (the system keyboard's) and permanently reset for smooth scrolling (termy jump-scrolls), Tektronix mode (no 4014 emulation) and national replacement sets (UTF-8 has every character). |
| 47, 1047, 1048, 1049 alternate screen | xterm ctlseqs | yes | |
| 9 X10, 1000 normal, 1002 button-event, 1003 any-event tracking | xterm ctlseqs "Mouse Tracking" | yes | X10 reports presses of buttons 1-3 only, without modifiers; normal adds releases; button-event adds motion with a button held; any-event all motion. Matches Ghostty's encoder. |
| 1001 highlight tracking, XTHIMOUSE `CSI func;startx;starty;firstrow;lastrow T` | xterm ctlseqs | yes | Presses and releases are reported as in 1000. A non-zero func starts a highlight at (startx, starty) whose end follows the mouse within rows firstrow..lastrow-1; `Terminal::mouse_highlight(ev)` takes motion and the release, which reports `CSI t CxCy` (start = end) or `CSI T` start, end, mouse (X10 bytes, UTF-8 under 1005); `mouse_highlight_range` is what to draw. Without an answer, or with func 0, the release is reported as in 1000 instead of hanging as xterm does. `CSI T` with one parameter stays SD. |
| Mouse encodings: X10 default, 1005 UTF-8, 1006 SGR, 1015 URXVT, 1016 SGR-pixels | xterm ctlseqs "Extended coordinates" | yes | X10 up to column/row 223, UTF-8 up to 2015, SGR/URXVT unbounded; only SGR and SGR-pixels name the released button (others send 3). SGR-pixels reports text-area pixels (padding excluded, may be negative) from `MouseEvent::pixel`, else the cell corner from the cell size. Setting any encoding mode replaces the others; resetting one returns to X10, as in xterm and Ghostty. |
| Wheel (buttons 4/5 = 64/65), horizontal wheel (6/7 = 66/67), extra buttons 8-11 (128-131) | xterm ctlseqs "Wheel mice", "Other buttons" | yes | Wheels report presses only. |
| Modifiers in reports | xterm ctlseqs | yes | Shift 4, Meta/Alt 8, Ctrl 16 in every encoding (not in X10 mode); motion adds 32. |
| Motion dedupe | xterm, Ghostty | yes | `MouseTracker` / `termy_encode_mouse_tracked` skip motion within the same cell (the same pixel in SGR-pixels mode). |
| 1004 focus, 2004 bracketed paste | xterm | yes | |
| 2026 synchronized output | [2026](https://gist.github.com/christianparpart/d8a62cc1ab659194337d73e399004036) | yes | Held in the engine, as Termy's previous engine did: after `CSI ? 2026 h` the program's bytes are kept unparsed (2 MiB at most) and parsed at once when the update ends (`l`, RIS), fills the buffer, or 150 ms pass without a new begin (repeated begins extend it, a second at most), so readers see the frame before or after, never half. A second parser finds the end, so splits anywhere end it in the same place. A query inside an update (DSR, DA, DECRQM, DECRQSS, XTGETTCAP, OSC `?` queries, XTWINOPS reports, ...) shows what came before it and is answered at once, and the rest is held again, so a program waiting for its answer doesn't stall. `Terminal::sync_deadline`, `commit_sync_if_due`, `flush_sync`; sessions wake on the deadline themselves (poll timeout on Unix, the control thread on Windows). |
| 1007 alternate scroll | xterm ctlseqs | yes | On by default (Ghostty, VTE); `encode_scroll` / `termy_encode_scroll` turn wheel lines into cursor keys (DECCKM-aware) on the alternate screen when the program reads no mouse reports. |
| 1036 metaSendsEscape, 1039 altSendsEscape | xterm ctlseqs | yes | 1039 on by default; with both reset Alt adds nothing to legacy keys (no 8-bit meta: UTF-8). `InputModes::alt_escape`. |
| 2027 grapheme clustering | [contour](https://github.com/contour-terminal/terminal-unicode-core) | yes | Permanently set. |
| 2031 color scheme updates | contour | yes | See `CSI ? 996 n`. |
| 2048 in-band resize | rockorager | yes | See `CSI 48 t`. |
| 7727 application escape key | mintty | yes | A lone Escape sends `ESC O [`. `InputModes::app_escape`. |
| 80 DECSDM, 8452, 1070 (sixel modes) | xterm | yes | 1070 (private color registers) is permanently set. |

## DCS

| Sequence | Spec | Status | Notes |
| --- | --- | --- | --- |
| DECRQSS `DCS $ q Pt ST` | VT510 RM | yes | SGR, DECSTBM, DECSLRM, DECSCUSR, DECSCA, DECSCL `"p`, DECSLPP `t`, DECSCPP `$\|`, DECSNLS `*\|`, DECSACE `*x`, DECSWBV ` t`, DECSMBV ` u`, DECSASD `$}`, DECSSDT `$~`. |
| XTGETTCAP `DCS + q Pt ST` | xterm ctlseqs | yes | Non-hex names are not echoed. |
| XTGETXRES `DCS + Q Pt ST` | xterm ctlseqs | yes | There are no X resources: each name is answered as unknown (`DCS 0 + R name ST`), non-hex names not echoed. |
| XTSETTCAP `DCS + p Pt ST` | xterm ctlseqs | no | It loads key definitions from a named terminfo entry; termy reads no terminfo database. XTQALLOWED reports SetTcap as disallowed. |
| Sixel `DCS P1 ; P2 ; P3 q ... ST` | [xterm ctlseqs](https://invisible-island.net/xterm/ctlseqs/ctlseqs.html) | yes | RGB and HLS registers, raster attributes, P2 transparency, xterm's cursor placement; decoded to RGBA in the image store (ARCHITECTURE.md, image). |
| DECUDK user-defined keys `DCS Pc ; Pl \| key/hex ; ... ST`, DSR `CSI ? 25 n` | VT220, xterm ctlseqs | yes, behind config | A definition is typed into the shell when the user presses the key, so a file shown with `cat` could plant a command: `[security] allow_udk = false` by default (definitions ignored, keys unchanged). Allowed: Shift+F6 .. Shift+F20 send the strings (`Terminal::encode_key`, `user_defined_key`); Pc 0 clears all first, 1 only the keys defined; Pl 0 locks until `unlock_user_defined_keys`; 1 KiB per key, 4 KiB in all; bad hex or selectors skip one key; kept across RIS like VT220 Set-Up memory. `CSI ? 25 n` answers 20 (unlocked) or 21 (locked). |
| ReGIS `DCS Pm p ... ST` | VT330/VT340 manuals, xterm | yes | `crate::regis` draws on VT340's 800 x 480 bitmap of color map indices, laid over the text area (every column and row) through the image store, redrawn in place by later strings; text and erasures don't paint over it; unset pixels are transparent. Position (absolute, relative, pixel vectors with the multiplier, saved positions B/E), Vector (lines, dots, closed B and open S figures), Curve (circle around the position or C(C) around the coordinate, arcs A±n, open and closed curves through points), Fill (polygons and circles), Text (built-in 8x8 font scaled to S0-S16 cells, M multipliers, H, D direction, I italics, alphabets 1-3 from Load), Write (I index or color spec, V/R/E/C modes, N, P patterns 0-9 or binary, M), Screen (E, I background, A addressing, M color map by index, letter, DEC HLS or RGB, S[x,y] scrolling), Load (A n "name", glyph rows in hex), Report (P position, E error, L alphabet), macrographs (@:X .. @;, @X, @., eight levels, 1 MiB expansion). Pm 1/3 reset the state. Bounds: 16 KiB per token, 4096 points per figure, 32 Mi pixel writes per string. Not done: R(I) input mode (interactive), S(H) hardcopy, S(T) delays (no sleeping), plane masks. |

## APC, SOS, PM

| Sequence | Spec | Status | Notes |
| --- | --- | --- | --- |
| Kitty graphics `ESC _ G ... ST` | [kitty](https://sw.kovidgoyal.net/kitty/graphics-protocol/) | yes | All of it: every transmission medium and format, placements, relative and virtual placements, Unicode placeholders, deletion, animation, kitty's replies. Checked against kitty's own graphics manager. |
| Other APC, SOS, PM strings | ECMA-48 | yes | Ignored. |

## OSC

| Sequence | Spec | Status | Notes |
| --- | --- | --- | --- |
| OSC 0 / 2 title | [ghostty](https://ghostty.org/docs/vt/osc/0) | yes | OSC 0 also sets the icon label. |
| OSC 1 icon name | [ghostty](https://ghostty.org/docs/vt/osc/1) | yes | Kept as `Terminal::icon_name` for the title stack and XTWINOPS 20; not drawn. |
| OSC 4 palette, `?` queries | [ghostty](https://ghostty.org/docs/vt/osc/4) | yes | Indices 256-260 are the special colors. Specs: `rgb:` (1-4 hex digits), `#` forms, kitty's `rgbi:`; an `@alpha` suffix is ignored. X11 color names are not accepted. |
| OSC 5 special colors | [ghostty](https://ghostty.org/docs/vt/osc/5) | yes | Bold, underline, blink, reverse, italic: kept in `Palette::special` (`termy_terminal_color`); renderers may use them. |
| OSC 7 working directory | [ghostty](https://ghostty.org/docs/vt/osc/7) | yes | `file://` and `kitty-shell-cwd://`. |
| OSC 8 hyperlinks | [egmontkob](https://gist.github.com/egmontkob/eb114294efbcd5adb1944c9f3cb5feda) | yes | |
| OSC 9 notification | [ghostty](https://ghostty.org/docs/vt/osc/9) | yes | |
| OSC 9;4 progress | [ghostty ConEmu](https://ghostty.org/docs/vt/osc/conemu) | yes | States 0-4 with Ghostty's value rules, values clamped to 100, RIS clears. `Terminal::progress`, `Event::Progress`, `termy_terminal_progress`. The staleness timeout (Ghostty: ~15 s) is the embedder's: the engine has no timers. |
| OSC 9;9 cwd, other OSC 9;N | ConEmu, kitty | yes | 9;9 reports the directory (quotes optional); the other ConEmu commands 9;1-12 are ignored, never shown as notifications. |
| OSC 10-19 dynamic colors, queries | [ghostty](https://ghostty.org/docs/vt/osc/1x) | yes | All ten, each further spec the next color. 17/19 are the selection colors (`Palette::selection_*`); 13-16 and 18 are kept for queries. Unset colors answer what they look like. |
| OSC 21 kitty color protocol | [kitty](https://sw.kovidgoyal.net/kitty/color-stack/) | yes | 0-255, foreground, background, selection_*, cursor, cursor_text, visual_bell: `=?` queries (one reply, `rgb:rr/gg/bb`, empty for dynamic), `=` dynamic, bare key resets; unknown keys answered as `unknown=<base64>`. `transparent_background_color1..7` are recognized but not kept (no per-color opacity). |
| DECSWT `OSC 21 ; Pt ST` | VT520 | no | OSC 21 is kitty's color protocol, which programs send today; titles come from OSC 0 / 2. |
| OSC 22 pointer shape | [kitty](https://sw.kovidgoyal.net/kitty/pointer-shapes/), [ghostty](https://ghostty.org/docs/vt/osc/22) | yes | The 30 CSS names plus common X11 cursorfont aliases; set (`=`), push (`>`), pop (`<`), query (`?` with `__current__`, `__default__`, `__grabbed__`); a 16-deep stack per screen; RIS empties both. `Terminal::pointer_shape`, `Event::PointerShape`, `termy_terminal_pointer_shape`. |
| OSC 60 / 61 / 62 (XTQALLOWED, XTQDISALLOWED, XTQALLOWABLE) | xterm ctlseqs | yes | xterm's feature names as termy behaves: allowFontOps follows `[security] allow_font_change`; allowPasteControls is off; allowWindowOps lists GetIconTitle/GetWinTitle as disallowed unless `allow_title_report`, and SetXprop always; SetTcap is disallowed. |
| OSC 52 clipboard | [ghostty](https://ghostty.org/docs/vt/osc/52) | yes | Reads arrive as events; answering is the embedder's choice. |
| OSC 66 text sizing | [kitty](https://sw.kovidgoyal.net/kitty/text-sizing-protocol/) | planned | |
| OSC 99 desktop notifications | [kitty](https://sw.kovidgoyal.net/kitty/desktop-notifications/) | yes | Chunks by id (`d=0`, 8 assembling at once, title/body 8 KiB each), base64 (`e=1`), app name, types, icon names and cache key, buttons, urgency, occasion, expiry, sound, actions (`a=report,-focus`), close reports, `p=close`, `p=alive` (the embedder answers), `p=?` answered. Ids are reduced to the allowed characters before any reply; text with control characters is refused. Icon data (`p=icon`) is accepted but not kept. `Event::DesktopNotification`, `Terminal::notification_activated/_closed`, `answer_notifications_alive`. |
| OSC 104, 105, 110-119 resets | [ghostty](https://ghostty.org/docs/vt/osc/104) | yes | Back to the palette the embedder set. |
| OSC 133 shell integration | [FinalTerm](https://gitlab.freedesktop.org/Per_Bothner/specifications/blob/master/proposals/semantic-prompts.md), [kitty](https://sw.kovidgoyal.net/kitty/shell-integration/), [Ghostty](https://github.com/ghostty-org/ghostty/blob/main/src/terminal/osc/parsers/semantic_prompt.zig) | yes | L (fresh line), A and N (fresh line, then prompt), P, B, I (input to the end of the line), C, D with a status and options. `k=i/r/c/s`: secondary prompts get their own mark and prompt jumps skip them. kitty's `redraw=0/1` and Ghostty's `redraw=last`: on resize the prompt the shell redraws is blanked first, so it neither rewraps nor duplicates. `click_events=1/2` (SGR press, absolute or prompt-relative) and `cl=line/m/v/w` (arrow keys, wide characters one press, fish's empty indents skipped; `m/v/w` cross lines with left/right), `special_key=1`; through `Terminal::click_prompt`. kitty's `cmdline=` (%q) and `cmdline_url=` decoded into `Terminal::command_line`. `aid=` and `err=` are accepted and not used (no nested command tracking). Termy's scripts send `cl=line`, and bash `redraw=last` and zsh `cmdline`. ffi: line marks, prompt jumps, last command, at-prompt, click, command line. |
| OSC 777 notify | urxvt | yes | |
| OSC 1337 iTerm2 | [iTerm2](https://iterm2.com/documentation-escape-codes.html) | yes | SetMark (a bookmark prompt jumps stop at), ClearScrollback, CurrentDir (`Event::Cwd`), RemoteHost (`Event::RemoteHost`), SetUserVar (64 variables, names `[A-Za-z0-9_.-]`, values 4 KiB without control characters; `Terminal::user_var`, `Event::UserVar`), ReportVariable (only the program's own `user.*` variables, base64; anything else gets an empty answer), ReportCellSize (once the cell size is known; scale 1.0), CursorShape, RequestAttention (`Event::Attention`: once, continuous, stop; fireworks = once), StealFocus (`Event::WindowOp(Raise)`, never performed by the engine), SetBadgeFormat (`Terminal::badge`, `Event::Badge`), Copy (through the OSC 52 write policy), Notification (title, subtitle and message; `image` paths are not read), SetColors (fg, bg, bold, underline, selbg, selfg, curbg, curfg, the 16 ANSI names; `rgb`, `rrggbb`, color spaces taken as sRGB, `i:N` resolved once). File, MultipartFile/FilePart/FileEnd: inline PNG, JPEG and animated GIF images in iTerm2's sizes (cells, px, %, auto, preserveAspectRatio, doNotMoveCursor), decoded by the engine; without inline=1 a download (`Event::FileDownload`, never saved by the engine). Not supported: SetProfile/SetProfileProperty, AddAnnotation, HighlightCursorLine, Touch Bar key labels, SetBackgroundImageFile (reads host files), SetWindowFrame/ReportWindowFrame/ReportScreenFrames, RequestUpload (file transfer), OpenURL, Custom, ClearCapturedOutput, Block/Button, Capabilities, UnicodeVersion (fixed width tables): iTerm2's own UI, or reaching files and the network. |
| OSC 3008 context signalling | [UAPI](https://uapi-group.org/specifications/specs/osc_context/) | planned | Parsed and ignored. |
| OSC 5522 kitty clipboard | [kitty](https://sw.kovidgoyal.net/kitty/clipboard/) | yes | Writes of any MIME types in chunks (64 MiB, 64 types), `walias`, `loc=primary`, `id` (sanitized to `[a-zA-Z0-9-_+.]` and echoed), `pw`/`name` credentials; strict padded base64 (EINVAL otherwise), EFBIG, EPERM under OSC 52's write policy, a new write silently replacing an unfinished one. `Event::ClipboardWrite` + `Terminal::take_clipboard_write`. Reads: listing types needs no permission; data follows OSC 52's read policy (`ask` flag), a newer read answers the older with EBUSY; `answer_clipboard_types/data` send OK, 4096-byte DATA chunks, DONE; `refuse_clipboard_mime_read` sends EPERM/ENOSYS/EBUSY/EIO. |
| DEC mode 5522 paste events | [paste events](https://rockorager.dev/misc/bracketed-paste-mime/) | yes | With the mode on, `Terminal::paste_event(location, types)` sends the type listing with a single-use 128-bit password (OS-seeded, 30 s, bound to the location; a password needs its name) instead of the text; it vouches for one read without a prompt. `InputModes::paste_events`, `encode_paste_event` (input). DECRQM 5522 answers set/reset. |
| OSC 7501 program status | [Program Status Protocol](https://www.superlogical.com/rex/docs/build/program-status) | yes | Revision 0.4 in full: records by id (256, least recently updated evicted), subtree clear, app inheritance, base64 title/msg without control characters, every limit (whole report discarded), working/blocked dropped at OSC 133;A and program exit, RIS clears, `?` feature detection. `Terminal::program_status`, `Event::ProgramStatus`, `termy_terminal_status_*`. OSC 9;4 is kept separate (no mapping). |
| OSC 30001 / 30101 kitty color push/pop | [kitty](https://sw.kovidgoyal.net/kitty/color-stack/) | yes | Same stack as XTPUSHCOLORS. |
| OSC 50 font | xterm ctlseqs | yes, behind config | `[security] allow_font_change = true` by default. `xft:Family:size=N`, `Family-N`, `Family`, `#+n` / `#-n` size steps, `#0` reset, `#n Family` become `Event::FontChange(FontRequest)`; X11 core (XLFD) names are ignored. `OSC 50 ; ?` answers `Family:size=N` from `Terminal::set_font`, control characters removed. |
| OSC 46 log file, DEC mode 46 (XTLOGGING) | xterm ctlseqs | yes, behind config | Writing to any path a program names: `[security] allow_log_file = false` by default (then ignored, DECRQM 46 permanently reset). Allowed: `Event::LogFile(path)` and `Event::Logging(on)`; the embedder writes the log. |
| OSC 6 / 106 color modes, iTerm2 OSC 6 tab color | xterm, iTerm2 | planned | |
| OSC 176 app id (foot) | [foot](https://codeberg.org/dnkl/foot/src/branch/master/doc/foot-ctlseqs.7.scd) | yes | `Event::AppId` (empty: the default), 256 bytes, no control characters; the embedder sets the Wayland app_id or X11 class where the platform allows. |
| OSC 21337 iTerm2 session status | [iTerm2](https://iterm2.com/documentation-escape-codes.html) | yes | Kept as the root OSC 7501 record (state idle): `status` is its title, `detail` its message, `indicator` and `status-color` its colors (`StatusRecord::indicator`, `title_color`). Omitted fields stay, empty ones clear, `\;` and `\\` escapes, a bad color or text drops the report. `expires-on=progress-end` with `then-*` fields takes effect when the OSC 9;4 bar stops (iTerm2's 3 s delay is the embedder's). Once a program sends OSC 7501, 21337 is ignored until RIS: 7501 wins. |
| OSC 9999 | Orca | no | Superseded by OSC 7501. |
