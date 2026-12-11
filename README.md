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

## Install

Release packages come from `scripts/package-*.sh` ([docs/RELEASING.md](docs/RELEASING.md)):

- **Debian, Ubuntu** (22.04 and later): `sudo apt install ./termy_X.Y.Z_amd64.deb`.
- **Any Linux**: `tar -xzf termy-X.Y.Z-linux-x86_64.tar.gz && termy-X.Y.Z-linux-x86_64/install.sh`
  installs to `~/.local` (`--prefix DIR` elsewhere, `--uninstall` to remove), or run
  `Termy-X.Y.Z-x86_64.AppImage` directly. Drawing needs a Vulkan driver or EGL; window
  libraries (xkbcommon, Wayland or X11) are loaded at run time and every desktop has them.
- **macOS** 13 and later: open `Termy-X.Y.Z-macos-universal.dmg` and drag Termy to Applications.
- **Windows**: unzip `Termy-X.Y.Z-windows-x64.zip`, or run the setup when one is published.

From source: `cargo build --profile dist -p termy` gives the same binary as the packages
(`target/dist/termy`); `--release` builds twice as fast for development.

## The app

`termy` opens a window running `shell.program` from the config, else your login shell; the window closes when its shell exits, and the app when the last window closes. Settings come from `$XDG_CONFIG_HOME/termy/config.toml` (else `~/.config/termy/config.toml`). Every setting is optional. ⌘, (Ctrl+, on Linux and Windows) opens the file as text, creating it empty if missing: in the default text editor on macOS (`open -t`), Notepad on Windows, and through `xdg-open` on Linux, which falls back to `$VISUAL`, `$EDITOR` or `vi` in a new tab. Saving applies it. There is no settings window and no command palette.

**Live config.** The file is watched (inotify on Linux, kqueue on macOS) and every window applies a change at once: font, size and line height, padding, theme, cursor and keybindings. A file that no longer parses keeps the config in use; problems show as a one-line notice along the bottom of the window for a few seconds (and on stderr at startup). Scrollback and shell apply to new windows.

**Translucency.** The window is opaque unless configured. `[window] translucent = true` (or the previous Termy's `blur = true`, `background_blur`) blurs the desktop behind the window under a frost of the theme's background: macOS vibrancy, Windows 11 Acrylic, or the Wayland compositor's blur (KWin, Mutter 51+, Hyprland, niri, COSMIC). The frost is 30% of the background over the tinted macOS and Windows materials and 50% over Wayland's untinted blur; `opacity` below 1 sets it instead. Where nothing blurs (X11, older Windows, Wayland compositors without the blur protocol, the system's reduce-transparency setting), or with `translucent = false` (the default), the window is solid unless `opacity` is below 1, which makes it see-through without blur. The window takes the theme's light or dark appearance, so the material matches it (with a light and a dark theme, the system's). Changes apply at once.

**Icons and symbols.** Box drawing (diagonals ╱ ╲ ╳ corner to corner), blocks, braille in runs of three cells or more (graphs and plots join up; a one- or two-cell spinner keeps the font's dots), sextants, powerline separators and the marks agent TUIs use (Claude Code's ⏺ ⎿ ⏵⏵ ⏸) are drawn by termy, so they line up and take the program's colours with any font. Nerd Font icons (the Private Use Area) come from the configured font when it has them, else from Symbols Nerd Font Mono 3.5.1, which termy bundles ([license](crates/app/assets/SymbolsNerdFontMono-LICENSE.txt)). The bundled font adds 2.6 MB to the binary and is registered at startup in place of Rune's built-in Inter, which the window doesn't use; `[font] builtin_symbols = false` turns it off (read at startup). An icon followed by a blank cell draws over both, as kitty and Ghostty do.

**Coming from Termy's previous version.** On first start, when `config.toml` doesn't exist but the old `config.txt` does (same folder; `%APPDATA%\termy` on Windows), Termy writes `config.toml` from it and leaves `config.txt` untouched. Every old key has a place; the file's header lists anything that couldn't be carried over (unknown keys, keybind actions and key sequences without an equivalent, tasks). Old theme names (`termy`, `termy-light`, the iTerm2 collection, `shell-decide`) keep their exact colors.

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
| `shell`, `windows_shell`, `working_dir`, `working_dir_fallback`, `term`, `colorterm`, `term_program`, `shell_integration_enabled` | `[shell] program`, `windows_shell`, `working_dir`, `working_dir_fallback`, `term`, `colorterm`, `term_program`, `integration` | works |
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

**Themes.** `[theme] name` picks a built-in theme, in any spelling: Termy's `termy` and `termy-light`, the 818 themes of [iTerm2-Color-Schemes](https://github.com/mbadolato/iTerm2-Color-Schemes) (`dracula`, `nord`, `gruvbox-dark`, ...) and `tokyo-night`, `one-dark`, `monokai`, `palenight`, `solarized-light`, `catppuccin-latte`. `name = { light = "catppuccin-latte", dark = "tokyo-night" }` follows the system's light or dark appearance. The other `[theme]` keys (`foreground`, `background`, `cursor`, `selection`, `palette`) override the theme's colors.

**Keybindings.** `[keybindings]` maps chords to actions, e.g. `"ctrl+shift+t" = "new_window"`, and `"ctrl+=" = "none"` gives a chord back to the application. The defaults:

| Action | macOS | Linux |
| --- | --- | --- |
| `copy` the selection | ⌘C | Ctrl+Shift+C |
| `paste` | ⌘V | Ctrl+Shift+V, Shift+Insert (and middle click: the primary selection) |
| `new_window` in the shell's directory (OSC 7) | ⌘N | Ctrl+Shift+N |
| `font_size_up` / `font_size_down` / `font_size_reset` of the focused pane (its grid reflows; the window and the other panes keep theirs; a configured size change keeps the zoom) | ⌘= / ⌘- / ⌘0 | Ctrl+= / Ctrl+- / Ctrl+0 |
| `search` the scrollback | ⌘F | Ctrl+Shift+F |
| `scroll_page_up` / `scroll_page_down` | Shift+PageUp / PageDown | same |
| `scroll_to_top` / `scroll_to_bottom` | ⌘Home / ⌘End | Ctrl+Shift+Home / End |
| `scroll_to_prompt_prev` / `scroll_to_prompt_next` (OSC 133) | ⌘↑ / ⌘↓ | Ctrl+Shift+Z / X |
| `select_last_output` of the newest command (OSC 133) | ⌘⇧A | Ctrl+Shift+G |
| `select_all` of the scrollback and the screen | ⌘A | Ctrl+Shift+A |
| `search_next` / `search_previous` / `toggle_search_case_sensitive` / `toggle_search_regex` / `close_search` (only while the find panel is open; otherwise the chord reaches the terminal) | ⌘G / ⌘⇧G / ⌘⌥C / ⌘⌥R / Esc | F3 / Shift+F3 / Ctrl+Shift+Alt+C / Ctrl+Shift+Alt+R / Esc |
| `clear_screen`: the scrollback and the screen but for the cursor's line (at a prompt, the whole prompt), which moves to the top; on the alternate screen only the scrollback | ⌘K | Ctrl+Shift+K (bare Ctrl+K stays the shell's kill-line) |
| `clear_scrollback` alone | ⌘⌥K | Ctrl+Shift+Alt+K |
| `new_tab` in the shell's directory | ⌘T | Ctrl+Shift+T |
| `close_pane` (its tab with the last pane, the window with the last tab) | ⌘W | Ctrl+Shift+W |
| `close_tab` | ⌘⌥W | Ctrl+Shift+Alt+W |
| `next_tab` / `prev_tab` | ⌘⇧] / ⌘⇧[, Ctrl+Tab / Ctrl+Shift+Tab | Ctrl+Tab / Ctrl+Shift+Tab, Ctrl+PageDown / PageUp |
| `move_tab_left` / `move_tab_right` | ⌘⇧← / ⌘⇧→ | Ctrl+Shift+PageUp / PageDown |
| `select_tab_1` … `select_tab_9` (9 is the last tab) | ⌘1 … ⌘9 | Alt+1 … Alt+9 |
| `rename_tab` in its place in the tab row (also a double click on the tab; Enter or a click away keeps the name, Esc drops the edit, an empty name gives back the automatic title) | ⌘⇧I | Ctrl+Shift+Alt+I |
| `toggle_tab_bar_visibility`, over `[window] tab_bar` until that setting changes | ⌘⇧T | Ctrl+Shift+Alt+T |
| `split_right` / `split_down` | ⌘D / ⌘⇧D | Ctrl+Shift+D or Ctrl+Shift+O / Ctrl+Shift+E or Ctrl+Shift+Alt+D |
| `focus_pane_left` / `right` / `up` / `down` | ⌘⌥ arrows | Ctrl+Alt+arrows |
| `focus_pane_next` / `focus_pane_previous` in layout order, wrapping round | ⌘] / ⌘[ | Ctrl+Shift+] / Ctrl+Shift+[ |
| `focus_pane_1` … `focus_pane_9` in layout order (9 is the last pane) | ⌘⌥1 … ⌘⌥9 | Ctrl+Shift+1 … Ctrl+Shift+9 |
| `resize_pane_left` / `right` / `up` / `down` (four cells) | ⌘⌃ arrows | Ctrl+Shift+Alt+arrows |
| `equalize_panes` | ⌘⌃= | Ctrl+Shift+Alt+= |
| `zoom_pane` (the focused pane alone, and back) | ⌘⇧Enter | Ctrl+Shift+Enter |
| `open_config` in the system's text editor | ⌘, | Ctrl+, |
| `quit` (asks first where a program runs, or always with `warn_on_quit`) | ⌘Q | Ctrl+Shift+Q |
| `minimize_window` | ⌘M | none |
| `restart_app`, `switch_theme` (a searchable list; ↑↓ preview, Enter writes `[theme] name`, Esc puts the theme back), `prettify_config` (this file canonically formatted, comments kept), `app_info`, `check_for_updates`, `view_release_notes`, `browse_release_notes`, `set_default_terminal` | none | none |

`secondary` in a chord is ⌘ on macOS and Ctrl elsewhere: `"secondary+shift+t" = "new_tab"` binds both.

Scrolling and prompt actions act on the main screen; full-screen programs get those keys. The find panel floats in the top right corner of the focused pane and takes the keyboard while open. Its query is a real text field: select all, copy, cut, paste, undo and word movement act on the field (⌘A and Ctrl+Shift+A select its text, not the terminal), and only Esc, Enter, Shift+Enter, ↑/↓ and the window's own chords (tabs, panes, windows, font size) pass through. type or paste to search (case-insensitive unless the text has a capital, or always case-sensitive with the Aa toggle; a regular expression with the .* toggle, which says "Not a pattern" while it isn't one), Enter or ↑ (or the up chevron) for the next older match, Shift+Enter or ↓ for the next newer one, Esc or × to close. Matches on screen get a soft fill, the current one a strong one, and the panel says which match is current out of how many. On macOS the panel is the window's material under a light frost; elsewhere the theme's surface, raised by a soft shadow.

**Tabs and panes.** Each tab and each pane runs its own shell, new ones in the directory the focused shell last reported (OSC 7). With one tab there is no tab bar (`[window] tab_bar = "auto"`; `"always"` shows it with one tab too, `"never"` never). On macOS the window then keeps a plain titlebar with its title centred, and from the second tab on the tab row is the titlebar, beside the traffic lights: equal-width tabs with centred titles, the current one a subtle raised fill, a close button on hover, and a new-tab button at the end, flush on the terminal with no line between. A tab can be dragged along the row to a new place (it follows the pointer past a 4 pt slop, stops at the ends, and Esc puts it back; a press without a drag just shows it), as `move_tab_left` / `move_tab_right` do from the keyboard. Its empty space moves the window (a double click zooms it as System Settings says), and the panes always start below it, so nothing of the terminal is drawn under the window's buttons, in full screen too. Windows, and Linux where the compositor draws no frame, get the same row with the window's buttons at its end; under a frame the system draws, the tab row sits below the system titlebar. The tab row's icons are [Lunicons](https://lunicons.app) (outline), vendored in `crates/app/assets/icons`. Tab titles follow `[tabs]`: by default an OSC 0/2 title starting with `termy:tab:` names the tab; under shell integration the tab shows the directory at the prompt (`tab_title_prompt_format`, `{cwd}`) and the command while it runs (`tab_title_command_format`, `{command}`); otherwise the program's title, else `tab_title_fallback`. `tab_close_visibility` shows a tab's close button on hover (default), on the current tab too, or always; `tab_width_mode` gives every tab an equal share (`uniform`, default), fits each to its title (`stable`), or fits the current tab and keeps the others compact (`active_grow`; `active_grow_sticky` keeps a tab wide once it has been current). Panes split right or down, share their tab by a ratio that a drag on the divider or the resize keys move, and with several panes on screen the ones without the keyboard step back as Termy's previous `[window] pane_focus_effect` styles did: `soft_spotlight` (default) moves their text towards the background, `cinematic` further and drains their colour, `minimal` only slightly, `off` not at all, scaled by `pane_focus_strength` (0 to 2, 0.6 by default). A click focuses a pane. Closing a pane, a tab or the window first asks when a program other than the shell is running there (the pty's foreground process group, named from `/proc` on Linux and `proc_name` on macOS); the shell exiting closes its pane without asking. Panes in other tabs keep running but aren't drawn until their tab shows.

**Mouse.** Drag selects (past the top or bottom edge to scroll); double-click a word, triple-click a line; Shift+drag when an application uses the mouse, unless it asked for Shift too (XTSHIFTESCAPE). `[selection] copy_on_select` copies each selection as it is made, silently: copying never shows a toast. Ctrl+click (⌘+click) opens an OSC 8 link. Holding Ctrl (⌘) also underlines the URL or file path under the pointer in plain output (`src/main.rs:12:5`, `src/index.ts(12,5)`, `~/notes.md`, relative paths resolved against the shell's directory, only paths that exist), and clicking opens it: URLs in the browser, directories in the file manager, files in the system's app for them, or with `[links] file_opener = "editor"` in `editor` (`code -g {path}:{line}:{col}`) or `$VISUAL`/`$EDITOR` in a new tab at the line. `[links] open_modifier` picks the key; `detect_urls` and `detect_paths` turn it off. The wheel scrolls history `[mouse] scroll_multiplier` lines a notch (3), sends cursor keys on the alternate screen (alternate scroll, 1007, which a program can turn off), or reaches an application reading the mouse, sideways scrolling and the back and forward buttons included, at cell or pixel (1016) positions. Programs that ask (mode 2031) hear when the theme turns dark or light.

**Shell integration.** bash (3.2 and later), zsh and fish are set up automatically, without editing any dotfile: they mark prompts, input and command output with OSC 133 (with each command's exit status), report their directory with OSC 7, and set the window title. That powers prompt jumps, output selection, and new windows opening in the shell's directory. Closing a pane, tab or window doesn't ask while the shell is at its prompt, even nested or over ssh when that shell marks its commands too (OSC 133 C and D; otherwise the foreground process decides). A plain click on the prompt's command line moves the shell's cursor there when the shell asks for clicks (`click_events=1` on OSC 133;A), and a running command's tab shows the command line the shell sent (`cmdline` on OSC 133;C). Your own startup files, `PROMPT_COMMAND`, precmd hooks and prompt themes (starship, oh-my-zsh, powerlevel10k) keep working: zsh gets a `ZDOTDIR` shim that runs your `.zshenv` and hands back your `ZDOTDIR`, bash starts in posix mode with `ENV` naming a script that turns posix mode back off and reads the files bash would have read, and fish loads a `vendor_conf.d` script through `XDG_DATA_DIRS`. The scripts live in [crates/engine/shell-integration](crates/engine/shell-integration) and are written to `~/.cache/termy` (`~/Library/Caches/termy` on macOS). `[shell] integration = "none"` turns it off; `integration_cwd` and `integration_title` turn off parts. Other shells can send the same sequences themselves.

**Programs reporting their work.** A progress report (OSC 9;4, as `winget`, `systemd` and many build tools send) draws a bar along its tab and sets the window's taskbar progress (Windows, and Linux docks that read Unity's launcher API), until it ends or 15 s pass without another; `[window] progress_indicator = false` turns both off. Program status (OSC 7501, the [Program Status Protocol](https://www.superlogical.com/rex/docs/build/program-status)) marks a tab yellow while a program in it is blocked on you, red after an error and green when it finished in a tab you aren't looking at; programs blocked on you are counted on the taskbar button (the Dock icon on macOS), and while the window is in the background a program that newly needs you, or failed, makes it ask for attention, at most every 10 s per pane. Nothing shows in the window. A program can set the pointer's shape over its pane (OSC 22), and the colors of the selection and of the text under the cursor (OSC 17, 19, 12 and kitty's OSC 21) along with the rest of the palette.

**Notifications.** A program asking for attention (OSC 9, OSC 777 and kitty's OSC 99 notifications, the bell) never shows anything in the window: the tab it came from gets a dot until it is viewed, unless it is the tab being looked at in a focused window, and a window in the background asks the system for attention (the Dock bounces, the taskbar flashes). With one tab, and so no tab bar, nothing shows. An OSC 99 notification honours its occasion (always, or only in the background) and its program can close it. A bell in the pane being looked at tints the window for a moment. The small notice at the bottom of the window is only for a problem with the config file (with a red dot); it is a raised surface with a soft shadow and no border.

**Clipboard access.** OSC 52 reads and writes text. OSC 5522 also supports multiple MIME types and aliases. `[clipboard] write = "allow"` (the default) or `"deny"`; `read = "ask"` (the default), `"allow"` or `"deny"`. The native question names the tab by number, never by its program-controlled title. A request that needs consent while another question is open is denied. Changing the read policy revokes pending requests. The primary selection is available where the desktop supports it. With mode 5522 enabled, a paste advertises formats and grants a single-use, 30-second read instead of also typing the pasted data.

**Program-controlled appearance.** A pane can report its badge (OSC 1337), tab tint (OSC 6), indicator and title colours (OSC 21337), or request its own font (OSC 50; turn off with `[security] allow_font_change = false`). Shell title formats also accept `{remote_host}`, `{user.git.branch}` or other `{user.NAME}` variables, `{context}` for the current OSC 3008 environment and `{app_id}` for OSC 176. These are labels supplied by the program, not proof of identity. They never change Termy's system application ID.

**Output logs.** Off by default. With `[security] allow_log_file = true`, DEC private mode 46 starts or stops logging raw PTY output, which can include sensitive text and escape sequences. OSC 46 rotates an active log; Termy ignores the supplied path and always creates a new file in `~/Library/Logs/Termy` on macOS, `$XDG_STATE_HOME/termy` (normally `~/.local/state/termy`) on Linux, or `%LOCALAPPDATA%\Termy\Logs` on Windows. Each pane can create up to 32 files of up to 64 MiB each. Logging stops if the writer falls behind. Requests take effect when the app handles them, not at a byte boundary within the PTY read.

**Right-to-left text.** Hebrew, Arabic and other right-to-left text is laid out for display with the Unicode bidirectional algorithm (UAX #9, Unicode 17.0), following [BiDi in Terminal Emulators](https://terminal-wg.pages.freedesktop.org/bidi/): `cat`ting a file shows it readable, a paragraph (soft-wrapped rows joined) at a time, while the text itself, the cursor and selections stay in logical order. Paragraphs are left-to-right unless a program asks for right-to-left (SCP, `CSI 2 SP k`) or autodetection (DECSET 2501); BDSM reset (`CSI 8 l`) gives programs that do their own BiDi explicit mode. Full-screen programs such as `less` get the same treatment as `cat`; in Vim, `:set termbidi` stops it shaping Arabic itself. `[terminal] bidi = "off"` turns it off. Arabic, Syriac, N'Ko and the other joining scripts are shaped a word at a time, so their letters join; brackets mirror; the cursor, clicks and selections land on the character drawn there. A paragraph keeps the direction it was printed with: `printf '\e[2 kשלום\n\e[0 k'` stays right-aligned.

While the window is in the background, OSC 9, OSC 777 and OSC 99 notifications (and an OSC 7501 program that turns blocked or failed) are also system notifications: Notification Center on macOS (from the installed Termy.app), toasts on Windows, the desktop's notification server on Linux. Clicking one brings the window forward on the program's tab and pane; OSC 99 buttons show and report back. OSC 9;4 progress shows on the tab, as a bar over the Dock icon, on the taskbar button on Windows and on Linux docks that read Unity's LauncherEntry (GNOME's Dash to Dock, KDE, Plank). A program may resize the window (DECCOLM 80/132, XTWINOPS 8) only after turning on DEC mode 40, and only when the new window fits on the display; otherwise the request is undone. A program may resize the window (DECCOLM 80/132, XTWINOPS 8) only after turning on DEC mode 40, and only when the new window fits on the display; otherwise the request is undone.

**Windows and launches.** Each window reopens where it was, maximized or full screen as it was (checked against the displays there are: a window left on a monitor that's gone moves to the main one). Launching Termy again while it runs opens a window in the running Termy (`--new-tab` a tab, `--working-directory DIR` or a folder argument a place, `-e PROGRAM ARGS` a program in place of the shell). `termy://new?dir=/path` opens a tab, `termy://window?dir=/path` a window; a `&cmd=` command is shown in a native dialog and typed into the new shell only if you agree. Dropping files or folders on a pane types their paths, quoted for the shell. Holding the link modifier over a link shows where it goes. `set_default_terminal` makes Termy the terminal scripts and `termy://` links open in (macOS, from the installed app; on Linux it puts Termy first in `xdg-terminal-exec`'s list and gives the `update-alternatives` command for Debian's `x-terminal-emulator`; Windows only lets installed console hosts be the default). If Termy crashes, a report with a backtrace goes to `~/Library/Logs/Termy/crash.log` (`~/.local/state/termy/crash.log` on Linux, `%LOCALAPPDATA%\Termy\Logs` on Windows) and the next launch offers to open it.

**Updates.** With `[general] auto_update` (on by default) Termy asks GitHub once a day whether a newer release is out, using the system's `curl`, and shows a small notice with its release notes and a download for your platform; closing it skips that release. `check_for_updates` asks now. Termy never installs anything itself.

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

## Verifying on a Mac

`scripts/verify-macos.sh` checks the toolchain, builds the release app (with tooling) and `libtermy`, runs `cargo test --workspace`, and runs the platform tests (pty and kqueue exit detection, config watching, shell integration with the Mac's zsh and bash 3.2). It then renders every scene in light and dark, opens a real window whose shell a script types into, and asks CoreText which font each tricky glyph (⏺ ⎿, CJK, emoji, Nerd Font icons) falls back to. Everything lands in one `termy-macos-report-<date>.tar.gz` to send back. It needs no sudo, installs nothing and writes only under a new temporary directory; `--quick` skips the full test run and `--no-window` skips the window. The same script runs on Linux as a dry run.
