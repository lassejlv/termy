# Configuring Termy

Press **⌘,** on macOS or **Ctrl+,** on Linux and Windows. Termy opens
`config.toml` in a text editor and creates the file if it’s missing.
Every setting is optional.

The usual path is `$XDG_CONFIG_HOME/termy/config.toml` or
`~/.config/termy/config.toml`. On macOS, Termy also recognizes an existing
`~/Library/Application Support/termy/config.toml` if the usual file is absent.
On Linux, if `xdg-open` fails, Termy tries `$VISUAL`, `$EDITOR`, then `vi` in a tab.

On macOS and Linux, save to apply changes to open windows. A syntax error
leaves the last working configuration in place and shows a notice.
Changing the shell program affects new shells, not processes already running.

## Example

```toml
[font]
size = 14

[theme]
name = { light = "catppuccin-latte", dark = "tokyo-night" }

[window]
padding = { x = 8, y = 6 }

[keybindings]
"secondary+shift+y" = "select_last_output"
```

`secondary` means ⌘ on macOS and Ctrl elsewhere. Use `"none"` as the action
to pass a shortcut through to the program in the terminal.
[All default shortcuts and action names](SHORTCUTS.md).

## Themes, fonts and windows

- **Theme:** Set `[theme] name` to one name, like `"termy"`, `"termy-light"`,
  `"nord"` or `"dracula"`, or follow the system appearance with the pair above.
  Override `foreground`, `background`, `cursor`, `selection` or the 16-color
  `palette` independently. The [built-in themes](../crates/engine/src/config/themes)
  include [iTerm2-Color-Schemes](https://github.com/mbadolato/iTerm2-Color-Schemes)
  ([license](../crates/engine/src/config/themes/collection-LICENSE)).
- **Font:** Set `family`, `size` and `line_height` under `[font]`. Termy draws
  box lines, blocks, Powerline separators and braille graphs to fit the grid.
  For icons missing from the chosen font it bundles Symbols Nerd Font Mono
  ([license and credits](../crates/app/assets/SymbolsNerdFontMono-LICENSE.txt)).
  Set `builtin_symbols = false` and restart to disable the fallback.
- **Window:** Set `[window] translucent = true` for macOS vibrancy, Windows 11
  Acrylic or blur on supported Wayland compositors. Without blur the window
  stays opaque unless you set `opacity` below `1`. `padding` sets the space
  around the terminal.
- **Cursor:** Under `[cursor]`, set `style` to `"block"`, `"bar"` or
  `"underline"` and `blink` to `true` or `false`.

## Tabs and panes

| Section | Setting | Choices |
| --- | --- | --- |
| `general` | `native_tab_persistence` | Set to `true` to [restore the layout](RESTORE.md) with fresh local shells after Quit. Off by default. |
| `window` | `tab_bar` | `"auto"` hides the bar for a single tab. Use `"always"` or `"never"` to override it. |
| `window` | `pane_focus_effect` | Unfocused panes dim with `"soft_spotlight"` (default), `"minimal"` or `"cinematic"`. Use `"off"` for no effect. |
| `window` | `pane_focus_strength` | `0` to `2`, default `0.6`. |
| `tabs` | `tab_close_visibility` | `"hover"`, `"active_hover"` or `"always"`. |
| `tabs` | `tab_width_mode` | `"uniform"` shares the space equally. `"stable"` fits the title. `"active_grow"` widens the current tab; `"active_grow_sticky"` keeps it wide. |

Set `tab_title_prompt_format` and `tab_title_command_format` under `[tabs]`
to customize the title at the prompt (`{cwd}`) and during a command (`{command}`).
`tab_title_fallback` applies if no title is available. See
[desktop protocol permissions](DESKTOP-PROTOCOLS.md) for program-supplied labels.
The tab and search bars use [Lunicons](https://lunicons.app)
([bundled icons](../crates/app/assets/icons)).

## Links

Hold ⌘ on macOS or Ctrl elsewhere and click a URL or file path. To open
`src/main.rs:12:5` at line 12, column 5 in VS Code, put `code` on your `PATH` and add:

```toml
[links]
file_opener = "editor"
editor = "code -g {path}:{line}:{col}"
```

Quotes group arguments; there’s no shell expansion. Leave `editor` empty to
use `$VISUAL` or `$EDITOR` in a tab. `open_modifier` accepts `"cmd"`, `"ctrl"`
or `"alt"`. `detect_paths` and `detect_urls` control plain-text detection.

## Shell, scrollback and input

- `[shell] program` and `args` choose a shell. Use `env` for environment
  variables. `[shell] integration = "none"` disables the automatic
  [shell integration](USAGE.md#shell-integration); `integration_cwd` and
  `integration_title` control only those features.
- `TERM_PROGRAM` is `Termy` and `TERM_PROGRAM_VERSION` is the running build’s
  version. The old `term_program` setting is ignored. `[shell] term` selects
  the terminal capabilities separately and defaults to `"xterm-256color"`.
- `[scrollback] lines` limits history. `inactive_tab_lines` controls how much
  history to keep in tabs you aren’t viewing.
- `[selection] copy_on_select = true` copies as you select. `[mouse] scroll_multiplier`
  sets the number of lines per wheel notch (default `3`).
- `[terminal] bidi = "off"` disables bidirectional layout. Leave `utf8`
  enabled unless you need legacy 8-bit controls.
- `[window] progress_indicator = false` hides program progress indicators.
  `[general] auto_update = false` disables automatic update checks.

See [desktop protocol permissions](DESKTOP-PROTOCOLS.md) before allowing
programs to read the clipboard, change fonts or log output.

## Moving from config.txt

On first launch, if `config.toml` is absent, Termy converts an existing
`config.txt` and leaves the original untouched. The new file lists anything
that couldn’t be converted.

See the [migration table](MIGRATION.md) for old keys, their new names and unsupported options.
