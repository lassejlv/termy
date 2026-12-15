# Configuration

_Archived snapshot based on `cargo run -p termy_cli --bin xtask -- generate-config-doc`. Do not edit manually._

Termy reads configuration from `~/.config/termy/config.txt`.

Tmux integration is an add-on. Set `tmux_enabled = true` to start in tmux mode by default. Use `tmux Sessions…` from the command palette or File menu to attach, switch, create, and manage sessions at runtime.

Platform note: the Agent Sidebar/Workspace is currently unavailable on Windows builds.

## Appearance

`theme`
- Default: `termy`
- Current color scheme name
- Group: `THEME`

`theme_mode`
- Default: `manual`
- Use a single theme or switch with system appearance
- Group: `THEME`

`theme_light`
- Default: `termy-light`
- Theme applied when system appearance is light
- Group: `THEME`

`theme_dark`
- Default: `termy`
- Theme applied when system appearance is dark
- Group: `THEME`

`app_icon`
- Default: `default`
- macOS app icon shown in the Dock and app switcher
- Group: `APP`

`chrome_contrast`
- Default: `false`
- Increase contrast of non-terminal UI surfaces
- Group: `CHROME`

`font_family`
- Default: `Menlo` (macOS), `Consolas` (Windows), `monospace` (Linux/other)
- Font family used in terminal UI
- Group: `FONT`

`ui_font_family`
- Default: `.SystemUIFont` (macOS), `Consolas` (Windows), `monospace` (Linux/other)
- Font family used for tabs, command palette, and settings UI (not the terminal cells)
- Group: `FONT`

`font_size`
- Default: `14`
- Terminal font size in pixels
- Group: `FONT`

`line_height`
- Default: `1.40`
- Terminal line height multiplier (0.8 to 2.5)
- Group: `FONT`

`background_opacity`
- Default: `1`
- Window background opacity (0.0 to 1.0)
- Group: `WINDOW`

`background_opacity_cells`
- Default: `false`
- Apply window transparency to explicit terminal cell backgrounds
- Group: `WINDOW`

`background_blur`
- Default: `false`
- Enable blur effect for transparent backgrounds
- Group: `WINDOW`

`padding_x`
- Default: `12`
- Left and right terminal padding
- Group: `PADDING`

`padding_y`
- Default: `8`
- Top and bottom terminal padding
- Group: `PADDING`

## Terminal

`multiplexer_enabled`
- Default: `false`
- Keep programs running after quitting and restore tabs, panes, and terminal state when reopening. Applies after restarting Termy. Turning it off leaves running sessions in the background; run `termy mux shutdown` to end them.
- Group: `SESSIONS`

`tmux_enabled`
- Default: `false`
- Enable tmux runtime integration
- Group: `TMUX`

`tmux_persistence`
- Default: `true`
- Reuse tmux tabs and panes across app restarts
- Group: `TMUX`

`tmux_exclusive`
- Default: `false`
- Stay in tmux control mode; restart it instead of falling back to a classic terminal when control mode exits
- Group: `TMUX`

`tmux_binary`
- Default: `tmux`
- tmux executable path or binary name
- Group: `TMUX`

`tmux_command_prefix`
- Default: unset
- Command prefix used to reach tmux, for example `wsl.exe -e` on Windows or `ssh myhost`; set to none to run tmux directly
- Group: `TMUX`

`tmux_show_active_pane_border`
- Default: `false`
- Show active tmux pane border highlight in managed sessions
- Group: `TMUX`

`windows_shell`
- Default: `auto`
- Preset shell used for new sessions on Windows
- Group: `SHELL`

`shell`
- Default: unset
- Optional executable path used for new sessions; overrides the Windows shell preset on Windows
- Group: `SHELL`

`term`
- Default: `xterm-256color`
- TERM value exposed to child applications
- Group: `SHELL`

`colorterm`
- Default: `truecolor`
- COLORTERM value exposed to child applications
- Group: `SHELL`

`term_program`
- Default: a terminal identity chosen for application compatibility
- Set `term_program = termy` to report `TERM_PROGRAM=termy` to child applications.
- Group: `SHELL`

`macos_option_as_alt`
- Default: `false`
- Send macOS Option plus printable keys as escape-prefixed terminal Alt input
- Group: `KEYBOARD`

`cursor_style`
- Default: `block`
- Shape of the terminal cursor
- Group: `CURSOR`

`cursor_blink`
- Default: `true`
- Enable blinking cursor animation
- Group: `CURSOR`

`mouse_scroll_multiplier`
- Default: `3`
- Mouse wheel scroll speed multiplier
- Group: `SCROLLING`

`scrollbar_visibility`
- Default: `on_scroll`
- Terminal scrollbar visibility behavior
- Group: `SCROLLING`

`scrollbar_style`
- Default: `neutral`
- Terminal scrollbar color style
- Group: `SCROLLING`

`scrollback_history`
- Default: `1000`
- Aliases: `scrollback`
- Lines retained in terminal scrollback
- Group: `SCROLLING`

`inactive_tab_scrollback`
- Default: `250`
- Scrollback limit for inactive tabs
- Group: `SCROLLING`

`pane_focus_effect`
- Default: `soft_spotlight`
- How inactive panes are visually dimmed when a pane is active
- Group: `UI`

`pane_focus_strength`
- Default: `0.6`
- Strength of active pane emphasis (0.0 to 2.0)
- Group: `UI`

`copy_on_select`
- Default: `false`
- Automatically copy selected text to clipboard
- Group: `CLIPBOARD`

`copy_on_select_toast`
- Default: `true`
- Show a toast when text is copied on select
- Group: `CLIPBOARD`

`clipboard_read`
- Default: `ask`
- Whether programs may read the clipboard with OSC 52 (ask, allow, or deny)
- Group: `CLIPBOARD`

`command_palette_show_keybinds`
- Default: `true`
- Show shortcut badges in command palette rows
- Group: `UI`

`shell_integration_enabled`
- Default: `true`
- Enable OSC 133 shell integration for command lifecycle tracking
- Group: `SHELL`

`progress_indicator_enabled`
- Default: `true`
- Show OSC 9;4 progress bars and OSC 7501 program status badges
- Group: `UI`

## Tabs

`tab_title_priority`
- Default: `manual, explicit, shell, fallback`
- Exact source priority for tab titles
- Group: `TAB TITLES`

`tab_title_mode`
- Default: `smart`
- How tab titles are determined
- Group: `TAB TITLES`

`tab_title_fallback`
- Default: `Terminal`
- Default tab title when no source is available
- Group: `TAB TITLES`

`tab_title_explicit_prefix`
- Default: `termy:tab:`
- Prefix used for explicit OSC title payloads
- Group: `TAB TITLES`

`tab_title_shell_integration`
- Default: `true`
- Export TERMY_* environment values for shell hooks
- Group: `TAB TITLES`

`tab_title_prompt_format`
- Default: `{cwd}`
- Template for prompt-derived tab titles
- Group: `TAB TITLES`

`tab_title_command_format`
- Default: `{command}`
- Template for command-derived tab titles
- Group: `TAB TITLES`

`tab_close_visibility`
- Default: `hover`
- When tab close buttons are visible
- Group: `TAB STRIP`

`tab_width_mode`
- Default: `uniform`
- How tab widths react to active state
- Group: `TAB STRIP`

`tab_bar_position`
- Default: `top`
- Where the tab bar is rendered: top strip or right sidebar
- Group: `TAB STRIP`

`tab_style`
- Default: `native`
- native: macOS window tabs (applies to new windows) or the WinUI tab strip on Windows (opaque windows, after a restart); custom: Termy's tab strip
- Group: `TAB STRIP`

`tab_switch_modifier_hints`
- Default: `true`
- Show secondary+1..9 number badges on the first nine tabs while the secondary modifier is held
- Group: `TAB STRIP`

`auto_hide_tabbar`
- Default: `true`
- Hide the tab bar when only one tab is open
- Group: `TAB STRIP`

`sidebar_enabled`
- Default: `false`
- Show the left sidebar for grouping tabs into workspaces
- Group: `SIDEBAR`

`sidebar_width`
- Default: `200`
- Width of the left workspace sidebar in pixels
- Group: `SIDEBAR`

`show_termy_in_titlebar`
- Default: `true`
- Show or hide the termy branding in the titlebar
- Group: `TITLE BAR`

## Advanced

`auto_update`
- Default: `true`
- Enable automatic update checks
- Group: `UPDATES`

`native_tab_persistence`
- Default: `false`
- Restore native tabs and pane splits across app restarts
- Group: `STARTUP`

`native_layout_autosave`
- Default: `false`
- Auto-save changes back into the currently loaded named layout
- Group: `STARTUP`

`native_buffer_persistence`
- Default: `false`
- Replay saved buffer text when restoring native layouts
- Group: `STARTUP`

`show_debug_overlay`
- Default: `false`
- Show FPS, CPU, and memory in the terminal corner
- Group: `UI`

`simple_mode`
- Default: `false`
- Open the config file instead of the Settings window and disable the command palette
- Group: `UI`

`onboarding_complete`
- Default: `true`
- Whether the first-run welcome flow has been completed; set to false to see it again
- Group: `ONBOARDING`

`working_dir`
- Default: unset
- Initial directory for new sessions
- Group: `STARTUP`

`working_dir_fallback`
- Default: `home` (macOS/Windows), `process` (Linux/other)
- Aliases: `default_working_dir`
- Directory used when working_dir is unset
- Group: `STARTUP`

`warn_on_quit`
- Default: `false`
- Warn every time you try to quit the app
- Group: `SAFETY`

`warn_on_quit_with_running_process`
- Default: `true`
- Warn before quitting when a tab has an active process
- Group: `SAFETY`

`window_width`
- Default: `1280`
- Startup window width in pixels before a window size has been saved
- Group: `WINDOW`

`window_height`
- Default: `820`
- Startup window height in pixels before a window size has been saved
- Group: `WINDOW`

`inspector_height`
- Default: `280`
- Remembered height in pixels of the developer inspector panel
- Group: `UI`

## Keybindings

`keybind`
- Default: built-in platform defaults
- Customize shortcuts for tabs, panes, and app commands
- Group: `KEYBINDS`

## Tasks

Tasks are configured with repeatable root keys using the pattern `task.<name>.<field>`.

Supported fields:

- `task.<name>.command` (required): shell command to run in a new tab
- `task.<name>.layout` (optional): only show the task when that saved layout is active
- `task.<name>.working_dir` (optional): working directory for the launched tab
- `task.<name>.keybind` (optional): custom trigger that runs this task directly

Example:

```txt
task.build.command = cargo build
task.build.working_dir = crates/cli
task.build.keybind = secondary-shift-b
task.dev_server.layout = dashboard
task.dev_server.command = cargo run
```

## Colors

Use `[colors]` to override theme colors with `#RRGGBB` values.

`foreground`
- Aliases: `fg`
- Default text color

`background`
- Aliases: `bg`
- Terminal background color

`cursor`
- Cursor color

`black`
- Aliases: `color0`
- ANSI black

`red`
- Aliases: `color1`
- ANSI red

`green`
- Aliases: `color2`
- ANSI green

`yellow`
- Aliases: `color3`
- ANSI yellow

`blue`
- Aliases: `color4`
- ANSI blue

`magenta`
- Aliases: `color5`
- ANSI magenta

`cyan`
- Aliases: `color6`
- ANSI cyan

`white`
- Aliases: `color7`
- ANSI white

`bright_black`
- Aliases: `brightblack`, `color8`
- ANSI bright black

`bright_red`
- Aliases: `brightred`, `color9`
- ANSI bright red

`bright_green`
- Aliases: `brightgreen`, `color10`
- ANSI bright green

`bright_yellow`
- Aliases: `brightyellow`, `color11`
- ANSI bright yellow

`bright_blue`
- Aliases: `brightblue`, `color12`
- ANSI bright blue

`bright_magenta`
- Aliases: `brightmagenta`, `color13`
- ANSI bright magenta

`bright_cyan`
- Aliases: `brightcyan`, `color14`
- ANSI bright cyan

`bright_white`
- Aliases: `brightwhite`, `color15`
- ANSI bright white

