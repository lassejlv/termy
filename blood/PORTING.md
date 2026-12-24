# Porting Termy from Rust to Blood

The rules every file under `blood/` follows, for Blood 0.0.19. ARCHITECTURE.md stays the contract for how Termy behaves; the Rust sources are the reference and stay unchanged.

Every `blood` block here is compiled and tested by `blood/tools/check.sh`, so copy from it. Real code to copy from: `engine/cell.blood`, `style.blood`, `intern.blood`, `width/` (values, tables, tests), `examples/session` (pty, threads, socket), `examples/cabi` (C library).

```sh
blood/tools/setup.sh && export PATH="$HOME/.blood/bin:$PATH"   # once per machine
blood/app/setup.sh                                            # as well, to open the app: a display and its libraries
blood/tools/check.sh                                          # everything, before a push
cd blood && blood check && blood test engine/grid             # while working
```

Contents: [layout](#layout) · [names](#names) · [quick table](#quick-table) · [types and methods](#types-and-methods) · [results](#result-option-and-panics) · [arithmetic](#arithmetic) · [traits](#generics-over-a-trait) · [views](#views-rows-and-mutation) · [tables and files](#const-tables-and-embedded-files) · [closures](#closures-and-stored-callbacks) · [services](#services-time-and-randomness) · [threads](#threads-and-locks) · [platform code](#platform-code-and-ffi) · [C ABI](#c-abi) · [tests](#tests) · [benches](#benches-and-speed) · [compiler traps](#compiler-traps-met-so-far) · [what the probes showed](#what-the-probes-showed)

## Layout

| Rust | Blood |
|---|---|
| `crates/engine/src/grid/row.rs` | `blood/engine/grid/row.blood` |
| `crates/engine/src/grid/mod.rs` | `blood/engine/grid/mod.blood` |
| `mod tests { .. }` in a file | `test` blocks at the end of the same file |
| `src/parser/tests.rs` | `blood/engine/parser/parser_tests.blood` |
| `tests/print.rs` | `blood/engine/tests/print_tests.blood` |
| `tests/common/mod.rs` | `blood/engine/tests/common/mod_tests.blood` |
| `benches/throughput.rs` | `blood/engine/benches/throughput.blood` |
| `tools/gen_width.py` | the same script with `--blood` |
| `*_sys.rs`, `unsafe extern` | an `extern service` in the `.blood` file, C in a `.c` file beside it |

- Three packages, `engine`, `ffi` and `server`, plus `app/` (owned by the desktop threads). `ffi` and `server` depend on `engine`. A new package goes into `workspace.blood`.
- Only a file named `*_tests.blood` stays out of builds, helpers included.
- **One namespace per top-level Rust module**: every file in `engine/terminal/` says `namespace engine.terminal`. A nested module that Rust code calls by its path keeps it: `config/toml.rs` is `namespace engine.config.toml`. `lib.rs` is `namespace engine`.
- `impl Terminal` in a file of another module (`selection.rs`, `snapshot.rs`): a file may change namespace halfway. Write `namespace engine.terminal` before those functions.
- Files that share a namespace see each other's functions, `priv` ones too, and cannot declare the same name twice. When two private helpers clash, prefix the later one with its file: `cold_len`.

## Names

There are no imports, aliases or re-exports. From outside its namespace a thing has one name, its full path: `engine.cell.Cell`, whatever `lib.rs` re-exports.

Keep Rust's names: types, functions, fields, constants, test names (`fn round_trip` becomes `test "round trip"`). A tuple struct's `.0` becomes a named field: `bits` for flag words, `id` for ids. `pub(crate)` and `pub(super)` become `pub`; private becomes `priv`, except a private **method** called from another file, which must be `pub` (a `priv fn T.f` is visible only in its own file). Do not put `priv` on fields: another namespace could not build the struct.

## Quick table

| Rust | Blood |
|---|---|
| `usize`, `u64` | `u64`; indexing takes `u64` only |
| `char`, `char::from_u32(c)` | `u32`, `engine.text.is_scalar(c)` |
| `c.to_lowercase()`, `to_uppercase()` when one code point, `is_uppercase()` | `engine.text.lower(c)`, `upper(c)` (an `Option`), `is_uppercase(c)` |
| `c.is_alphanumeric()`, `is_alphabetic()`, `is_whitespace()` | `std.text.is_alphanumeric(std.text.Char(c))` and so on: Unicode 18, where Rust 1.99 has 17 |
| `&[T]`, `&mut [T]`, `&str` | `[T]`, `mut x: [T]`, `view str` (a `str` parameter also borrows) |
| `String`, `Vec<T>`, `Box<[T]>` | `str`, `Vec<T>`, `Vec<T>` |
| `Option<&T>` | `Option<view T>` |
| `VecDeque`, `HashMap`, `HashSet`, `BTreeMap` | `std.VecDeque`, `Map`, `Set`, `std.BTreeMap` |
| `HashMap` keyed by program output | `std.SecureMap.with_key(key)`, [randomness](#services-time-and-randomness) |
| `Box<Self>` in a recursive enum | `Box<T>`, read with `.view()` |
| `Arc<T>` that is only shared data | the value itself, or `std.sync.Shared<T>` |
| `x as u8`, `x as u32` | `x.to_u8()`, `x.to_u32()`: keeps the low bits, like `as` |
| `!x`, `x.min(y)`, `x.clamp(a, b)` | `~x`, `std.num.min(x, y)`, `std.num.clamp(x, a, b)` |
| `x.div_ceil(8)`, `x.is_multiple_of(8)` | `(x + 7) / 8`, `x % 8 == 0` |
| `mem::take(&mut x)`, `mem::replace` | `std.mem.take(mut x)`, `std.mem.replace(mut x, move y)` |
| `v.extend_from_slice(b)` on bytes | `v.push_bytes(b)` |
| `v.last()`, `v.first()` | `v.get_view(v.len() - 1)` after a length check, `v.get_view(0)` |
| `v.pop()` | `v.try_pop()` |
| `b'a'`, `b'a'..=b'z' => ..` | `'a'` in a `u8` slot, `if b >= 'a' && b <= 'z'` (no range patterns) |
| `matches!(x, A \| B)` | `x is .A \| .B` |
| `'outer: for .. continue 'outer` | the inner loop in its own function (no labels) |
| `format!("{x} {:04x}", y)` | `"$x"`, then `s.push_hex_u64(y, 4)` |
| `if let Some(x) = self.f.as_mut()` | a pattern never binds in place: `let .Some(x) = std.mem.take(mut s.f) else { .. }`, change `x`, `s.f = .Some(move x)` |
| `Default::default()` | field defaults and `T {}`, or `std.Default.default()` |
| `impl Drop` | `close(move x)`, see [threads](#threads-and-locks) |
| `#[inline]`, `#[cold]` | `@inline`, `@cold` |
| `debug_assert!` | `assert` |

## Types and methods

```blood
@derive(Copy, Eq, Hash, Show, Default)
pub struct Flags { bits: u16 }

pub const Flags.BOLD: Flags = Flags { bits: 1 }
pub const Flags.FAINT: Flags = Flags { bits: 1 << 1 }

@inline
pub fn Flags.contains(f: Flags, other: Flags) -> bool { f.bits & other.bits == other.bits }

/// `&mut self`. The call is `f.set(..)`, without `mut`.
pub fn Flags.set(mut f: Flags, other: Flags, on: bool) {
    if on { f.bits |= other.bits } else { f.bits &= ~other.bits }
}

@derive(Copy, Eq, Show, Default)
pub enum Color {
    @std.Default(default) Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

pub struct Options { cols: u16 = 80, rows: u16 = 24, title: str = "" }

test "values" {
    let f = Flags { bits: 0 }
    f.set(Flags.BOLD, true)
    assert f.contains(Flags.BOLD) && !f.contains(Flags.FAINT)
    let c: Color = .Rgb(1, 2, 3)
    assert c is .Rgb(r, _, _) && r == 1
    let o = Options { cols: 100, ..Options {} }
    assert o.cols == 100 && o.rows == 24
}
```

- Derive `Copy` on what is `Copy` in Rust. Everything else moves, and `.clone()` is built in for all of it (never derive it).
- An enum used as a number derives `std.arena.Ordinal`: `std.arena.Ordinal.index(x)` and `.of(n)`.
- `const fn` is an ordinary function called from a `const`.

## Result, Option and panics

`Result<T, E>` becomes `-> T fails { E }`. `?`, `.ok()?` and `unwrap_or` keep their meaning; `Option` stays `Option`.

```blood
@derive(Copy, Eq, Show)
pub enum Bad { Empty, Digit { at: u64 } }

pub fn number(s: [u8]) -> u32 fails { Bad } {
    if s.is_empty() { fail .Empty }
    let n: u32 = 0
    for i in 0..s.len() {
        if s[i] < '0' || s[i] > '9' { fail .Digit { at: i } }
        n = n * 10 + (s[i] - '0').to_u32()
    }
    n
}

pub fn pair(a: [u8], b: [u8]) -> (u32, u32) fails { Bad } { (number(a)?, number(b)?) }

pub fn first_even(xs: [u32]) -> Option<u32> {
    for x in xs { if x % 2 == 0 { return .Some(x) } }
    .None
}

test "failures" {
    assert pair(b"12", b"7")? == (12, 7)
    assert (try number(b"")) == .Err(.Empty)
    assert (number(b"1x") ?? 9) == 9
    let n = number(b"1x") catch {
        Bad.Digit { at } => at.to_u32() + 100,
        Bad.Empty => 0,
    }
    assert n == 101
    let .Some(even) = first_even([1, 4]) else { return }
    assert even == 4
}
```

- Mapping one error to another: `f() catch { std.Malformed { .. } => fail .Invalid }`. `_ => ?` passes the rest on.
- `io::Error` is `std.os.Errno` for system calls and `std.sys.IoError` for files and sockets.
- `panic!`, `unwrap()`, `expect()`, `v[i]` out of range and overflow are traps: they end the program. Use `assert` for an invariant, a failure for anything input can cause.

## Arithmetic

`+ - * <<` and unary `-` trap on overflow **in release builds too**, where Rust's release build wraps. Port every `wrapping_*`, `saturating_*` and `checked_*` as written, and look twice at `u64` subtraction.

```blood
@overflow(wrap)
pub fn fnv(d: [u8]) -> u32 {
    let h: u32 = 0x811c_9dc5
    for b in d { h = (h ^ b.to_u32()) * 0x0100_0193 }
    h
}

test "overflow" {
    let x: u8 = 250
    assert x.wrapping_add(10) == 4 && x.saturating_add(10) == 255 && (x.checked_add(10) ?? 0) == 0
    assert fnv(b"a") == 0xe40c_292c
    let n: i64 = -1
    assert n.to_u64() == std.u64.MAX
    let shift: u32 = 3
    assert 1u64 << shift == 8
}
```

A lone number needs a type: `let n: u64 = 0`. A narrower unsigned shift count widens by itself; other operands never do, and `1 << n` takes the type of `n` unless the `1` has one. Precedence differs from Rust's: comparisons bind looser than `& ^ |`, so `a & b == c` is `(a & b) == c`.

## Generics over a trait

Traits have default methods, generics are compiled per type, and a trait method is always called by its trait: `Perform.print(mut p, c)`.

```blood
pub trait Perform {
    fn print(mut p: Self, c: u32)
    fn print_ascii(mut p: Self, bytes: [u8]) { for b in bytes { Perform.print(mut p, b.to_u32()) } }
    fn execute(mut p: Self, byte: u8)
    fn unhook(mut p: Self) {}
}

pub struct Parser { state: u8 }

impl std.Default for Parser { fn default() -> Self { Parser { state: 0 } } }

pub fn Parser.advance<P: Perform>(mut parser: Parser, mut performer: P, bytes: [u8]) {
    let at: u64 = 0
    while at < bytes.len() {
        let from = at
        while at < bytes.len() && bytes[at] >= 0x20 { at += 1 }
        if at > from { Perform.print_ascii(mut performer, bytes[from..at]) }
        else { Perform.execute(mut performer, bytes[at]); at += 1 }
    }
}

struct Terminal { parser: Parser, printed: u64 = 0, controls: u64 = 0 }

impl Perform for Terminal {
    fn print(mut p: Self, c: u32) { p.printed += 1 }
    fn execute(mut p: Self, byte: u8) { p.controls += 1 }
}

/// The parser is a field of its own performer: take it out for the call.
pub fn Terminal.feed(mut t: Terminal, bytes: [u8]) {
    let parser = std.mem.take(mut t.parser)
    parser.advance(mut t, bytes)
    t.parser = move parser
}

test "a terminal performs its own parser" {
    let t = Terminal { parser: Parser { state: 0 } }
    t.feed(b"warm up\n")
    let before = std.perf.heap_allocs()
    t.feed(b"ab\ncd")
    assert t.printed == 11 && t.controls == 2 && std.perf.heap_allocs() == before
}
```

- A dot call sees the methods of **every trait in the workspace**: a trait method named `hash` made `name.hash()` ambiguous in another package. Give trait methods names of their own.
- An impl cannot take a parameter that appears only in the trait (`impl<K: X> Hashing<K> for Fx` is refused as `unbound_impl_param`). Put the trait on the key instead: `engine.intern.Key`.
- `checkpoint!` and `checkpoint_enum!` become `impl engine.snapshot.Wire for T` beside the type, fields in the Rust order: see `engine/style.blood`. An array has no length on the wire: `engine.snapshot.write_items` and `read_items`.
- `Box<dyn Trait>` has no counterpart. Use a generic, or an enum of the cases.

## Views, rows and mutation

A parameter borrows by default. A function may return a view or a struct that holds one; the checker works out where it came from, without lifetimes.

```blood
pub struct Grid { cells: Vec<u64>, wrapped: Vec<bool>, cols: u64 }

/// `RowView<'a>`
pub struct RowView { cells: [u64], wrapped: bool }

pub fn Grid.row(g: Grid, y: u64) -> RowView {
    RowView { cells: g.cells.view_of()[y * g.cols..(y + 1) * g.cols], wrapped: g.wrapped[y] }
}

/// `&mut [Cell]`: also written `[u64]`; it is writable because `g` is.
pub fn Grid.row_mut(mut g: Grid, y: u64) -> [u64] {
    let cols = g.cols
    g.cells.slice_mut(y * cols, (y + 1) * cols)
}

pub fn RowView.len(r: RowView) -> u64 {
    let n = r.cells.len()
    while n > 0 && r.cells[n - 1] == 0 { n -= 1 }
    n
}

pub fn fill(mut dst: [u64], x: u64) { for i in 0..dst.len() { dst[i] = x } }

test "rows" {
    let g = Grid { cells: [1, 2, 0, 4, 0, 0], wrapped: [true, false], cols: 3 }
    assert g.row(0).len() == 2 && g.row(0).wrapped
    let row = g.row_mut(1)
    row[2] = 9
    assert g.row(1).len() == 3
    let dst = g.row_mut(0)
    fill(mut dst, 7)
    assert g.cells == [7, 7, 7, 4, 0, 9]
}
```

- A `mut` argument must be a place: bind `let dst = v.slice_mut(a, b)` first, then pass `mut dst`.
- A `mut x: [T]` parameter cannot be cut into a smaller writable slice (`split_at_mut` is missing). Pass the whole slice and offsets, or cut it from the `Vec`.
- `let x = v[i]` of a `Copy` element is a copy: write through the place, `v[i].done = true`.
- `v.get(i)`, `m.get(k)` and `v.filter(..)` clone. Use `v[i]`, `get_view` and loops on hot paths.
- **A struct may hold several writable views**: `engine.grid.RowMut { cells: [Cell], meta: [RowMeta] }` is Rust's `RowMut<'a>`, with a slice of one element for `&mut RowMeta`. Writes through it reach the `Vec`s. Bind it first: `let row = grid.row_mut(y)`, then `row.erase(..)`; a call result cannot be the `mut` receiver.
- **Nothing can be filled through a shared borrow**: no `OnceLock`, `OnceCell` or `RefCell` outside `std` (`std.sync.Atomic<T>` and `std.cell.Cell<T>` hold small `Copy` values only). `Grid.line` decodes a packed row into a `Vec` its `RowView` owns, so keep the row in a local while you use `row.cells()`.
- `std.VecDeque` cannot change an item in place or insert in the middle. `engine.grid.Ring<T>` can.
- An iterator is a struct with `next(mut it) -> Option<T>`, used as `while it.next() is .Some(x) { .. }`. `impl std.Iter` is refused when the items borrow.
- A **local that holds a view** cannot be the `mut` argument of a function whose result could hold a view as well (a generic `T`, or a struct with owned fields). Let a cursor that must be `mut` own its bytes, as `engine.snapshot.Reader` does, or return a number or a `str`.
- `.iter().enumerate()` and chains become index loops, or a comprehension: `[f(x) for x in xs if x.ok]`.

## Const tables and embedded files

```blood
const STAGE: [u8; 4] = [0, 1, 1, 2]

/// Computed at compile time, like `const fn expand`. The 64 KiB table in `width` is built this way.
const WIDE: [u8; 256] = expand()

priv fn expand() -> [u8; 256] {
    let t: [u8; 256] = [0; 256]
    for i in 0..t.len() { t[i] = STAGE[i & 3] }
    t
}

test "tables" { assert WIDE[7] == 2 }
```

- Generated tables: `python3 crates/engine/tools/gen_width.py UCD --blood > blood/engine/width/tables.blood`; `gen_bidi.py` takes `--blood` too, and `engine/bidi/tables.blood` is already there.
- `include_str!` in the library: add the file to `blood/tools/embed.py` and run it. The shell integration scripts (`engine.shell_integration.ZSHENV`, `ZSH`, `BASH`, `FISH`) and the themes (`engine.config.THEMES_TERMY`, `THEMES_COLLECTION`) are done.
- `include_str!` and `include_bytes!` in tests: `engine.tests.common.fixture("tests/data/images/iterm.png")?` and `fixture_text(..)?` read the Rust crate's file, under `provide { std.sys.Host }`.
- There is no `static`: no mutable globals, `OnceLock`, `LazyLock` or `thread_local!`. Keep the value in the struct that uses it, or in C when it must be per thread ([C ABI](#c-abi)).

## Closures and stored callbacks

A closure is written where it is passed. It may change its surroundings, but it cannot be kept in a local or a field.

```blood
pub struct Cells { cells: Vec<u64> }

/// `impl FnMut(&Cell)` and `impl FnMut(&mut Cell)`
pub fn Cells.for_each(c: Cells, f: (u64) -> ()) { for x in c.cells { f(x) } }
pub fn Cells.map(mut c: Cells, f: (mut u64) -> ()) { for i in 0..c.cells.len() { f(mut c.cells[i]) } }

/// A plain function in a field, `fn(u64) -> u64` in Rust as well.
pub struct Step { name: str, run: fn(u64) -> u64 }
priv fn double(x: u64) -> u64 { x * 2 }

/// `Box<dyn Fn(Update<'_>)>` that only changes memory: a function pointer and a handle.
@derive(Copy)
pub enum Update { Output([u8]), Flush }
pub struct Observer { f: fn(u64, Update) -> (), data: u64 }
pub fn Observer.see(o: Observer, u: Update) { let f = o.f; f(o.data, u) }
priv fn count(data: u64, u: Update) {
    match u { .Output(bytes) => add(data, bytes.len()), .Flush => add(data, 100) }
}
priv fn add(data: u64, by: u64) { std.hot.with_box_mut<u64, ()>(data) { mut n => n += by } }

test "closures" {
    let c = Cells { cells: [1, 2, 3] }
    c.map { mut x => x += 1 }
    let sum: u64 = 0
    c.for_each { x => sum += x }
    assert sum == 9
    let s = Step { name: "double", run: double }
    let run = s.run
    assert run(4) == 8
    let seen = std.hot.box_new_shared<u64>(0)
    let o = Observer { f: count, data: seen }
    o.see(.Output(b"abc"))
    o.see(.Flush)
    assert std.hot.box_into_inner<u64>(seen) == 103
}
```

- A closure cannot be called inside another closure: move the inner call into a named function.
- In an `if`, `while` or `for` header a closure goes in parentheses.
- **`Box<dyn Fn()>` kept in a struct** (`Session`'s wake and output tap, the config watch, `desktop.rs`'s wake) is `engine.callback.Callback`: a C function pointer and a `u64`. The body is a `@c_fn`; what the Rust closure captured goes into a `std.hot` box whose handle is the `u64`. `cb.fire()` needs `engine.callback.Sys`. A C caller's `void (*)(void *)` and its `userdata` fit the same struct. Worked example: `engine/thread_tests.blood`.
- When the callback does no I/O and stays on one thread, a plain function pointer and a handle are enough, as `Observer` above. Its type cannot say `needs`, and the pointer is neither `Portable` nor `Shareable`: a callback that runs on another thread (`engine.session.Observer`, `OutputTap`) is a C function pointer and a `u64`, and an enum argument travels as its parts (`engine.session.Update.from_parts`).

## Services, time and randomness

A function that touches the system says so: `needs { std.os.Libc }` after the result, and so does everything that calls it. Only a root may `provide` a system layer: `main`, a `test`, an `@export` and a `@c_fn`. So a thread body and a callback provide their own.

- The engine core (parser, grid, terminal, image, search, config parsing) must not need anything. Only `pty`, `session`, `config/file`, `config/watch` and `shell_integration` do.
- `Instant` is `engine.time.Instant`: `Instant.now()` needs no service. A `Duration` is a `u64` of nanoseconds.
- `RandomState` has no counterpart without a service. Tables keyed by program output take a `std.crypto.SipKey` from their owner: `Interner.new(reserved, capacity, sip)`, `SecureMap.with_key(sip)`, `snapshot.Reader.new(.., sip)`. The terminal keeps the key in its options; `Session` and `ffi` draw it with `std.crypto.SipKey.random()?`, tests pass `engine.intern.fixed_key()`.
- The terminal reads one thing: images a program names by file or shared memory (kitty's `t=f`, `t=t`, `t=s`). `Graphics.kitty` leaves the read as a pending `engine.image.Decode`, parsing stops at that byte, and `Terminal.read_image_files(mut t)` or `feed_part` with `Decode.prepare` (both under `engine.image.file.Sys`) goes on from there. Call it after `feed`, `flush_sync` and `commit_sync_if_due` in every host.
- Environment, files, clock: `std.sys.Env`, `std.sys.Fs`, `std.sys.Clock`, all in `std.sys.Host`.
- `std.sys.Fs` is not `std::fs`: `stat` and `exists` look at a symlink itself (`engine.config.exists` and `follow` go through it), and `write` creates files only their owner can read (`open_mode_os(path, .Truncate, 0o666)` for the usual mode).
- An `io::Error` in a message: `engine.config.io_text(e)` gives Rust's text, `No such file or directory (os error 2)`.
- `s.trim()` and `split_whitespace` know ASCII spaces only; `engine.config.trim` is `str::trim`.

- **Image files.** `Terminal.feed` needs no service, so it cannot read the file a kitty command names (t=f, t=t, t=s). It stops there and keeps the output behind it: `t.wants_image_files()` is true, and `t.read_image_files()`, under `engine.image.file.Sys`, reads and goes on. Whoever calls `feed`, `commit_sync_if_due` or `flush_sync` calls it next, before taking a snapshot.

## Threads and locks

`fork` lives inside a `scope`, so a thread that outlives its caller starts with `engine.thread.spawn(entry, move state)`. `entry` is the address of a `@c_fn(u64)`, taken with `@c_symbol`; the state arrives as a `std.hot` handle. The whole pattern, with a pty, a `poll` without a timer and one wake per look: `examples/session/io.blood`.

| Rust | Blood |
|---|---|
| `Arc<T>` | `std.sync.Shared<T>`: `.share()`, `.with { x => .. }`, and a release for every handle |
| `Mutex<T>` | `std.sync.Mutex<T>`: `m.with { mut x => .. }` |
| `Arc<Mutex<T>>` | `Shared.new_mutex(x)`, `Shared.with_mutex(s) { mut x => .. }`, `Shared.release_mutex(move s)` |
| `AtomicBool`, `AtomicU64` | `std.sync.Atomic<bool>`, `Atomic<u64>` with `.AcqRel` and the rest |
| `mpsc::channel`, `sync_channel(n)` | `std.sync.Channel.new(0)`, `Channel.new(n)`; `send`, `try_send`, `recv`, `recv_timeout` |
| `Condvar` with many waiters | a list of `WaitFlag`s, registered before looking: `Changed` in `server/host.blood` |
| `Condvar` as a wake-up | `Channel<()>` of size 1 with `try_send` and `recv_timeout`; one-shot: `std.sync.WaitFlag` |
| `thread::Builder::spawn`, `JoinHandle` | `engine.thread.spawn`, `Thread.join`, `Thread.detach` |
| `impl Drop` that stops a thread | `pub fn Session.close(move s: Session)` |

```blood
struct State { out: std.sync.Mutex<Vec<u8>>, woken: std.sync.Atomic<bool> }

priv fn release(move s: std.sync.Shared<State>) {
    std.sync.Shared.release_with<State>(move s) { move v =>
        let State { out, .. } = move v
        let _ = std.sync.Mutex.into_inner(move out)
    }
}

/// `Arc<Shared>` behind the `u64` a callback or a thread gets.
priv fn boxed(move s: std.sync.Shared<State>) -> u64 {
    match move std.hot.try_box_new_shared(move s) {
        .Ok(handle) => handle,
        .Err(s) => { release(move s); 0 }
    }
}

priv fn feed(s: State, bytes: [u8]) -> bool {
    s.out.with { mut out => out.push_bytes(bytes) }
    !s.woken.swap(true, .AcqRel)
}

test "shared state" {
    let s = std.sync.Shared.new(State { out: std.sync.Mutex.new([]), woken: std.sync.Atomic.new(false) })
    defer release(move s)
    let handle = boxed(s.share())
    defer release(move std.hot.box_into_inner<std.sync.Shared<State>>(handle))
    assert s.with({ st => feed(st, b"hi") }) && !s.with({ st => feed(st, b"!") })
    assert s.with({ st => st.out.with { mut out => out.len() } }) == 3
}
```

- **A long wait** is a `poll` with a timeout: `std.time.sleep` wakes twice a second for its task pool. `sleep` in `app/updates/mod.blood` does it.
- `Mutex`, `Shared`, `Channel` and `std.os.Fd` are **linear**: each must be released exactly once on every path. Write the `defer` on the next line. A plain `struct` that holds one becomes linear by itself; do not write `linear struct` for shared state, because then it is not `Shareable`.
- `assert` in ordinary code counts as an exit that skips `defer`, so it is refused while a linear local is alive. Tests are fine.
- **`Mutex.with` copies the guarded value out and back.** A `Terminal` is 14 KB: guard a `Vec` of one, `m.with { mut all => f(mut all[0]) }`, as `engine.session.Shared.screen` does.
- `std.hot.with_box` is exclusive: a second caller traps while the first is inside. Box a `Shared` and take a `.share()` of it, and never hold the box across a callback.
- `box_new` traps on another thread. Use `box_new_shared`, or `try_box_new_shared` for linear values.
- Threads of `engine.thread` are kept and reused, because Blood's runtime leaks some 12 KiB when a thread it did not start ends. `join` waits for the body, not for the thread.
- A `Shared.with` closure cannot move what it captures: pass a `mut` `Option` and take the value out inside, or a raw descriptor.
- A type many ordinary structs hold (`server.desktop.Client`) can keep its linear parts in a `std.hot` box and be a plain `u64`, with a `close`.
- Nothing runs when a struct is dropped. A type that owns a thread, a descriptor or a child gets a `close(move x)`, and its owner calls it.

## Platform code and FFI

Targets are Linux and macOS. Both halves live in one file and are both type-checked on Linux; only the matching one is linked.

```blood
extern service Sys {
    @target(os: "linux") fn prctl(op: i32) -> i32 = "prctl"
    @target(os: "macos") fn kqueue() -> i32 fails { std.os.Errno } = "kqueue"
    fn getppid() -> i32 = "getppid"
}

/// `cfg!` in a constant
const O_NOCTTY: i32 = if std.os.linux() { 0x100 } else { 0x2_0000 }

/// `#[cfg(target_os = ..)]`: match on `std.os.target()`. A test on `std.os.macos()` is not pruned,
/// and the wrong symbol then fails the build.
priv fn probe() -> i32 needs { Sys } fails { std.os.Errno } {
    match std.os.target() {
        .MacOs => Sys.kqueue()?,
        .Linux => Sys.prctl(3),
        _ => fail std.os.Errno { code: std.os.ENOSYS },
    }
}

test "platform" { provide { Sys } { assert probe()? >= 0 && Sys.getppid() > 0 && O_NOCTTY != 0 } }
```

- `@target` works on `extern service` operations, `@export` and `@c_fn` only.
- Skip Windows: no `windows*` files, no `#[cfg(windows)]` branches.
- Every C symbol is listed in the package's `ffi: Ffi { symbols: [..] }`. `std.os.Libc` already has `open`, `read`, `write`, `poll`, `fcntl`, `ioctl`, `flock`, `setsockopt` and more, and `std.sys.Unix` has the sockets: `rg 'std.os.Libc' ~/.blood/toolchains/v0.0.19/share/skill/std.sig`.
- `fails { std.os.Errno }` on an operation turns a negative result into the errno.
- `mut x: i32` passes `int *`, `[u8]` passes pointer and length, `@ptr x: [u8]` only the pointer, `std.ffi.CStr` a `const char *`.
- Code between `fork` and `exec` is C (`examples/session/spawn.c`). C sources go in the package's `Link { c_sources: [..] }`; symbols start with `termy_engine_`, `termy_server_` or `termy_ffi_`.
- `std.Unsafe` (raw pointer reads and writes) can be provided only at a root, and mostly in `ffi`.
- `blood build X.main --target macos-arm64 --emit ir` lowers the macOS half from Linux and catches a wrong `@target`. Linking needs a Mac.

## C ABI

`crates/ffi/include/termy.h` stays the header. `examples/cabi` builds a `.so` and a `.a` and runs a C program against both; copy its shapes.

- `@export("termy_x") pub fn termy_x(..)`. A handle is a `u64`: a `std.hot` handle from `box_new_shared`, opaque to C, `0` for `NULL`.
- A struct is `@repr(C) @derive(Copy)`, with `std.ffi.Ptr<T>` for a pointer field and `u64` for `size_t`. `Option<Ptr<T>>` and `CSize` are refused inside a struct that is passed by pointer.
- A pointer argument is `Option<std.ffi.Ptr<T>>`, an out pointer `Option<std.ffi.MutPtr<T>>`; check for `.None` and return `TERMY_ERR_NULL`. Do not take `[u8]`: `(NULL, 3)` would trap before your code runs. The shim turns pointer and length into a slice inside a closure.
- `call(|| ..)` is `Shim.call({ _ => status(try body(..)) }, std.ffi.Ctx.null())`, with the body in its own function.
- **Panics.** A trap inside `Shim.call` ends the process with a message and status 101, as `panic=abort` does in the Rust release library and as `termy.h` documents. A trap directly in an `@export` returns 0, which reads as `TERMY_OK`, so every entry point that can fail goes through the shim. `TERMY_ERR_PANIC` is never returned.
- `thread_local!` (last error, scratch buffers, which session a thread holds) lives in the C shim as `_Thread_local`.
- A pointer into engine memory comes from the shim's identity function on a slice. It is valid until the next call that changes the terminal, as in the header.
- A returned pointer that may be null is `Option<std.ffi.Ptr<T>>`. A null `Ptr<T>` as a return value traps; as a struct field or behind an out pointer it is fine.
- **Handles for several threads** (`termy_config_t`, `termy_query_t`, `termy_session_t`): `with_box` traps when two threads open one box. The box holds a `Shared`, and `ffi.shared(h)?` takes a second owner of it under a short lock; release that with a `defer`.
- A session lends its terminal by trading it with a placeholder in the handle (`std.mem.swap`) for the length of the callback: see `trade` in `ffi/session.blood`.
- Release the box before calling back into C: read the `Callback` out with `with_box`, then `fire()`.
- **Short strings.** A `str` of up to 23 bytes lives inside the value, so a pointer to it dies with the frame that held it. Lend C the bytes through `Lent` in `ffi/abi.blood`, which keeps them on the heap until the next change.
- **Large handles.** Opening a `std.hot` box moves the value out and back: 15 KB of terminal cost 3.7 us a call. Box a one-element `Vec` of it, as the terminal handle does, and only the `Vec` moves.
- **The heap inside a callback.** Blood code that C calls maps its heap when it first allocates and unmaps it on return, about 20 us. A call a host makes for every key or row allocates nothing inside `Shim.call`: it writes through the caller's pointers, or fills a buffer made in the `@export` before it (`scratch` in `ffi/input.blood`).
- `blood build ffi --emit cdylib -o libtermy.so`, and `--emit staticlib`.

## Tests

- `test "name" { .. }`; `?` fails the test. Names are unique per namespace, also against functions.
- `tests/print.rs` becomes `namespace engine.tests.print`, and `tests/common` is `engine.tests.common`, `pub`.
- An `@export` can be called from a `test` or a `@c_fn`, not from a helper function. The tests of `ffi` declare `termy.h` as an `extern service` (`ffi/tests/common/abi_tests.blood`) and call the C symbols, which is what a C program does; `if false { link() }` in a test links them.
- Compare with `==` and give values that show which case failed: `assert (cp, width(cp)) == (cp, 2)`. There is no assert message.
- In a loop over a million cases, count the mismatches and assert the count.
- `#[ignore]` tests: guard on an environment variable and say so in the test.
- `blood test` runs unoptimized and caches verdicts. `blood test engine/grid`, `-k text`, `--release`, `--show-output`.
- `env!("CARGO_BIN_EXE_termy")` is the environment variable `TERMY_BIN`: `app/tests/control_tests.blood`, `control/`, `personal_tests.blood` and `app.tests.closing` (in `tabs_tests.blood`) run the program it names, and pass without checking anything when it is not set. `check.sh` sets it and counts them.
- Every test is a process of its own, `std.sys.Process.self_path()` with `std.os.args()`, so a test can run itself again in another environment. That is also how to clean up after a failed `assert`, which skips every `defer`: `again` in `app/tests/control_tests.blood`.
- A path is relative to the directory `blood test` was started in; `fixture` finds the repository by itself.
- Tests that run in parallel must not share files: use `std.test.TempDir`.

## Benches and speed

`pub fn bench_*(mut b: std.perf.Bencher) -> u64` in `engine/benches/`, run with `blood bench engine`. Measured on one machine, Blood release (AVX2) against `rustc -O`:

| Loop | Rust | Blood |
|---|---|---|
| ASCII bytes into 8-byte cells, 120 a row | 2.3 to 3.2 GB/s plain loop, 4.5 to 5.1 with SSE2 intrinsics | 4.5 to 8.0 GB/s, plain loop |
| scan for the first non-printable byte, 16 at a time | 8.1 to 8.6 GB/s | 7.5 to 11.6 GB/s |
| `width::char_width`, 1000 mixed code points | 2.1 to 2.2 µs | 1.5 µs |
| interner lookup | 10 ns (`HashMap`, SipHash) | 12 ns |
| `Terminal.feed`, 120x40, cycles a byte: ASCII, colored, UTF-8 with emoji, vim-like | 3.9, 14.1, 15.6, 13.1 | 4.0, 19.4, 21.5, 19.0 |

- Write the plain loop first; it vectorizes when the length check comes before it. `std.simd.u8x16.load(d, i)`, `.in_range(v, lo, hi)` and `std.simd.boolx16.bitmask(m)` replace the SSE2 scan.
- A scan for "any of these 16 cells" vectorizes over a slice cut to a constant length, `let w = cells[at..at + 16]`, with the hits collected in a `u32` (`engine/search/mod.blood`). There is no prefetch: loading the lines ahead by hand was slower.
- A rare branch in a hot function costs every call: what it needs on the stack is reserved and saved at the top. Move it into an `@cold` function, and mark the small test in front of it `@inline(always)` (`Terminal.fit_cursor`, `ring_bell`); that took ASCII output from 21 to 13 cycles a byte. `@inline` alone is a hint the compiler often declines.
- Compare with `perf stat -e cycles:u`, not MB/s: these machines vary by a third between runs. `blood build X.main --symbols` keeps the names `perf report` needs.
- `@inline` is a hint that is often not taken, even for one line. A helper on a hot path needs `@inline(always)`: that alone took a fifth off the instructions for coloured output.
- A loop over values that were just stored one by one becomes a wide load, which waits for all of those stores (`engine.parser.Params.packed`). Copying a struct of many fields does the same (`Grid.hot_cells`).
- Seconds and cycles swing by 15% and more on the cloud machines; `perf stat -e instructions:u` does not.
- A function that dispatches with one `match` pays at its top for the registers and the stack of its largest arm. Mark what the arms call `@inline(never)` (`Terminal.csi_short`): that took a quarter off an erase.
- A derived `==` is a call, on a struct of one `u64` too. On a hot path compare the field in an `@inline(always)` helper (`Cell.is_default`).
- `std.slice.copy_within` moves 16 bytes at a time and `Vec.copy_within` is a memmove: shift inside a slice through the `Vec` that owns it (`Grid.insert_blanks`).
- Hand short input over in registers. Up to 8 bytes of digits read as one `u64` (`short_csi`), or a cache keyed by the raw bytes (`Terminal.sgr_raw`), cost less than parsing into an array and reading it back.
- Pin a hot path: `let before = std.perf.heap_allocs()`, run it, assert the count did not move.

## Compiler traps met so far

| You see | Do |
|---|---|
| `cannot mutate local r through an immutable borrow` | `r` holds a view and the result might too: [views](#views-rows-and-mutation) |
| a `Vec`'s `cap()` above what was asked for | allocations up to 4096 bytes round up, and growth goes to the next power of two: budget by `len()` |
| `"Type.Variant"` where Rust's `{e:?}` gives `Variant` | derived `Show` names the type; write the names out where a program reads them |
| `no impl of X for view T` | name the type: `put<T>(x.view(), mut w)` |
| `no impl of Shareable for T0` | write `struct`, not `linear struct` |
| `unbound_impl_param` | the trait goes on the key type |
| `live_view` on a `T: std.Copy` you just read from a slot | inside a generic, `let x = v[i]` borrows; write the function for the concrete type |
| `ambiguous dot call .hash` | a trait method somewhere shares the name; rename yours |
| `field_default: a field or parameter default must be a closed value` for a tuple | name the tuple as a `const` and default to that |
| `a closure is second-class` at a closure inside a closure | the inner one uses a value or a closure of the outer function: move it into a named function that takes the value |
| `LenderKilled` when a loop over `Vec<(A, B)>` keeps views of the parts | index the `Vec`, and make the pair of views in a function: `borrowed` in `ffi/kitty_clipboard.blood` |
| `unsupported construct: provide` of your own layer | `std.Unsafe` cannot be in a layer; list it in the `provide` |
| `linear_not_consumed` at an `assert` or `?` | `defer` the release right after creating it |
| `a trailing brace closure ... in a condition` | bind the result to a `let` first |
| `LenderKilled` at `c.row = c.grid.line(i)` | a view read through a field of `c` counts as borrowed from `c`, so `c` cannot keep it. Take the lender as a parameter: `f(mut c, grid)`, `c.row = grid.line(i)` |
| `BorrowedReturn` from `std.Option.get` | the option holds a view: `x is .Some(v)` instead of `x.get()?` |
| `x?` returns the empty variant early, on an `Option` in a test | `x.get()?` |
| `invalid_operator: found bool` at `a \| b` | `bool` has no `\|`: `\|\|`, or count in a `u32` where the loop must not branch |
| an inline test cannot find a helper when `ffi` is built | the helper is in a `*_tests.blood` file: write a `priv fn` beside the test |
| `LenderKilled` | a view of a temporary crosses a call inside `if x is ..`; move the call into a small function |
| `foreign symbol 'x' is @target(..) and reachable` | `match std.os.target()`, not `std.os.linux()` |
| `construct: malformed` at `'ø'` | a character literal is ASCII only: write `0xf8` |
| `invalid_bir (rule 34)` in a constructor | a `view str` field cannot have a default; name it in every literal |
| `field_default: .. must be a closed value` | a tuple default goes into a `const` |
| `r.at += r.number()` loses the step `number` took | the left side is read first: bind `let n = r.number()`, then `r.at += n` |
| `v.cap()` is larger than what you asked for | `with_capacity` and `.clone()` round up to a power of two. Where the capacity counts against a budget (images), `Vec.filled(n, 0)` is exact, and stays so after `clear()` |
| `missing or invalid package provenance receipt` | someone added a package: `cd blood && blood pkg fetch` |
| `pattern bindings cannot be marked mut` (`if let Some(x) = &mut t.x`) | a pattern binds a copy: `let .Some(x) = std.mem.take(mut t.x) else { return }`, change `x`, `t.x = .Some(move x)` |
| `no method .bytes on str` | a `str` is accepted where `[u8]` is asked for; loop with `s.byte(i)`, compare as text |
| `` `x?` returns the empty or error variant early `` in a test | `?` fails a test on a failure, not on `.None`: `x.get()?`, or `let .Some(v) = x else { fail std.NotFound {} }` when `v` holds a view |
| `match bytes { b"ab" => .. }` does not parse | no byte patterns: `match utf8(bytes) ?? "" { "ab" => .. }` (`engine.terminal.utf8`) or `if bytes == b"ab"` |
| `let b = parts.next()` is refused while the last piece is in use | a cursor's result borrows the cursor. Return both pieces from one call, as `engine.terminal.Fields.next_pair` does, or return offsets |
| `(r.name, r.n) == ("x", 1)` is refused in an `assert` | a tuple takes its fields by value and `str` does not copy: `r.name == "x" && r.n == 1` |
| `s.trim()` leaves a U+00A0 or U+2028 | it trims ASCII only. Rust's `trim` is `trim_whitespace` in `engine/terminal/host.blood`; `std.text.is_whitespace` matches Rust's `char::is_whitespace` |
| `1 << i` is refused with `i: u64` | the count may only be narrower: `1u8 << i.to_u8()` |
| `block_expand: a block that changes the caller's locals is blocked` | a closure for `Mutex.with` cannot move or change a local: return the value, or box it with `std.hot.box_new` and open it inside |
| `moved_read_param` at `m.with { .. f(..) }` with a generic result | the closure captured something beside the locked value: put what it needs under the lock (`engine.session.Screen`) |
| `E is not bound`, `a closure type forwards fails E` | a wrapper that does work after the closure cannot forward its failures: let the closure return `try ..` |
| `signal 13` in a test | nothing ignores SIGPIPE: keep the other end of a wake-up socket open until the last write, as `engine.session.Io` does |
| `view_escapes` on a result that passed through `with_mutex` and a closure parameter | the checker takes it for a view: `.clone()` it where it is returned on |
| `unbound_name: app.tests.X` from `blood build` alone | a build leaves out every `*_tests.blood`, but not the `test` blocks in other files: a test that uses a helper from there goes in a `*_tests.blood` too, or the helper out of it |
| `view_escapes` on `f(x)` where `f` returns an owned `str` or `Vec<str>` | `x` is a view, and the result might borrow from it: pass `x.clone()` or `x.to_owned()` bound to a local |
| `block_expand: a callee uses its block formal .. as a value` | an `@inline` function must call its closure itself, not pass it on: `app/platform/system.blood` lends its state that way |
| `requires_violation in std.hot.hot_check` at run time | wrong thread (`box_new`), or the box is already open |
| ``pattern bindings cannot be marked `mut` `` | a payload cannot be changed in its place: take it out with `std.mem.replace`, change it, put it back (`engine/config/toml.blood`, `descend`) |
| `match try f() {` does not parse | `match (try f()) {`: `try {` starts a block |
| a value printed as `3.0` or `1e21` | Rust's `Display` writes `3` and all the digits: `engine.config.toml.show_float`, `show_float32` |
| `cannot_mutate_immutable_borrow` on a name from `match` | a pattern holds a copy: take the value out (`std.mem.replace`), `match move` it, put it back, as `server/layout.blood` does |
| `type X needs a rule after where` | there are no type aliases: write the type out |
| `unknown_field` on `server.x.y` or `engine.x.y` | a local or a parameter has the name of the package; rename it |
| `malformed` from `blood build` alone | a closure returns an `Option` of a linear value: use a named function that consumes it |
| `unbound_name: x.tests.y` from `blood build` alone | an inline test names something in a `*_tests.blood` file, which builds leave out: move the test there |
| `match try f() {` does not parse | `match (try f()) {` |
| `not_copyable` on a `for` over a `Vec` of linear values | loop over the index |

Add a row when you lose time to something new. One broken file stops every package, so run `blood check` before each push, and not as `blood check | tail`: the pipe hides its exit status.

## What the probes showed

| Question | Answer |
|---|---|
| 8-byte `Cell` in a large `Vec`, a byte loop without allocation | works; as fast as Rust or faster, [numbers](#benches-and-speed) |
| pty, child shell, reader thread, wake without polling | works: `examples/session`. `poll(-1)` on the master and a socketpair |
| a stored callback | a C function pointer and a `u64`: `engine.callback.Callback` |
| a cdylib with the names and layouts of `termy.h` | works from C, shared and static: `examples/cabi`. Bugs end the process; no `TERMY_ERR_PANIC` |
| a Unix socket between two processes | works: `std.sys.Unix` listen, accept, connect, peer; `examples/session/run.sh` |
| checking macOS code from Linux | types: `blood check` always does. Lowering: `--target macos-arm64 --emit ir`. Linking and C files: no |
