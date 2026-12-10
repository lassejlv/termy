# Termy

A fast, native terminal. This branch is a from-scratch rewrite; the previous codebase lives in `old/` for reference only.

- `crates/engine`: headless terminal engine (VT parser, screen, scrollback, PTY, input encoding, config). No external dependencies.
- `crates/ffi`: C ABI over the engine (`libtermy`), in the spirit of libghostty.
- `crates/app`: the desktop app, built on [Rune](https://github.com/anomalyco/rune).

See [ARCHITECTURE.md](ARCHITECTURE.md).

```sh
cargo test -p termy-engine
cargo bench -p termy-engine
cargo run -p termy --release
```
