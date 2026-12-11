<p align="center">
  <img alt="Termy — The terminal, at full speed" src="docs/assets/termy.jpg" width="900" />
</p>

<p align="center">
  <a href="docs/USAGE.md"><strong>Guide</strong></a> ·
  <a href="docs/CONFIGURATION.md"><strong>Configuration</strong></a> ·
  <a href="docs/SHORTCUTS.md"><strong>Shortcuts</strong></a> ·
  <a href="https://github.com/lassejlv/termy/issues"><strong>Issues</strong></a>
</p>

Termy is a fast, native terminal for macOS, Linux, and Windows.

- Split a tab into panes, then zoom in on one without losing your layout.
- Jump between shell prompts or select the last command’s output in one keystroke.
- Search your scrollback with plain text or a regular expression.
- [Open a compiler error in your editor](docs/CONFIGURATION.md#links), right at the line that failed.

## Build from source

With [Rust](https://rustup.rs/) and the [build prerequisites](docs/BUILDING.md) installed,
launch the desktop app from the repository root:

```sh
cargo run -p termy
```

## What you can shape

Press **⌘,** on macOS or **Ctrl+,** on Linux and Windows to open `config.toml`.
Pick a theme, change the font, or bind a key to your favorite action.
[Start with a small config](docs/CONFIGURATION.md#example).

## Contributing

Contributions are welcome. See the [build and test guide](docs/BUILDING.md),
[architecture](ARCHITECTURE.md), and [terminal protocols](docs/PROTOCOLS.md).

Thanks to [Neon](https://neon.tech) and [Dominik Koch](https://github.com/mezotv)
for supporting Termy. Website analytics by [Kobbe](https://kobbe.io).

<p align="center">
  <sub><a href="LICENSE">MIT licensed</a> · Built in Rust · <a href="https://termy.sh">termy.sh</a></sub>
</p>
