# Using Termy

[Build and run](BUILDING.md) · [Shortcuts](SHORTCUTS.md) · [Configuration](CONFIGURATION.md)

Termy opens your login shell unless you’ve chosen another one in `config.toml`.
Each pane runs its own shell. Exiting it closes the pane, then the tab or
window if it was the last pane.

## Tabs and splits

Open a tab with **⌘T** on macOS or **Ctrl+Shift+T** elsewhere. To keep a
server running beside your editor, split right with **⌘D** or **Ctrl+Shift+D**.
Click a pane to focus it and drag the divider to resize it. **⌘⇧Enter** or
**Ctrl+Shift+Enter** zooms the focused pane; press again to restore the split.

- Drag a tab to reorder it. Esc cancels a drag.
- Double-click a tab to rename it. Enter saves, Esc cancels, and an empty
  name restores the automatic title.
- Background tabs keep running. Termy asks before closing a pane with a
  foreground job. Use `warn_on_quit` under `[general]` to ask on every quit.

## Shell integration

Termy sets up Bash (3.2 or later), Zsh and fish without editing your dotfiles.
The shell reports its directory, prompts, commands and exit statuses. New
tabs and panes start in the directory the focused shell last reported.

To copy the last command’s output without its prompt, press **⌘⇧A** or
**Ctrl+Shift+G**, then copy. To jump between prompts, use **⌘↑** and **⌘↓**
or **Ctrl+Shift+Z** and **Ctrl+Shift+X**. A shell that enables prompt clicks
also lets you place its cursor by clicking the command line.

The [integration scripts](../crates/engine/shell-integration) are cached
under `~/.cache/termy` or `~/Library/Caches/termy` on macOS. Other shells can
report the same information using [OSC 7 and OSC 133](PROTOCOLS.md#osc).

## Search and selection

**⌘F** or **Ctrl+Shift+F** searches the focused pane’s scrollback. Type or
paste a query. Search ignores case unless the query contains an uppercase
letter. Use the `Aa` control to require an exact case match or `.*` to use a
regular expression. Enter or ↑ goes to an older match; Shift+Enter or ↓
goes to a newer one. Esc closes search.

Drag to select, double-click for a word or triple-click for a line. Drag
past the top or bottom to scroll. If an app handles the mouse, hold Shift
to select unless the app also requested Shift. The wheel scrolls history,
sends arrow keys on the alternate screen, or goes to the program if it
handles mouse events.

Hold ⌘ or Ctrl and click a link, URL or existing file path. Relative paths
use the shell’s directory. [Configure an editor](CONFIGURATION.md#links)
to jump to a line. Drop files or folders onto a pane to insert their quoted paths.

## Progress and notifications

Programs that report progress get a bar on their tab and, where supported,
on the Dock or taskbar. It disappears after 15 seconds without an update.
Program status marks a tab yellow when it needs input, red after an error
and green when work finishes in a background tab.

A bell flashes the focused pane. Notifications mark unattended tabs until
you visit them. When the window is in the background, supported desktops
also show system notifications. Click one to return to the originating pane.
On macOS, use the installed app for Notification Center.

See [desktop protocol permissions](DESKTOP-PROTOCOLS.md) for clipboard prompts,
logging and window requests. The [protocol reference](PROTOCOLS.md) lists
the sequences the engine understands.

## Right-to-left text

Termy lays out bidirectional text by paragraph. The display reorders letters
and mirrors brackets, while copied text keeps its logical order. In Vim use
`:set termbidi` to leave shaping to the terminal. Programs can choose a
paragraph direction or handle reordering themselves. See the
[bidirectional layout notes](../ARCHITECTURE.md#bidi).

## Launch options

With `termy` on your `PATH`, a second launch opens a new window in the
running app. Windows remember their position and maximized or full-screen
state. If a display is missing, the window moves to the main display.

| Command | Result |
| --- | --- |
| `termy --new-tab` | Open a tab in the front window. |
| `termy --working-directory DIR` or `termy DIR` | Start in a directory. |
| `termy -e PROGRAM ARGS` | Run a program instead of the shell. |

Where the `termy://` scheme is registered, `termy://new?dir=/path` opens
a tab and `termy://window?dir=/path` opens a window. Termy asks before
typing a command supplied with `&cmd=` into the shell.

The `set_default_terminal` action registers the installed macOS app for
scripts and links. On Linux it puts Termy first in the `xdg-terminal-exec`
list and shows Debian’s `update-alternatives` command. Windows restricts
the default to installed console hosts.

## Updates and crash reports

Termy uses the system’s `curl` to check GitHub for updates at most once a
day by default. It never installs an update itself. Dismiss the notice to
skip that release, or bind `check_for_updates` to check manually.

After a crash, the next launch offers to open `crash.log`. Look in
`~/Library/Logs/Termy` on macOS, `$XDG_STATE_HOME/termy` (usually
`~/.local/state/termy`) on Linux or `%LOCALAPPDATA%\Termy\Logs` on Windows.
