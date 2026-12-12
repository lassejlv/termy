# Contributor documentation

This directory contains repository-facing documentation. Public user guides
live under `website/content/`.

## Start here

- [Project layout](architecture/project-layout.md): ownership and dependency boundaries.
- [Development](development.md): crash logs, render metrics, benchmarks, and tmux testing.
- [Testing](engineering/testing.md): the test pyramid and smallest useful validation commands.
- [Release packaging](architecture/release-packaging.md): artifact and packaging ownership.
- [1.0.0-rc.13 release notes](releases/1.0.0-rc.13.md): Windows installer fix, faster scrollback search, and desktop session and SSH fixes.
- [1.0.0-rc.12 release notes](releases/1.0.0-rc.12.md): candidate changes, including macOS Bluetooth/microphone entitlements, backend CPU/scroll improvements, and OSC 133 prompt marks.

## Architecture

- [Command boundary](architecture/command-boundary.md)
- [Project layout](architecture/project-layout.md)
- [Release packaging](architecture/release-packaging.md)
- [SSH management](architecture/ssh-management.md)

## Engineering

The [engineering index](engineering/README.md) owns the quality roadmap,
scorecard, testing strategy, and decomposition plans.

## Reference documents

- [Configuration](configuration.md) — generated; do not edit directly.
- [Keybindings](keybindings.md) — generated; do not edit directly.
- [libtermy](libtermy.md)
- [Program status (OSC 7501)](program-status.md): reporting task state, desktop indicators, and embedding APIs.
- [Plugin runtime](plugins.md)
- [Terminal protocols](../website/content/docs/reference/terminal-protocols.mdx): supported escape sequences, modes, queries, and extensions. Update it when the engine's dispatch or queries change.

Repository benchmarks should be reproducible from the commands in
[Development](development.md); do not add standalone result snapshots without
the compared revisions, hardware, and measurement date.
