# AGENTS.md

Rules for every agent working on Termy. Read [ARCHITECTURE.md](ARCHITECTURE.md) before writing code; it is the contract between crates and between agents.

## Layout

```
crates/engine   termy-engine  headless engine, zero external dependencies
crates/ffi      termy-ffi     C ABI (cdylib + staticlib) + include/termy.h
crates/app      termy         Rune desktop app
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

Work goes to `main` through pull requests. You work in your own worktree on a branch forked from `origin/main`, and open the pull request against `main`. Before you push:

```sh
git fetch origin main
git merge origin/main            # resolve conflicts, keep other agents' work
just check                       # must pass after the merge
```

The previous app lives on the `legacy` branch; never merge it into `main` or `main` into it.

Commit small, coherent steps with clear messages. Never force-push `main`. Never rewrite or revert another agent's work without the Captain's say-so. Stay inside the modules you own (ARCHITECTURE.md lists owners); if you need a change in someone else's module, make the minimal change and say so in the commit message.
