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

| Old keys | New place | Status |
| --- | --- | --- |
| `theme`, `theme_mode`, `theme_light`, `theme_dark`, `[colors]` | `[theme] name` (a light/dark pair for `theme_mode = system`), color keys | works |
| `font_family`, `font_size`, `line_height`, `ui_font_family` | `[font] family`, `size`, `line_height`, `ui_family` (tabs, prompts, notices; `.SystemUIFont` is the system's UI font) | works |
| `cursor_style`, `cursor_blink` | `[cursor] style`, `blink` | works |
| `padding_x`, `padding_y`, `background_opacity`, `auto_hide_tabbar`, `pane_focus_effect`, `pane_focus_strength` | `[window] padding`, `opacity`, `tab_bar`, `pane_focus_effect`, `pane_focus_strength` | works |
| `window_width`, `window_height`, `background_blur`, `chrome_contrast`, `show_termy_in_titlebar` | `[window] width`, `height`, `blur` (turns `translucent` on), `chrome_contrast`, `show_termy_in_titlebar` (" — Termy" after the window title) | works |
| `progress_indicator_enabled` | `[window] progress_indicator` | works |
| `background_opacity_cells`, `scrollbar_visibility`, `scrollbar_style` | `[window] opacity_cells` (cells' own backgrounds take `opacity` too), `scrollbar_visibility` (`on_scroll`: an overlay scrollbar while the view scrolls and under the pointer at the pane's right edge, fading after; `always`: whenever there is history; never over a full-screen program), `scrollbar_style` (`neutral`, `muted_theme`, `theme`); drag the thumb, or press the track to jump there | works |
| `scrollback_history`, `inactive_tab_scrollback` | `[scrollback] lines`, `inactive_tab_lines` | works (a tab put away keeps its newest `inactive_tab_lines`; both apply live) |
| `copy_on_select`, `copy_on_select_toast`, `mouse_scroll_multiplier` | `[selection]`, `[mouse] scroll_multiplier` | works; copying never shows a toast, so `copy_on_select_toast` is read and ignored |
| `shell`, `windows_shell`, `working_dir`, `working_dir_fallback`, `term`, `colorterm`, `shell_integration_enabled` | `[shell] program`, `windows_shell`, `working_dir`, `working_dir_fallback`, `term`, `colorterm`, `integration` | works |
| `macos_option_as_alt` | `[keyboard] option_as_alt` | works |
| `clipboard_read` | `[clipboard] read` | works |
| `warn_on_quit`, `warn_on_quit_with_running_process` | `[general]` (the second also governs closing a tab or pane) | works |
| `show_debug_overlay`, `auto_update` | `[general]` | works: frames a second, frame time, CPU and memory in the top right corner; a daily check for a newer release |
| `tab_title_*` (7), `tab_close_visibility`, `tab_width_mode` | `[tabs]`, same names | works (no tab renaming yet, so the `manual` source is always empty) |
| `tab_switch_modifier_hints` | `[tabs]` | works: holding the `select_tab_1` modifiers (⌘, Alt on Linux) numbers the tabs |
| `tab_bar_position`, `tab_style`, `sidebar_enabled`, `sidebar_width` | `[tabs]`, same names | read; app wiring pending |
| `keybind = trigger=action`, `keybind = clear` | `[keybindings] "chord" = "action"`, `clear = true` | works for actions that exist (others listed in the header) |
| `simple_mode` | none | always on: no settings window or command palette; Cmd/Ctrl+, opens the file |
| `multiplexer_enabled`, `tmux_*` (6), `native_*_persistence`/`autosave` (3), `onboarding_complete`, `command_palette_show_keybinds`, `inspector_height`, `app_icon`, `task.*` | `[general]` (kept as comments), `[tasks]` | not supported yet: parse and warn |
