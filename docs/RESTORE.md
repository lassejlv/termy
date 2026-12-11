# Restore windows and tabs

Add this to `config.toml` and restart Termy:

```toml
[general]
native_tab_persistence = true
```

The default is `false`. If you already have a `[general]` section, put the setting there. The old `config.txt` setting of the same name migrates automatically. If you migrated earlier, uncomment the setting and remove the `not supported yet:` prefix.

Use **Quit** (⌘Q or Ctrl+Shift+Q) with the windows you want to keep open. Closing a window, even the last one, discards it. The next plain launch restores the windows, tab order, manual tab names, split positions, active tabs and panes, pane zoom and manual font sizes. Each pane starts a **fresh local shell** using your current configuration. Termy uses the shell's last local folder if known and still available.

Termy doesn't keep programs running, store terminal contents or replay commands. A launch with a folder, program, URL or `--new-tab` skips restore and leaves the saved layout alone. Later launches handed to a running instance don't load it again.

## Saved data

The file contains names and paths in plain text. Don't put secrets in tab names. To discard the layout before opening Termy, delete this file:

| Platform | File |
| --- | --- |
| Linux | `$XDG_STATE_HOME/termy/restore/layout` or `~/.local/state/termy/restore/layout` |
| macOS | `~/Library/Application Support/Termy/restore/layout` |
| Windows | `%LOCALAPPDATA%\Termy\restore\layout` |

Termy saves on quit, not continuously. It consumes the file before starting shells so a startup crash won't keep loading the same layout. It skips malformed layouts, files older than 30 days and layouts over 8 windows, 64 panes total, 16 split levels or 256 KiB.
