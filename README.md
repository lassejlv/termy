# Termy

Termy is a desktop terminal for macOS, Linux, and Windows.

This is Termy 1.5, a rewrite, released so far as prereleases on
[Releases](https://github.com/lassejlv/termy/releases). The current stable release is still the
previous Termy, [1.0.0-rc.13](https://github.com/lassejlv/termy/releases/latest), whose code is on
the [`legacy`](https://github.com/lassejlv/termy/tree/legacy) branch.

## Run from source

Install [Rust and Cargo](https://rustup.rs/). On Debian or Ubuntu with X11,
you also need `libxkbcommon-x11-0`.

From the repository root, run:

```sh
cargo run -p termy
```

With [just](https://github.com/casey/just) installed, `just run` does the same and `just` lists
the other development commands: `just check` runs formatting, clippy and the tests a change must pass.

Closing the window on Linux and Windows, or quitting Termy, leaves your tabs, splits and programs
running on a local server. (On macOS every tab is a window of its own, so closing one closes that
tab; quit with ⌘Q to keep them.) Reopen Termy to reconnect: it reattaches the session you left
last, with all its tabs and splits. On Linux and Windows Termy quits with its last window; on macOS
it stays in the Dock, and clicking its icon or pressing ⌘N brings the session back. If you left
several, each later launch reattaches the next one, and `termy ctl ls` lists them all. Sessions
end when the server stops or your computer restarts. To reopen the last layout and local
folders with fresh shells, [enable workspace recovery](docs/CONTROL.md#recover-the-last-workspace).

### The Blood build

This branch also holds Termy ported to [Blood](https://blood-lang.org), in `blood/`. On Ubuntu 24.04:

```sh
blood/tools/setup.sh     # Blood 0.0.19, clang 19 and the libraries the app links
just blood-run           # builds blood/.out/termy and opens it
```

Without [just](https://github.com/casey/just), instead of the last line:

```sh
export PATH="$HOME/.blood/bin:$PATH" BLOOD_CC=clang-19
cd blood && mkdir -p .out && blood pkg fetch && blood build app.main -o .out/termy && .out/termy
```

The window needs a Vulkan driver; on a machine with no GPU, install `mesa-vulkan-drivers`, which has a software one.

`just` lists the other `blood-` commands. On a Mac, follow [The Blood app on a Mac](docs/MACOS-BLOOD.md).

For session, tab, and pane commands, run `cargo run -p termy -- ctl --help`
or read the [CLI guide](docs/CONTROL.md).

See [Configuration](ARCHITECTURE.md#config) for the settings file location and examples.
