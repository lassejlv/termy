# Keyboard shortcuts

These are the defaults. To change one, use its action name in the
[`[keybindings]` section](CONFIGURATION.md#example). On macOS, ⌘ is Command,
⌥ Option, ⌃ Control and ⇧ Shift.

## Windows and tabs

| Action | macOS | Linux and Windows |
| --- | --- | --- |
| `open_config` | ⌘, | Ctrl+, |
| `new_window` | ⌘N | Ctrl+Shift+N |
| `new_tab` | ⌘T | Ctrl+Shift+T |
| `close_pane` | ⌘W | Ctrl+Shift+W |
| `close_tab` | ⌘⌥W | Ctrl+Shift+Alt+W |
| `next_tab` | ⌘⇧] or Ctrl+Tab | Ctrl+Tab or Ctrl+PageDown |
| `prev_tab` | ⌘⇧[ or Ctrl+Shift+Tab | Ctrl+Shift+Tab or Ctrl+PageUp |
| `move_tab_left` / `move_tab_right` | ⌘⇧← / ⌘⇧→ | Ctrl+Shift+PageUp / Ctrl+Shift+PageDown |
| `select_tab_1` … `select_tab_9` | ⌘1 … ⌘9 | Alt+1 … Alt+9 |
| `rename_tab` | ⌘⇧I | Ctrl+Shift+Alt+I |
| `toggle_tab_bar_visibility` | ⌘⇧T | Ctrl+Shift+Alt+T |
| `minimize_window` | ⌘M | Unbound |
| `quit` | ⌘Q | Ctrl+Shift+Q |

Tab 9 means the last tab. Closing the last pane closes its tab.
Toggling the tab bar overrides `window.tab_bar` until the setting changes.

## Panes and font size

| Action | macOS | Linux and Windows |
| --- | --- | --- |
| `split_right` | ⌘D | Ctrl+Shift+D or Ctrl+Shift+O |
| `split_down` | ⌘⇧D | Ctrl+Shift+E or Ctrl+Shift+Alt+D |
| `focus_pane_left`, `focus_pane_right`, `focus_pane_up`, `focus_pane_down` | ⌘⌥ + arrow | Ctrl+Alt + arrow |
| `focus_pane_next` / `focus_pane_previous` | ⌘] or ⌘O / ⌘[ | Ctrl+Shift+] / Ctrl+Shift+[ |
| `focus_pane_1` … `focus_pane_9` | ⌘⌥1 … ⌘⌥9 | Ctrl+Shift+1 … Ctrl+Shift+9 |
| `resize_pane_left`, `resize_pane_right`, `resize_pane_up`, `resize_pane_down` | ⌘⌃ or ⌘⌥⇧ + arrow | Ctrl+Shift+Alt + arrow |
| `equalize_panes` | ⌘⌃= | Ctrl+Shift+Alt+= |
| `zoom_pane` | ⌘⇧Enter or ⌘Enter | Ctrl+Shift+Enter |
| `font_size_up` / `font_size_down` | ⌘= / ⌘- | Ctrl+= / Ctrl+- |
| `font_size_reset` | ⌘0 | Ctrl+0 |

Pane numbers follow layout order; 9 means the last pane. Resize moves the
divider four cells. Font size changes affect only the focused pane.

## Selection and scrollback

| Action | macOS | Linux and Windows |
| --- | --- | --- |
| `copy` | ⌘C | Ctrl+Shift+C |
| `paste` | ⌘V | Ctrl+Shift+V or Shift+Insert |
| `select_all` | ⌘A | Ctrl+Shift+A |
| `select_last_output` | ⌘⇧A | Ctrl+Shift+G |
| `scroll_to_prompt_prev` / `scroll_to_prompt_next` | ⌘↑ / ⌘↓ | Ctrl+Shift+Z / Ctrl+Shift+X |
| `scroll_page_up` / `scroll_page_down` | Shift+PageUp / Shift+PageDown | Shift+PageUp / Shift+PageDown |
| `scroll_to_top` / `scroll_to_bottom` | ⌘Home / ⌘End | Ctrl+Shift+Home / Ctrl+Shift+End |
| `clear_screen` | ⌘K | Ctrl+Shift+K |
| `clear_scrollback` | ⌘⌥K | Ctrl+Shift+Alt+K |

Prompt jumps and output selection need [shell integration](USAGE.md#shell-integration).
Full-screen programs on the alternate screen receive the scrolling and prompt keys.
`clear_screen` keeps the current line or prompt at the top; on the alternate
screen it only clears history. Middle-click pastes the primary selection
where available.

## Search

| Action | macOS | Linux and Windows |
| --- | --- | --- |
| `search` | ⌘F | Ctrl+Shift+F |
| `search_next` / `search_previous` | ⌘G / ⌘⇧G | F3 / Shift+F3 |
| `toggle_search_case_sensitive` | ⌘⌥C | Ctrl+Shift+Alt+C |
| `toggle_search_regex` | ⌘⌥R | Ctrl+Shift+Alt+R |
| `close_search` | Esc | Esc |

The last four rows apply only while search is open. Copy, paste, undo
and select all then work on the search field.

## Actions without default shortcuts

- `switch_theme` opens a searchable theme list. Use ↑ and ↓ to preview,
  Enter to save or Esc to go back.
- `prettify_config` formats `config.toml` and keeps comments.
- `restart_app`, `app_info`, `check_for_updates`, `view_release_notes`,
  `browse_release_notes` and `set_default_terminal` are also available.
