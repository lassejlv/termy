# Termy

Termy is a desktop terminal for macOS, Linux, and Windows.

## Run from source

Install [Rust and Cargo](https://rustup.rs/). On Debian or Ubuntu with X11,
you also need `libxkbcommon-x11-0`.

From the repository root, run:

```sh
cargo run -p termy
```

With [just](https://github.com/casey/just) installed, `just run` does the same and `just` lists
the other development commands: `just check` runs formatting, clippy and the tests a change must pass.

Closing the window leaves your shell and programs running on a local server.
Reopen Termy to reconnect. Sessions end when the server stops or your computer restarts.

For session, tab, and pane commands, run `cargo run -p termy -- ctl --help`
or read the [CLI guide](docs/CONTROL.md).

See [Configuration](ARCHITECTURE.md#config) for the settings file location and examples.
