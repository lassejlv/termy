# Termy's everyday commands. Run `just` to list them.
# Cargo goes through `mbx` when it is on PATH (AGENTS.md).

set positional-arguments := true

cargo := if `command -v mbx >/dev/null && echo mbx || true` == "mbx" { "mbx cargo" } else { "cargo" }

# List the recipes
default:
    @just --list --unsorted

# Build and open the app in dev mode; args go to termy (`just run -e htop`)
run *args:
    {{ cargo }} run -p termy -- "$@"

# Build and open the app with the release profile
run-release *args:
    {{ cargo }} run -p termy --release -- "$@"

# Control sessions, tabs and panes (`just ctl ls`, docs/CONTROL.md)
ctl *args:
    {{ cargo }} run -p termy -- ctl "$@"

# Every check a change must pass: formatting, clippy and the workspace tests
check: fmt-check clippy test

# `check` plus the macOS clippy pass docs/RELEASING.md asks for
release-check: check clippy-macos

# Format the workspace
fmt:
    {{ cargo }} fmt --all

# Fail if anything is not formatted
fmt-check:
    {{ cargo }} fmt --all --check

# Clippy on every crate and target, warnings denied
clippy:
    {{ cargo }} clippy --workspace --all-targets -- -D warnings

# Clippy on the engine and ffi for aarch64-apple-darwin (needs that rustup target)
clippy-macos:
    {{ cargo }} clippy -p termy-engine -p termy-ffi --all-targets --target aarch64-apple-darwin -- -D warnings

# Run the workspace tests; args go to cargo test (`just test selection`)
test *args:
    {{ cargo }} test --workspace "$@"

# Rewrite the TUI corpus snapshots in crates/engine/tests/data/tui/
bless:
    TERMY_BLESS=1 {{ cargo }} test -p termy-engine --test tui_corpus

# Download the full Unicode bidi conformance files and run them
test-bidi-full:
    crates/engine/tools/fetch_bidi_tests.sh
    {{ cargo }} test -p termy-engine --lib bidi -- --ignored

# Engine benchmarks; run before and after any hot-path change
bench *args:
    {{ cargo }} bench -p termy-engine "$@"

# Frame cost of the renderer, headless (ARCHITECTURE.md, Frame cost)
frame-timings:
    {{ cargo }} test -p termy --release -- --ignored frame_timings --nocapture

# Launch-to-first-frame median of a release window (Xvfb when headless)
startup-bench *args: release
    scripts/startup-bench.sh "$@"

# List the canned scenes for headless renders
scenes:
    {{ cargo }} run -p termy -- --list-scenes

# Render a scene to a PNG without a window (`just snap ls` writes target/snap/ls.png)
snap scene out="":
    out="${2:-target/snap/$1.png}" && mkdir -p "$(dirname "$out")" && {{ cargo }} run -p termy -- --snap "$out" --scene "$1" --scale 2

# Debug build of the whole workspace
build:
    {{ cargo }} build --workspace

# Release build of the app (target/release/termy)
release:
    {{ cargo }} build --release -p termy

# Release packages for this OS into target/package (scripts/package-linux.sh)
[linux]
package *args:
    scripts/package-linux.sh "$@"

# Release packages for this OS into target/package (scripts/package-macos.sh; `--arch arm64` for one slice)
[macos]
package *args:
    scripts/package-macos.sh "$@"

# Build, test and render on a Mac into one report tarball (a dry run elsewhere)
verify-macos *args:
    scripts/verify-macos.sh "$@"

# Remove build output
clean:
    {{ cargo }} clean
