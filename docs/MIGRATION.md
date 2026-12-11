# Migrate from the previous Termy

If `config.toml` doesn't exist but the old `config.txt` does (same folder; `%APPDATA%\termy` on Windows), Termy writes `config.toml` from it and leaves `config.txt` untouched. Every old key has a place; the file's header lists anything that couldn't be carried over (unknown keys, keybind actions and key sequences without an equivalent, tasks). Old theme names (`termy`, `termy-light`, the iTerm2 collection, `shell-decide`) keep their exact colors.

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
| `native_tab_persistence` | `[general]`, off by default | [restores the layout](RESTORE.md) with fresh local shells after Quit |
| `show_debug_overlay`, `auto_update` | `[general]` | works: frames a second, frame time, CPU and memory in the top right corner; a daily check for a newer release |
| `tab_title_*` (7), `tab_close_visibility`, `tab_width_mode` | `[tabs]`, same names | works; `manual` uses a tab's own name |
| `tab_switch_modifier_hints` | `[tabs]` | works: holding the `select_tab_1` modifiers (⌘, Alt on Linux) numbers the tabs |
| `tab_bar_position`, `tab_style`, `sidebar_enabled`, `sidebar_width` | `[tabs]`, same names | read; app wiring pending |
| `keybind = trigger=action`, `keybind = clear` | `[keybindings] "chord" = "action"`, `clear = true` | works for actions that exist (others listed in the header) |
| `simple_mode` | none | always on: no settings window or command palette; Cmd/Ctrl+, opens the file |
| `multiplexer_enabled`, `tmux_*` (6), `native_buffer_persistence`, `native_layout_autosave`, `onboarding_complete`, `command_palette_show_keybinds`, `inspector_height`, `app_icon`, `task.*` | `[general]` (kept as comments), `[tasks]` | not supported yet: parse and warn |
