# Terminal snapshots

A checkpoint saves a `Terminal` between any two calls to `feed`, even between bytes of a UTF-8 character, a control sequence or a graphics transfer. It is not a recording. Taking one reads the terminal without changing it, packing or unpacking its history in place, or draining any queue. Nothing runs on ordinary input to support snapshots.

```rust
let bytes = terminal.snapshot()?;
let mut copy = termy_engine::Terminal::from_snapshot(&bytes)?;
copy.feed(next_bytes);
```

`from_snapshot` uses the default `TerminalOptions` permissions and budgets. For an embedder, first create a terminal with the desired policy and call `terminal.restore(&bytes)?`. Restore validates a separate terminal before replacing the old one; on any error the old terminal, queues and borrows are untouched. Neither operation opens files, starts a shell, dispatches terminal input or generates host events.

## What resumes

With the same permissions, limits and timing inputs, continuing with the same bytes resumes the same screen and protocol state:

- Both grids, the active screen, absolute line numbers, history limit, scroll position, selection, wrapping, hidden cells of double-size lines, BiDi modes, shell marks, prompt state and exit codes. Packed history is streamed a row at a time without populating the decoded-row cache. The decoder rebuilds cold rows through the normal packer.
- Current and saved cursors and pens, pending wrap, margins, charsets, tab stops, modes and their saved values, per-screen keyboard and pointer stacks, palette and reset colors, SGR and color stacks, styles, links, graphemes and the last open cluster.
- Window and cell geometry, titles and their stack, cwd, status, progress, notifications being assembled, user variables, badge, tab color, contexts, locator and highlight tracking.
- Incomplete UTF-8, CSI, OSC, DCS and APC, including parameter subgroups, streamed sixel and ReGIS state, direct kitty uploads, iTerm2 multipart data and synchronized output. An open synchronized update gets a new bounded timeout on restore; no wall clock or `Instant` is serialized.
- Both screens' images, RGBA frames, animation state, placement ancestry, virtual placements, client ids, draw order and eviction order. Animation times are the host's `animate_images(now_ms)` values; keep the same time base when continuing playback.

## Host responsibilities

Treat the bytes like private terminal output. They can contain sensitive text, links, images, partial clipboard data and unfinished control strings. The checksum detects corruption, **not authenticity**. Use a trusted source, authenticate stored or transferred snapshots, and do not log their contents. After restore, feeding bytes or committing a held update can finish a request just like live input.

- Drain replies and events before taking a snapshot. They are not saved, nor are pending user approvals, completed clipboard requests, clipboard credentials or one-use paste authorization. The parser stores a string only while it is open. On success the old terminal's queues are discarded.
- The receiving host supplies security and clipboard policy, opt-in ReGIS reports, word separators and link/image budgets. A snapshot cannot grant access, enable logging against policy or install user-defined keys when forbidden. Unfinished clipboard writes are discarded if the host denies writes. An over-budget restore fails rather than silently evicting data.
- There is no PTY, process, session, callback, filesystem handle, renderer resource, app layout or persistent storage in the format. Render damage starts full. Discard cached rows, ids, styles and image textures, even if a numeric id or generation happens to match the old one.

## C

Compare `termy_snapshot_version()` to `TERMY_SNAPSHOT_VERSION` (independent of `TERMY_ABI_VERSION`). The caller owns the bytes, which may include zeroes. With a session, make both save calls in one `termy_session_with_terminal` callback. Restore only into a standalone `termy_terminal_t` from a terminal constructor.

```c
size_t n;
if (termy_terminal_snapshot(src, NULL, 0, &n) != TERMY_ERR_BUFFER_TOO_SMALL)
    return false;
uint8_t *bytes = malloc(n);
if (!bytes) return false;
bool ok = termy_terminal_snapshot(src, bytes, n, &n) == TERMY_OK &&
          termy_terminal_restore(dst, bytes, n) == TERMY_OK;
free(bytes);
return ok;
```

Short buffers get the required length and no partial writes. No pointer is retained. `TERMY_ERR_INVALID` covers malformed data, unsupported versions and exceeded limits; `termy_last_error_message()` gives the reason without payload data.

## Version 1

Only version 1 is accepted. The old engine's `TRMYSNAP` format is not compatible. The header is `TERMYBIN` (8 bytes), version (`u32`), total length including the header (`u32`) and FNV-1a 64 of the body (`u64`). Integers and float bits are little-endian. Counts and string lengths are `u32`; tags, booleans and option discriminants are bytes. Strings are UTF-8. Rows store metadata and the initialized prefix as either one byte per unstyled ASCII cell or eight bytes per packed cell. No pointers, native enum layouts, allocation capacities or padding are copied. Change the version before changing field order or meaning.

Limits: 512 MiB wire size, 768 MiB cumulative decode allocation budget (not an RSS guarantee), 4,096 columns or rows, 1,048,576 history lines and 64 Mi cells per grid, 1,048,576 entries per side table (262,144 styles), 16 MiB per UTF-8 string. Protocol limits include 4 MiB OSC/APC strings, 2 MiB held output, 10,000 pixels per image side, 4,096 frames per image and 10,000 placements per screen. Counts, row lengths, references and frame dimensions are checked; the whole buffer must be consumed. The source, destination and temporary decoded state may coexist, so budget for all three.

```sh
cargo test -p termy-engine -p termy-ffi --test snapshot
cargo test -p termy-engine --lib snapshot
cargo test -p termy-ffi --test c_abi --test header
cargo test --release -p termy-engine --test snapshot cost -- --ignored --nocapture
```
