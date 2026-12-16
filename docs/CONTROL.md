# Controlling Termy from a shell or agent

The desktop `termy` opens the terminal. `termy ctl` controls the same sessions without opening a window or requiring a display. Both the desktop and the headless Linux build include `ctl` and `server`; there is no service to install. Control is local by default. [Share over Tailscale](#share-over-tailscale) to reach your Linux sessions from another Mac or Linux machine. From a checkout use `target/debug/termy` after `cargo build -p termy`. In the macOS bundle the executable is `/Applications/Termy.app/Contents/MacOS/termy`; on Windows use `termy.exe`.

## Headless Linux install

If you already use the desktop, you already have the commands. Otherwise you can use a trusted package or [build a static package](RELEASING.md#headless-linux-native-or-cross-build) on Linux as a normal user. Building needs Rust with rustup, Zig or a musl C compiler, Python 3.11+, Bash, GNU binutils, coreutils, awk, tar and gzip. There are no desktop or display dependencies. From the repository root:

```sh
rustup target add "$(uname -m)-unknown-linux-musl"
scripts/package-server-linux.sh
cd target/package
```

Or start here in a directory containing a trusted archive for your machine (`x86_64` or `aarch64`) and its `.sha256`. No build tools are needed on the destination. A checksum verifies the bytes, not the publisher.

```sh
package="termy-server-0.1.0-linux-$(uname -m)"
sha256sum -c "$package.tgz.sha256" &&
  tar -xzf "$package.tgz" &&
  "./$package/install.sh"
export PATH="$HOME/.local/bin:$PATH"
command -v termy
termy --version
termy server status
```

The installer only adds `~/.local/bin/termy`. It won't overwrite a file or link, edit your profile or start a host. Add the PATH line to your shell profile if needed. To use both builds, run `./$package/bin/termy` directly instead of installing over or shadowing a desktop command. Both use the same local endpoint. The headless binary never opens windows. Its shells run as you and need a working `/dev/pts` and a shell on the host. It uses `xterm-256color` by default. If you opt into `[shell] term = "termy"`, run `tic -x -o "$HOME/.terminfo" "$package/termy.terminfo"`.

## Manage the personal server

```sh
termy server start            # no window or shell
termy server status --json    # running, PID, mode, sessions, detached, clients and sharing
termy server logs             # lifecycle events, not terminal output
termy server logs --follow    # Ctrl+C to leave; no connection to the host
termy server stop             # refuses while any sessions exist
```

`status` reports `auto` or `kept`, the number of sessions (including detached ones), other connected clients and sharing. It succeeds with `running: false` and `mode: null` if no host exists. `status`, `logs`, `stop`, `unshare`, help and version never start a server.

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

## Share over Tailscale

**This grants shell access as the Linux user running Termy.** Use a personal host and trusted, single-user client devices. Any process on an allowed device can connect as that Tailscale node. It can read and control all your sessions, run programs and access that account's files and environment. The remote protocol has no host administration commands, but a shell running as you can run local commands. Don't use this to sandbox an agent.

### 1. Check both machines

Install Termy on both machines. The [Linux package](#headless-linux-install) can be the host or a command-line client. Opening a remote window needs the Mac or Linux **desktop** executable on the client. On a Mac use the [desktop CLI](#install-the-cli-on-macos).

Both machines must already be signed in to [Tailscale](https://tailscale.com/docs/install). Use a current release with `status --json` and `whois --json`. On Linux use the system daemon, `/usr/bin/tailscale`, and the kernel `tailscale0` interface (Linux 5.7+ with unprivileged interface binding). Keep Tailscale's [anti-spoofing rules](https://tailscale.com/docs/reference/netfilter-modes) enabled. On macOS install [Tailscale](https://tailscale.com/docs/reference/tailscale-cli?tab=macos) in `/Applications/Tailscale.app`. No Tailscale auth key, admin token, SSH, proxy, Serve or public port is needed by Termy.

Before sharing, restrict [tailnet grants](https://tailscale.com/docs/reference/syntax/grants) to the intended client → host on **TCP 43721**. Grants and ACLs are additive: check for overlapping rules, including allow-all. Termy does not change or audit your policy. On an untagged host the default application policy admits only devices owned by the same Tailscale user. A [tagged device](https://tailscale.com/docs/concepts/tailscale-identity) has no user owner. To restrict access to **one device instead**, including when either side is tagged, run `termy remote identity` on that client and independently verify its full `sha256:…` node fingerprint on the host. This is not the Termy service key.

### 2. On the Linux host

Use the host console as your normal user, not root. Use the same state and runtime directories as your local sessions.

```sh
termy server start --tailscale
# Or, instead of the line above, authorize one specific device:
# termy server start --tailscale --allow-node sha256:…  # client's node fingerprint
termy server status
```

The host shows its private address and a `termy remote add` command with this account's **public-key fingerprint**. Copy that command over a trusted channel. Use `server status --json` for `sharing`, `available`, `address`, `port`, `fingerprint` and `policy` when shared. Only the validated Tailscale address is used, preferring IPv4. One account can listen on this port at a time.

This reuses an existing, sharing-capable host, including its PTYs. The listener counts as a client and keeps an automatic host alive. If no host exists, `start` starts a kept **local** host even if enabling sharing fails. An older host cannot add a listener; Termy refuses rather than starting another host or killing your work. See [upgrading a running host](#tabs-in-the-window). No sharing setting is restored after a restart.

### 3. On the Mac or Linux client

```sh
termy remote discover                  # visible peers, not a scan for services
# Run the exact command from step 2, substituting the verified address and key:
termy remote add build "$ADDRESS" --fingerprint "$FINGERPRINT"
termy remote list
termy ctl --server build status --json
termy ctl --server build ls --json

session=$(termy ctl --server build session new work)
pane=$(termy ctl --server build split -s "$session" right)
termy ctl --server build send -p "$pane" --enter 'printf "ready:%s\n" "$TERMY_PANE"'
termy ctl --server build wait -p "$pane" "ready:$pane"
job=$(termy ctl --server build run -s "$session" --wait -- sh -c 'printf "done: %s\n" "$PWD"')
termy ctl --server build capture -p "$job" --json
```

Discovery reads the daemon's visible peers, not a list of Termy installations. Use the displayed IP or an unambiguous MagicDNS name. `add` requires the independent service fingerprint and a successful authenticated status check. It saves the server's stable node fingerprint and service key pin in a private profile. Names are 1–63 lowercase ASCII letters, digits, `_` or `-`, not starting with `-`. Profiles are never implicitly selected or overwritten. `remote` commands also accept `--json`.

Put `--server NAME` immediately after `ctl`, then use the documented [commands](#commands) except local-only `start` and `shutdown`. Use explicit IDs for stable targets. Without an ID, the remote selection is used, never the client's `TERMY_PANE`. New sessions start in the host's home directory. Explicit relative `--cwd` paths resolve there; without `--cwd`, tabs, splits and jobs inherit the target's directory on the host. No client cwd, PATH, configuration or startup input is sent. Commands, arguments and `send --stdin` data you supply explicitly **are** sent. Quoting matters: use single quotes to defer variable expansion to the host.

The [JSON and exit contracts](#machine-readable-results) are the same, including `run --wait`. An unknown alias, changed node or key, missing daemon, offline server, denied connection or incompatible protocol fails instead of starting or using a local server. An interrupted command may already have run. **Check before retrying**; Termy never replays it. IDs are only stable until that host exits.

### 4. Open a remote window

Use `termy --help` to check the desktop lists `connect`. Check `termy ctl --server build status --json` for `"view_protocol":"termy-view/1"`. If it's missing, the running host supports only the earlier CLI protocol. Updating a file on disk doesn't replace a running process. Keep using `ctl` until it's safe to [upgrade the host](#tabs-in-the-window).

```sh
termy connect build                 # fresh session on build, in the host user's home
termy ctl --server build ls --json  # in another local terminal; look for attached: false
termy connect build --session s1    # use the ID of a detached session on build
```

Each invocation opens its own window. Check the alias and session ID at the bottom before typing. An explicit ID never creates a session, takes over a busy viewer or falls back to a local shell. The window stays on that session: changing the server's selected session doesn't swap a remote window. Use a separate `connect` for another session. An ordinary `termy` launch and `--new-tab` target **local** windows only.

Use the [normal tab controls](#tabs-in-the-window) in the remote window. New tabs use the host shell. New Window opens a fresh session on that same server. Use `ctl` for sessions and splits. For example, from a second terminal on the client, substitute the session shown in your window:

```sh
pane=$(termy ctl --server build split -s s1 right) &&
  termy ctl --server build resize -p "$pane" 40 --axis horizontal &&
  termy ctl --server build send -p "$pane" --enter 'uname -s'
```

**Closing the window detaches. Closing a tab ends its programs.** Output continues while detached. Reattach with `--session` to see the current state. If the connection drops, input pauses and Termy retries with increasing delays up to eight seconds. It checks the saved profile, Tailscale identities and service key again, and resumes only the same running server instance and session. If the server restarted, the session ended or somebody else attached, check `ls` before reconnecting. No pending typing, paste or tab request is replayed. Check what actually ran before trying again, especially if an initial connection broke before it returned a session ID.

The host runs the programs, answers terminal queries and handles image files. You can select, search, copy and paste deliberately. Programs cannot read or write the viewer clipboard, open local links, trigger desktop notifications or manipulate local files through the display stream. Drops, local startup commands, `PATH`, configuration and working directories are not sent. A paste is sent to the remote account like typed input.

One host accepts up to six remote windows, leaving room for CLI connections. A window supports 16 panes across all tabs, 1 MiB per input and 32 MiB per frame. A large initial view arrives in parts. The display keeps up to 10,000 recent history rows per pane, within 524,288 cells including the screen, and up to 8 MiB of committed image pixels per pane. Oversized images are omitted; this is a view of the current pixels, not a replay of image animations. A session over the display limits still works with `ctl`. Use `capture --history` for more history, subject to the host's own limits.

### 5. Stop sharing or replace a pin

```sh
termy server unshare          # on the host: disconnect remote clients, keep PTYs
termy remote remove build    # on the client: forget this profile only
```

To change the allowed node, unshare first. Termy rechecks identity during outstanding waits and before replying. Authorization depends on what the local daemon knows: key expiry and reported control-plane sync failures block access, but a policy change is not necessarily visible instantly. Use `unshare` to cut off active connections now. It does not kill programs already started. It also releases the idle hold: an otherwise empty automatic host can now expire. If Tailscale becomes unavailable or changes identity, check local `server status`, unshare and deliberately share again. Removing a client profile does **not** revoke access to the host.

The host keeps its private signing key in the Termy state directory (`share.key`, or a separate `share-…key` for an isolated runtime). Client profiles live under `remotes/` there. Directories are private and files are `0600`. Do not copy the private key to the client. If the node or service key changes, verify the intended machine and new key independently before removing and re-adding its profile. Changing a service key is not a way to revoke client permissions; use `unshare` and your tailnet policy.

## Start and reconnect

A normal launch starts or reuses the local server. It attaches to the selected session if detached, otherwise creates one. Every session starts with one tab, and every tab with one pane running the configured shell. Closing a window or quitting the desktop leaves the PTYs, programs, scrollback, layout and selected panes running. Reopen `termy` to see them again. This is not disk persistence: a server exit or reboot ends the sessions.

An automatically started server stops after 10 seconds with **no sessions and no connected clients**. A detached session still counts. Connecting cancels the countdown; the next time the server is empty it gets another 10 seconds. Even `termy ctl status` connects to a running server, so polling it can keep the server alive.

Run `termy server start` (or `termy ctl start`) to start a server without a window or shell. A server started this way stays running when empty. If a server is already running, either command reuses it without changing its settings or idle behavior.

The existing `termy DIR`, `termy --working-directory DIR`, `termy -e PROGRAM ARG...` and `termy --new-tab` launches still work. A directory or program requests a fresh terminal, not a different command in the shell you left running. A second ordinary launch opens another window. Use `./ctl`, `./server`, `./remote` or `./connect` for relative directories with those names.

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

Creating a session, tab or split normally selects it. `--no-focus` leaves the selection alone (the first session is always selected). Switching between local sessions changes which panes the window displays; if the target is in another local window, the windows exchange sessions. [Remote windows](#4-open-a-remote-window) stay on their own session. A detached server remembers the selected session for the next normal launch. Sending input, waiting and capturing by ID never take focus.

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

**⌘W** (**Ctrl+Shift+W**) closes a single-pane tab. The tab's close button or **⌘Option+W** (**Ctrl+Shift+Alt+W**) closes the whole tab, including any splits. Closing a tab ends its programs; closing the **window** detaches instead. Switching sessions and managing splits remain CLI-only. All panes of the selected tab are visible; the keyboard goes to the focused pane.

By default, `[window]` uses `tab_bar = "auto"`: the bar and **+** disappear when only one tab remains, even if it has several panes. Use `"always"` to show them with one tab or `"never"` to hide them with any number of tabs. **⌘Shift+T** (**Ctrl+Shift+Alt+T**) toggles visibility in this window.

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

`new` and `split` also take `-- PROGRAM ARG...` in place of the interactive shell. Their panes disappear on exit, unlike `run`. An empty tab and then an empty session disappear with the last pane. The last shell exiting closes its window. Closing a session explicitly can show another detached session in a local window, never in a remote one. Close a retained `run` pane when finished inspecting it.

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

- Treat the local endpoint like access to your shell. Processes running as your user can control sessions and read their screens. There is no TCP listener unless you explicitly [share over Tailscale](#share-over-tailscale). The local protocol is never exposed over the network.
- Unix uses `$XDG_RUNTIME_DIR/termy/server.sock`, falling back to `$XDG_STATE_HOME/termy/run/server.sock` (default `~/.local/state/termy/run/server.sock`) if the runtime base is unset or missing. Relative XDG paths are ignored. Keep these paths short: Unix socket addresses are limited to about 100 bytes. The runtime directory is `0700` and the socket `0600`. Use parent directories owned by you or root and not writable by other users (sticky directories like `/tmp` are allowed). Windows uses a local, per-user named pipe.
- On Unix, the log is `$XDG_STATE_HOME/termy/server.log` (default `~/.local/state/termy/server.log`, `0600`). On Windows it is under `%LOCALAPPDATA%\Termy\Logs`. To isolate a test server, set `TERMY_RUNTIME_DIR` for **both** the app and CLI. On Unix use a short absolute path in a trusted directory (`export TERMY_RUNTIME_DIR=$(mktemp -d)`); on Windows this value isolates the pipe name. Isolated servers use a separate `server-<hash>.log` in the state log folder. Shut down that server before removing the directory.
- Keep the same state home across shells and the desktop. A new client can find a running host even when only one shell has `XDG_RUNTIME_DIR`. It reuses a live private host in the old `/tmp/termy-<uid>` or standard Linux `/run/user/<uid>/termy` directory until that host stops. Older hosts report only basic status and don't support guarded stop or lifecycle logs. Use `termy ctl ls` to see their sessions. If an old client has no `XDG_RUNTIME_DIR`, it cannot discover a **new** state-directory socket: update the client or set its `TERMY_RUNTIME_DIR` to the running host's socket directory before launching it.
- Don't remove the runtime directory while the server is alive. If the OS removes its socket during logout and the server survives, commands report the registered PID and refuse to target a replacement. Ending that process also ends its sessions.
- The host allows 256 panes, at most 64 per tab. CLI input is limited to 1 MiB per request, replies to 32 MiB. Large pastes or input to a program that is not reading can fill the 16 MiB input backlog. Request less history or send smaller chunks rather than assuming a partial write.
- A newer desktop can attach to an older server when its engine can read the host's checkpoints. An incompatible reader fails before changing the session; it does not kill or replace the server. The server still runs its original engine. To upgrade it, finish important work before stopping the server, then reopen Termy. Sessions live in memory; they aren't guaranteed to survive logout or reboot.
