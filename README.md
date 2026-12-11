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

`termy` opens a window running `shell.program` from the config, else your login shell; the window closes when its shell exits, and the app when the last window closes. Settings come from `$XDG_CONFIG_HOME/termy/config.toml` (else `~/.config/termy/config.toml`); [config.example.toml](config.example.toml) lists every key with its default.

**Live config.** The file is watched (inotify on Linux, kqueue on macOS) and every window applies a change at once: font, size and line height, padding, theme, cursor and keybindings. A file that no longer parses keeps the config in use; problems show as a one-line notice along the bottom of the window for a few seconds (and on stderr at startup). Scrollback and shell apply to new windows; an opacity change applies at once only in a window that started translucent.

**Icons and symbols.** Box drawing, blocks, braille, sextants, powerline separators and the marks agent TUIs use (Claude Code's ⏺ ⎿ ⏵⏵ ⏸) are drawn by termy, so they line up and take the program's colours with any font. Nerd Font icons (the Private Use Area) come from the configured font when it has them, else from Symbols Nerd Font Mono 3.5.1, which termy bundles ([license](crates/app/assets/SymbolsNerdFontMono-LICENSE.txt)). The bundled font adds 2.6 MB to the binary and is registered at startup in place of Rune's built-in Inter, which the window doesn't use; `[font] builtin_symbols = false` turns it off (read at startup). An icon followed by a blank cell draws over both, as kitty and Ghostty do.

**Themes.** `[theme] name` picks a built-in theme: `tokyo-night` (the default), `catppuccin-mocha`, `catppuccin-latte`, `gruvbox-dark`, `nord`, `solarized-light`, `one-dark`. `name = { light = "catppuccin-latte", dark = "tokyo-night" }` follows the system's light or dark appearance. The other `[theme]` keys (`foreground`, `background`, `cursor`, `selection`, `palette`) override the theme's colors.

**Keybindings.** `[keybindings]` maps chords to actions, e.g. `"ctrl+shift+t" = "new_window"`, and `"ctrl+=" = "none"` gives a chord back to the application. The defaults:

| Action | macOS | Linux |
| --- | --- | --- |
| `copy` the selection | ⌘C | Ctrl+Shift+C |
| `paste` | ⌘V | Ctrl+Shift+V, Shift+Insert (and middle click: the primary selection) |
| `new_window` in the shell's directory (OSC 7) | ⌘N | Ctrl+Shift+N |
| `font_size_up` / `font_size_down` / `font_size_reset` (the grid reflows; the window keeps its size) | ⌘= / ⌘- / ⌘0 | Ctrl+= / Ctrl+- / Ctrl+0 |
| `search` the scrollback | ⌘F | Ctrl+Shift+F |
| `scroll_page_up` / `scroll_page_down` | Shift+PageUp / PageDown | same |
| `scroll_to_top` / `scroll_to_bottom` | ⌘Home / ⌘End | Ctrl+Shift+Home / End |
| `scroll_to_prompt_prev` / `scroll_to_prompt_next` (OSC 133) | ⌘↑ / ⌘↓ | Ctrl+Shift+Z / X |
| `select_last_output` of the newest command (OSC 133) | ⌘⇧A | Ctrl+Shift+G |
| `clear_scrollback` | ⌘K | Ctrl+Shift+K |

Scrolling and prompt actions act on the main screen; full-screen programs get those keys. The search bar takes the keyboard while open: type or paste to search (case-insensitive unless the text has a capital), Enter or ↑ for the next older match, Shift+Enter or ↓ for the next newer one, Esc to close. Matches on screen are highlighted and the bar shows which match is current out of how many.

**Mouse.** Drag selects (past the top or bottom edge to scroll); double-click a word, triple-click a line; Shift+drag when an application uses the mouse. Ctrl+click (⌘+click) opens an OSC 8 link. The wheel scrolls history, or reaches the application.

**Shell integration.** bash (3.2 and later), zsh and fish are set up automatically, without editing any dotfile: they mark prompts, input and command output with OSC 133 (with each command's exit status), report their directory with OSC 7, and set the window title. That powers prompt jumps, output selection, and new windows opening in the shell's directory. Your own startup files, `PROMPT_COMMAND`, precmd hooks and prompt themes (starship, oh-my-zsh, powerlevel10k) keep working: zsh gets a `ZDOTDIR` shim that runs your `.zshenv` and hands back your `ZDOTDIR`, bash starts in posix mode with `ENV` naming a script that turns posix mode back off and reads the files bash would have read, and fish loads a `vendor_conf.d` script through `XDG_DATA_DIRS`. The scripts live in [crates/engine/shell-integration](crates/engine/shell-integration) and are written to `~/.cache/termy` (`~/Library/Caches/termy` on macOS). `[shell] integration = "none"` turns it off; `integration_cwd` and `integration_title` turn off parts. Other shells can send the same sequences themselves.

**Clipboard access.** Programs (tmux, vim, anything over ssh) can copy to and read from the clipboard with OSC 52. `[clipboard] write = "allow"` (the default) or `"deny"`; `read = "ask"` (the default: the window asks before a program reads it), `"allow"` or `"deny"`.

OSC 9 and OSC 777 notifications show along the bottom of the window and ask for attention when it isn't focused. A program may resize the window (DECCOLM 80/132, XTWINOPS 8) only after turning on DEC mode 40, and only when the new window fits on the display; otherwise the request is undone.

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
