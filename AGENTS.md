# AGENTS.md

Read [ARCHITECTURE.md](ARCHITECTURE.md) before writing code; it is the contract between crates and between agents.

## Layout

```
crates/engine   termy-engine  headless engine, zero external dependencies
crates/ffi      termy-ffi     C ABI (cdylib + staticlib) + include/termy.h
crates/app      termy         Rune desktop app
old/            previous codebase; read-only reference, never edit, never depend on it
```

## Hard rules

- **No external dependencies** unless truly unavoidable. The engine and ffi crates have none: write the VT parser, PTY syscalls, TOML subset, Unicode width tables yourself. The app depends on Rune (required) and nothing else without a written reason in ARCHITECTURE.md.
- **Fast, low memory, low CPU.** No allocation on the hot path (feeding bytes, printing, scrolling). No per-cell heap data. Idle means zero CPU: no polling loops, no timers when nothing changes. Measure with `cargo bench -p termy-engine` before and after any hot-path change and put the numbers in your commit message.
- **Well organized.** One concept per module, small public API, no god files (split past ~800 lines). No dead code, no speculative abstractions, no commented-out code.
- No multiplexer, no tmux, no plugins, no SSH. Engine first.
- Never run anything on another machine. All work happens on this device.

## Local builds

- If `mbx` is on PATH, replace `cargo` with `mbx cargo` in every command, including after `flock`.
- Every command that compiles the app or Rune (including workspace checks, release builds and app benchmarks) must use `CARGO_BUILD_JOBS=3 flock ~/.capy/work/termy-heavy.lock cargo ...`. Reserve `--profile dist` for packaging under the same lock. No background build loops.
- Engine/FFI-only commands may run without the lock with `CARGO_BUILD_JOBS=2`.

## Git workflow

Work in your own worktree on a local branch based on `origin/main`. Publish directly to `main`; never open a PR or force-push. There is no CI. Run all local checks after each rebase and push only if they pass:

```sh
git fetch origin main &&
git rebase origin/main &&
cargo fmt --check &&
CARGO_BUILD_JOBS=3 flock ~/.capy/work/termy-heavy.lock cargo clippy --workspace --all-targets -- -D warnings &&
CARGO_BUILD_JOBS=3 flock ~/.capy/work/termy-heavy.lock cargo test --workspace &&
CARGO_BUILD_JOBS=2 cargo clippy -p termy-engine -p termy-ffi --all-targets --target aarch64-apple-darwin -- -D warnings &&
git push origin HEAD:main
```

If `main` advances before your push, repeat the sequence. Resolve conflicts keeping other agents' work. Never rewrite or revert another agent's work without the Captain's say-so.

Commit small, coherent steps with clear messages and push often so other agents see your API. Stay inside the modules you own (ARCHITECTURE.md lists owners); if you need a change in someone else's module, make the minimal change and say so in the commit message.
