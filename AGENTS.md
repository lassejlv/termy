# AGENTS.md

Rules for every agent working on the rewrite. Read [ARCHITECTURE.md](ARCHITECTURE.md) before writing code; it is the contract between crates and between agents.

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
- If `mbx` is on PATH, run every cargo command through it (`mbx cargo ...`). Otherwise plain `cargo`.
- Build with limited parallelism when other agents share the machine: `CARGO_BUILD_JOBS=4`.
- Never run anything on another machine. All work happens on this device.
- No CI. Verification is local: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`. `just check` runs all three (through `mbx` when it is on PATH); `just` lists the other recipes in the root `justfile`.

## Git workflow

Everyone commits to the `rewrite` branch (PR "rewrite"). You work in your own worktree on a local branch forked from `origin/rewrite`. To publish:

```sh
git fetch origin rewrite
git rebase origin/rewrite        # resolve conflicts, keep other agents' work
cargo test --workspace           # must pass after the rebase
git push origin HEAD:rewrite
```

Commit small, coherent steps with clear messages and push often so other agents see your API. Never force-push `rewrite`. Never rewrite or revert another agent's work without the Captain's say-so. Stay inside the modules you own (ARCHITECTURE.md lists owners); if you need a change in someone else's module, make the minimal change and say so in the commit message.
