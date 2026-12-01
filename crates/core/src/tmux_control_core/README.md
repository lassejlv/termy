# termy_core::tmux_control_core

Shared, UI-agnostic core for tmux **control mode** (`tmux -CC`): command-line construction, payload escaping, the control-stream parser/state machine, notification coalescing, session launch, and worker channel plumbing.

## Owner

This module owns tmux control-mode contracts that must be shared by `termy::terminal_ui` and `termy_core::ffi`. It has no GPUI, app UI, or `termy::terminal_ui` dependency.

Pane/layout integration and GPUI state live in consumers such as `termy::terminal_ui::tmux`.

Output loss is separate from layout refresh. A dropped output chunk identifies the affected pane; notification-queue overflow can instead mark the whole session. The desktop client suspends updates for those panes and asks tmux to pause delivery, capture the pane, and resume in one command list. The reader delivers the replacement through the same FIFO as live output, before any resumed bytes. Recovery restores the screen and up to 2,000 lines of retained history, not the complete state of every terminal extension. The C ABI continues to report the existing refresh notification for output loss.

## Validation

```sh
cargo test -p termy_core
```

## Boundaries

GPUI and desktop application state. Shared helpers are sibling core modules.
