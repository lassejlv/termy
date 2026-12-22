# Controlling Termy from a shell or agent

The desktop `termy` opens the terminal. `termy ctl` controls the same sessions without opening a window or requiring a display. Both are the same executable; there is no service to install. From a checkout use `target/debug/termy` after `cargo build -p termy`. In the macOS bundle the executable is `/Applications/Termy.app/Contents/MacOS/termy`; on Windows use `termy.exe`.

## Manage the personal server

```sh
termy server start            # no window or shell
termy server status --json    # running, PID, version, mode, sessions, detached and clients
termy server logs             # lifecycle events, not terminal output
termy server logs --follow    # Ctrl+C to leave; no connection to the host
termy server stop             # refuses while any sessions exist
```

`status` reports `auto` or `kept`, the number of sessions (including detached ones), and other connected clients. It succeeds with `running: false` and `mode: null` if no host exists. It also reports the host's `version` and `build` (the size and modification time of the executable it started from). `status`, `logs`, `stop`, help and version never start a server.

**Stopping ends every session, even detached ones.** With sessions present, `stop` exits 1 (`confirmation_required`) without reading stdin. Save your work in **all** sessions, then run `termy server stop --yes` from another terminal to confirm. `stop` with no server exits 3. The existing `termy ctl shutdown` remains unconditional.

Logs contain Unix timestamps, host PIDs, startup mode, session counts and stop reasons only. They start over at 1 MiB. `logs --json` returns `result.text` (empty before the first log). `logs --follow --json` emits one JSON object per batch, including across host restarts. The host continues if logging fails.

## Install the CLI on macOS

Drag Termy to Applications, open it there and choose **Window → Install Termy CLI…**. This links `~/.local/bin/termy` to the running app’s executable. It doesn’t replace another command or edit your shell files. You can run `~/.local/bin/termy ctl ls` immediately.

Check `command -v termy` in your shell. If it finds nothing or points to a different executable, choose **Copy PATH Command** and run the following in zsh or bash:

```sh
export PATH="$HOME/.local/bin:$PATH"
```

To keep the change for new shells, add that line to `~/.zshrc` or your bash profile. In fish, use `fish_add_path --move ~/.local/bin` instead. If `termy` is an alias or function, rename it or use the full path.

Run `termy ctl ls` to check the connection. If you don’t see the window’s sessions, check that the shell uses the same [runtime directory](#local-scope-and-limits) as the app. A shell profile can set `TERMY_RUNTIME_DIR` or `XDG_RUNTIME_DIR` even when Termy opened from Finder has neither.

## Start and reconnect

A normal launch starts or reuses the local server. It reattaches the detached session that most recently lost its windows (or a detached one created later, such as with `ctl session new`), otherwise creates one. Every session starts with one tab, and every tab with one pane running the configured shell. Closing a window or quitting the desktop leaves the PTYs, programs, scrollback, layout and selected panes running. Reopen `termy` to see them again. This is not disk persistence: a server exit or reboot ends the sessions.

An automatically started server stops after 10 seconds with **no sessions and no connected clients**. A detached session still counts. Connecting cancels the countdown; the next time the server is empty it gets another 10 seconds. Even `termy ctl status` connects to a running server, so polling it can keep the server alive.

Run `termy server start` (or `termy ctl start`) to start a server without a window or shell. A server started this way stays running when empty. If a server is already running, either command reuses it without changing its settings or idle behavior.

The existing `termy DIR`, `termy --working-directory DIR`, `termy -e PROGRAM ARG...` and `termy --new-tab` launches still work. A directory or program requests a fresh terminal, not a different command in the shell you left running. A later ordinary launch while Termy runs opens another window the same way: it reattaches the newest detached session, else creates one. With several sessions detached, each launch picks up the next. To reach one directly, find it with `termy ctl ls` and run `termy ctl session switch ID` from a shell in a window, which shows it there.

On Linux and Windows the desktop app quits when its last window closes; the server and its sessions keep running. On macOS it stays in the Dock as Mac apps do: clicking the Dock icon, or pressing **⌘N** with no window open, reattaches the newest detached session. Use `./ctl` or `./server` for relative directories with those names.

### Recover the last workspace

To reopen one layout after the server stops, crashes or the machine restarts, add this to [config.toml](../ARCHITECTURE.md#config). It is **off by default**.

```toml
[general]
restore_workspace = true
```

Open `termy` without arguments. Live sessions always take priority. On an empty server, the first plain launch can reopen the last active desktop session once: tab order, split directions and proportions, selected tab, focused pane in each tab and local folders. Each pane gets a **fresh shell** using the current configuration. This does not save or replay commands, programs, input, output, scrollback, titles, tab names or environment. A folder, `-e`, `--new-tab`, a new-window request or `ctl` never triggers recovery. A newly opened desktop session becomes the one saved.

**macOS:** Termy saves the server order shown by `termy ctl tab list`. Neither dragging a native tab nor moving it with **⌘Shift+←/→** changes that order. The selected tab and its focused pane reopen first, with the other tabs opening in the background. Their positions in the native tab bar can differ from the ones you left.

The server saves changes as you work. On Linux and macOS it checks each pane's own process directory, not the path reported by terminal output. Shell integration's directory reports trigger a check; without reports a `cd` may not be reflected until another layout or focus change, detach or orderly shutdown. Windows uses local drive paths from shell startup only. Missing or unknown folders fall back to your home directory. Closing the last tab of the saved session forgets it; quitting or detaching keeps it. Setting `restore_workspace = false` removes saved state when the server reads the setting (including desktop config reload or server startup).

Paths are private but not encrypted. The file is `$XDG_STATE_HOME/termy/workspace.bin` (default `~/.local/state/termy/workspace.bin`, mode `0600`) or `%LOCALAPPDATA%\Termy\workspace.bin` on Windows. `TERMY_RUNTIME_DIR` overrides get separate files like the server logs. Layouts over 64 panes aren't saved. Invalid state is ignored; if saving fails or a crash interrupts a write, the last completed save may be older.

### Start without a window

To start a session before opening the desktop, or to run a job with no GUI:

```sh
session=$(termy ctl session new build --cwd .)
job=$(termy ctl run -s "$session" --no-focus --wait -- sh -c 'printf "done: %s\n" "$PWD"')
termy ctl capture -p "$job" --history 100
termy ctl pane close "$job"
```

## Targets and focus

`termy ctl ls` shows the whole tree. `*` marks the selected session, tab or pane within its parent. Capture the ID returned by a creation command rather than assuming a number. IDs are stable across renames, layout changes, switches and reattachment, but only for the lifetime of this server. Names are labels, not selectors.

| Selector | Meaning |
| --- | --- |
| `-s s1`, `--session s1` | Session, its selected tab and that tab's focused pane |
| `-t t2`, `--tab t2` | Tab and its focused pane, even if not shown |
| `-p p3`, `--pane p3` | Exactly that pane, even if in another tab or a detached session |
| `--current` | Ignore the caller's pane and use the server's current selection |

Use at most one ID selector. Each child gets `TERMY_SESSION`, `TERMY_TAB` and `TERMY_PANE`. With no explicit ID, a command run inside Termy targets its **calling pane**. From another terminal it targets the current selection. `termy ctl whoami` prints all three IDs. `whoami --current` can differ after a switch.

Creating a session, tab or split normally selects it. `--no-focus` leaves the selection alone (the first session is always selected). Switching a session changes which panes the window displays; if the target is in another window, the windows exchange sessions. A detached server remembers the selected session for the next normal launch. Sending input, waiting and capturing by ID never take focus.

When you start `run` **inside** Termy, the job gets focus while it runs. If it is still selected when it exits, focus returns to your calling pane so you can issue the next command. Its output remains available by ID. `--no-focus` keeps the job in the background throughout.

```sh
right=$(termy ctl split right --percent 45)
lower=$(termy ctl split -p "$right" below --percent 35)
termy ctl resize -p "$lower" 40 --axis vertical
termy ctl focus "$right"
termy ctl send -p "$lower" --enter 'printf "ready:%s\n" "$TERMY_PANE"'
termy ctl wait -p "$lower" "ready:$lower" --timeout-ms 3000
termy ctl capture -p "$lower"
```

## Tabs in the window

Press **⌘T** (**Ctrl+Shift+T** on Linux and Windows) to open a second tab. The tab bar appears and shows the same tabs as `termy ctl tab list` for the window's session. Click **+** to open another tab, click a tab to switch, drag to reorder, or double-click to rename. Enter keeps the name, Escape cancels, and an empty name restores the automatic title. **Ctrl+Tab** and **Ctrl+Shift+Tab** cycle tabs.

**⌘D** (**Ctrl+Shift+D**) splits the focused pane side by side and **⌘Shift+D** (**Ctrl+Shift+E**) one above the other; the new pane gets its own shell in the focused pane's directory and the keyboard. Click a pane, or use **⌘Option+Arrow** (**Ctrl+Alt+Arrow**), **⌘]** / **⌘[** (**Ctrl+Shift+]** / **[**) or **⌘Option+1–9** (**Ctrl+Shift+1–9**), to move the keyboard between panes. Drag a divider, or use the `resize_pane_*` and `equalize_panes` bindings, to resize; every PTY follows. **⌘Shift+Enter** (**Ctrl+Shift+Enter**) zooms the focused pane. **⌘W** (**Ctrl+Shift+W**) closes the focused pane, and the tab with its last pane. The tab's close button or **⌘Option+W** (**Ctrl+Shift+Alt+W**) closes the whole tab, including any splits. Closing a tab ends its programs; closing the **window** detaches instead. Switching sessions remains CLI-only. All panes of the selected tab are visible; the keyboard goes to the focused pane.

On macOS, tabs are native window tabs, as in Terminal.app: each tab is a window of its own in the window's tab group, and the same tab in `termy ctl tab list`. **⌘T** or the tab bar's **+** opens a tab after the current one; **⌘Shift+]** / **[** and **Ctrl+Tab** / **Ctrl+Shift+Tab** step through the group, **⌘1**–**⌘8** show the tab at that place in the bar and **⌘9** the last, and **⌘Shift+←** / **→** move the current tab along the bar. The bar sits in the titlebar beside the window buttons once there are two tabs, its selected tab tinted from the theme; the Window menu shows and hides the tab bar, shows all tabs, merges all windows and moves a tab to a window of its own, and a tab dragged out of the bar becomes a window and can be dragged back. A tab's title is the one the tab bar shows elsewhere, and splits work inside each tab as above. Closing a tab, with its close button, the window's close button or **⌘W** on its last pane, ends its programs (asking first while one other than the shell runs); quitting detaches, and the next launch reopens every tab of the session in one group. `ctl tab new` opens a window for the new tab, `ctl tab switch` brings its window forward, and switching to a detached session opens its tabs as a new group. **⌘Shift+T** shows or hides the native tab bar, as Window → Show Tab Bar does; `tab_bar` doesn't apply, and renaming a tab shows Termy's own bar while you type. Reordering tabs in the native bar leaves `ctl tab list` in its order.

On Linux and Windows, by default, `[window]` uses `tab_bar = "auto"`: the bar and **+** disappear when only one tab remains, even if it has several panes. Use `"always"` to show them with one tab or `"never"` to hide them with any number of tabs. **Ctrl+Shift+Alt+T** toggles visibility in this window.

When reconnecting to a server from before desktop tab controls, you can still open and select tabs, give them ordinary names and close them with confirmation. Wait for a tab to open or close before typing: the older server cannot confirm the destination, so Termy discards input during that transition. Reordering, clearing a name, names starting with `-` and reliable `--new-tab` forwarding to a secondary window need the updated server.

There is no need to restart while working. To upgrade the server, finish and save work in **all** sessions (including detached ones), quit Termy, run `~/.local/bin/termy ctl shutdown` from another terminal, then reopen the updated app. Shutdown ends every session.

## Commands

Run `termy ctl --help` for a compact reference. The following are the arguments after `termy ctl`.

| Command | Effect |
| --- | --- |
| `status` | `running` or `stopped`. JSON includes server PID and engine checkpoint version. |
| `start` | Like `termy server start`: keep a new server running when idle, or reuse the current one unchanged. |
| `ls`, `whoami` | Inspect the full tree or identify the target. |
| `session list`, `tab list`, `pane list` | List sessions, tabs of the target session or panes of the target tab. |
| `session new [NAME]`, `tab new [NAME]` | Start a session or insert a tab after the target tab. Prints the new session or tab ID. |
| `session rename [ID] NAME`, `tab rename [ID] NAME` | Change a label. Quote names with spaces; no control characters, 1–256 UTF-8 bytes. |
| `session switch ID\|next\|prev`, `tab switch ID\|next\|prev` | Select by stable ID or step in list order, wrapping at either end. |
| `split [right\|below\|left\|above] [--percent N]` | Split the target pane. Prints the new pane ID. Defaults to right, 50% for the new pane. |
| `focus ID\|next\|prev\|left\|right\|up\|down` | Select a pane, cycle in layout order, or move to a neighbour. |
| `resize PERCENT [--axis horizontal\|vertical]` | Set the target's side of its nearest matching split to 1–99%. Horizontal changes width, vertical changes height. |
| `run [--split SIDE] [--wait] -- PROGRAM [ARG ...]` | Run a program directly in a new tab or split. Prints its **pane** ID and retains output even after exit. `--wait` waits for exit and returns the child's exit status. |
| `send [--enter] TEXT`, `send [--enter] --stdin` | Write literal UTF-8 text or raw stdin bytes to a PTY, optionally followed by Enter. No interpolation, quoting, shell or paste wrapper is added. |
| `key KEY ...` | Send a sequence of keypresses with the target's terminal modes. Examples: `ctrl+c`, `alt+left`, `shift+tab`, `enter`, `esc`, `space`, `up`, `home`, `pageup`, `backspace`, `delete`, `F4`. |
| `capture [--history N]` | Read the current screen as text, optionally including up to 100,000 preceding rows. Joins soft wraps and omits trailing blank lines. This is not a raw escape log. |
| `wait TEXT [--timeout-ms N]` | Wait for a case-sensitive literal on the screen or in newly produced output. Default 5,000 ms, range 1–3,600,000. A closed target stops the wait; it never moves to another pane. |
| `pane close [ID]`, `tab close [ID]`, `session close [ID]` | **Terminate** the target and all its children, without a prompt. |
| `shutdown` | **Terminate every session** and stop this server. Not needed to close a window. |

Valid `ctl` commands, even `ls`, start a missing server automatically except `status`, `whoami` and `shutdown`. `start` keeps a new one running. A command that needs a target can still fail if no sessions exist. `session new` starts in the invoking directory. Tabs and splits inherit the target's last reported directory (OSC 7), falling back to its starting directory. Use `--cwd DIR` with `new`, `split` or `run` for an explicit directory; relative paths resolve at the caller.

Programs inherit the server's environment plus the shell configuration and Termy IDs. For explicit commands the launcher also supplies its `PATH`, unless overridden by the shell configuration. Other changes in the calling shell are not forwarded. Pass overrides explicitly, e.g. `termy ctl run -- env MODE=test make`.

`new` and `split` also take `-- PROGRAM ARG...` in place of the interactive shell. Their panes disappear on exit, unlike `run`. An empty tab and then an empty session disappear with the last pane. The last shell exiting closes its window. Closing a session explicitly can show another detached session in its place. Close a retained `run` pane when finished inspecting it.

For literal flags use `send -- -h` or `wait -- --done`. For command lines requiring shell syntax, pass the shell explicitly after `--` or send text to an existing shell. A PTY can echo input before a command has run; use `run --wait` for a completion status, or wait for an output marker not present literally in the input, as above. Screen and history are bounded: output overwritten by a full-screen program or evicted from scrollback is not a durable log.

## Machine-readable results

Add `--json` before the `--` separator. A successful request prints one object to stdout. Example `split --json`:

```json
{"schema_version":1,"ok":true,"result":{"id":"p4","session":"s1","tab":"t2","pane":"p4"}}
```

`ls --json` returns a `result` array of sessions (`id`, `name`, `active`, `attached`, selected `tab`, `tabs`). Each tab gives its selected `pane`, the `panes` array and `layout`: a pane ID or `{axis, ratio, children}` where `ratio` is the first child's share. Pane entries include IDs, focus, PID, grid size, title, directory, `exited` and `exit_code`. `capture --json` returns `pane`, `cols`, `rows`, zero-based `cursor`, `alternate_screen` and `text`.

Failures print a diagnostic to stderr, also one object with `--json`:

```json
{"schema_version":1,"ok":false,"error":{"code":"not_found","message":"no such pane: p42"}}
```

| Exit | Meaning |
| --- | --- |
| 0 | Success, including `status` with no server |
| 1 | Other error, e.g. spawn failure, limit or input queue full |
| 2 | Invalid arguments |
| 3 | Server unavailable, incompatible protocol or unsafe endpoint |
| 4 | Target not found, closed or no neighbour |
| 5 | `wait` timed out |
| 6 | Input to an exited pane or exit before a match |

`run --wait` distinguishes a successful control request from the program result: even a nonzero program exit returns `ok: true` and `result.exit_code` on stdout. Unix signals map to `128 + signal`; exit codes outside 0–255 are returned as 1 with the original code in JSON. Cancelling the waiting CLI does not terminate the program.

## Local scope and limits

- Treat the local endpoint like access to your shell. Processes running as your user can control sessions and read their screens. There is no TCP listener or remote access.
- Unix uses `$XDG_RUNTIME_DIR/termy/server.sock`, falling back to `$XDG_STATE_HOME/termy/run/server.sock` (default `~/.local/state/termy/run/server.sock`) if the runtime base is unset or missing. Relative XDG paths are ignored. Keep these paths short: Unix socket addresses are limited to about 100 bytes. The runtime directory is `0700` and the socket `0600`. Use parent directories owned by you or root and not writable by other users (sticky directories like `/tmp` are allowed). Windows uses a local, per-user named pipe.
- On Unix, the log is `$XDG_STATE_HOME/termy/server.log` (default `~/.local/state/termy/server.log`, `0600`). On Windows it is under `%LOCALAPPDATA%\Termy\Logs`. To isolate a test server, set `TERMY_RUNTIME_DIR` for **both** the app and CLI. On Unix use a short absolute path in a trusted directory (`export TERMY_RUNTIME_DIR=$(mktemp -d)`); on Windows this value isolates the pipe name. Isolated servers use a separate `server-<hash>.log` in the state log folder. Shut down that server before removing the directory.
- Keep the same state home across shells and the desktop. A new client can find a running host even when only one shell has `XDG_RUNTIME_DIR`. It reuses a live private host in the old `/tmp/termy-<uid>` or standard Linux `/run/user/<uid>/termy` directory until that host stops. Older hosts report only basic status and don't support guarded stop or lifecycle logs. Use `termy ctl ls` to see their sessions. If an old client has no `XDG_RUNTIME_DIR`, it cannot discover a **new** state-directory socket: update the client or set its `TERMY_RUNTIME_DIR` to the running host's socket directory before launching it.
- Don't remove the runtime directory while the server is alive. If the OS removes its socket during logout and the server survives, commands report the registered PID and refuse to target a replacement. Ending that process also ends its sessions.
- The host allows 256 panes, at most 64 per tab. CLI input is limited to 1 MiB per request, replies to 32 MiB. Large pastes or input to a program that is not reading can fill the 16 MiB input backlog. Request less history or send smaller chunks rather than assuming a partial write.
- A newer desktop can attach to an older server when its engine can read the host's checkpoints. An incompatible reader fails before changing the session; it does not kill or replace the server. The server still runs its original engine. When the host runs another version or build, `termy server status` adds a warning and the desktop shows a notice once after attaching. Hosts from 1.5.0-alpha.3 and earlier report no version, so they always count as older. To upgrade the host, finish important work before stopping the server, then reopen Termy. Sessions live in memory; they aren't guaranteed to survive logout or reboot.
