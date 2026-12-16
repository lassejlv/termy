# Termy

Termy is a desktop terminal for macOS, Linux, and Windows.

## Run from source

Install [Rust and Cargo](https://rustup.rs/). On Debian or Ubuntu with X11,
you also need `libxkbcommon-x11-0`.

From the repository root, run:

```sh
cargo run -p termy
```

Closing the window leaves your shell and programs running on a local server.
Reopen Termy to reconnect. Sessions end when the server stops or your computer restarts.

For session, tab, and pane commands, run `cargo run -p termy -- ctl --help`
or read the [CLI guide](docs/CONTROL.md).
On Linux you can also [install just the server and CLI](docs/CONTROL.md#headless-linux-install).
To control your Linux sessions from another Mac or Linux machine, [opt in to Tailscale sharing](docs/CONTROL.md#share-over-tailscale).

See [Configuration](ARCHITECTURE.md#config) for the settings file location and examples.
