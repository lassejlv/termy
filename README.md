# Termy

A fast, native terminal. This branch is a from-scratch rewrite; the previous codebase lives in `old/` for reference only.

- `crates/engine`: headless terminal engine (VT parser, screen, scrollback, PTY, input encoding, config). No external dependencies.
- `crates/ffi`: C ABI over the engine (`libtermy`), in the spirit of libghostty.
- `crates/app`: the desktop app, built on [Rune](https://github.com/anomalyco/rune).

See [ARCHITECTURE.md](ARCHITECTURE.md).

```sh
cargo test --workspace
cargo bench -p termy-engine
cargo run -p termy --release    # a window running your shell
```

## The app

`termy` opens one window running `shell.program` from the config, else your login shell. Settings are read once at startup from `$XDG_CONFIG_HOME/termy/config.toml` (else `~/.config/termy/config.toml`); [config.example.toml](config.example.toml) lists every key, and problems are printed to stderr. The window closes when the shell exits.

| Action | macOS | Linux |
| --- | --- | --- |
| Copy the selection | ⌘C | Ctrl+Shift+C |
| Paste | ⌘V | Ctrl+Shift+V, Shift+Insert, middle click (primary selection) |
| Scroll history | wheel | wheel, Shift+PageUp / Shift+PageDown |
| Select | drag (past the top or bottom edge to scroll); double-click a word, triple-click a line; Shift+drag when an app uses the mouse | same |
| Open a link (OSC 8) | ⌘+click | Ctrl+click |

Building on Linux needs `libxkbcommon-dev` and `libwayland-dev`; drawing needs a Vulkan driver (`mesa-vulkan-drivers` for a software one).

The app renders without a display for checks: canned screens fed to a real `Terminal`, scripted input, and the element tree.

```sh
cargo run -p termy -- --list-scenes
cargo run -p termy -- --snap out/vim.png --scene vim --scale 2
cargo run -p termy -- --tree out/tree.json --scene ls
cd crates/app && cargo run -p termy -- --scene typing --script scripts/typing.json --snap out/typing.png --at mark:end --scale 2
cargo test -p termy --release -- --ignored frame_timings --nocapture   # 200x50 frame costs
```

Release builds take these flags with `--features tooling`.
