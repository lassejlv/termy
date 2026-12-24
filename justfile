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

# The Blood port (blood/). Once per machine: blood/tools/setup.sh to build, blood/app/setup.sh as
# well to open the window where there is no display. Output goes to blood/.out.

blood_path := home_directory() / ".blood/bin:" + env("PATH")
blood_cc := env("BLOOD_CC", if os() == "linux" { "clang-19" } else { "clang" })
blood := "cd blood && mkdir -p .out && export PATH='" + blood_path + "' BLOOD_CC='" + blood_cc + "' && blood pkg fetch >/dev/null && blood"

# Every check the Blood tree must pass before a push
[group('blood')]
blood-check:
    @PATH='{{ blood_path }}' blood/tools/check.sh

# Run the Blood tests; args go to blood test (`just blood-test engine/grid`)
[group('blood')]
blood-test *args:
    @{{ blood }} test "$@"

# Build the Blood app (blood/.out/termy)
[group('blood')]
blood-build:
    @{{ blood }} build app.main -o .out/termy

# Build and open the Blood app; args go to termy (`just blood-run -e htop`)
[group('blood')]
blood-run *args: blood-build
    blood/.out/termy "$@"

# Build the Blood server without the desktop and run it (`just blood-server server start`, `just blood-server ctl ls`)
[group('blood')]
blood-server *args:
    @{{ blood }} build control.main -o .out/control
    blood/.out/control "$@"

# Build the Blood C library (blood/.out/libtermy.so and libtermy.a, for crates/ffi/include/termy.h)
[group('blood')]
blood-lib:
    @{{ blood }} build ffi --emit cdylib -o .out/libtermy.so
    @{{ blood }} build ffi --emit staticlib -o .out/libtermy.a

# Build the Blood C library and run the C smoke test against both forms
[group('blood')]
blood-lib-run: blood-lib
    blood/ffi/tests/run.sh

# Engine benchmarks of the Blood build
[group('blood')]
blood-bench:
    @{{ blood }} build engine.benches.throughput.main -o .out/throughput
    blood/.out/throughput

# List the canned scenes of the Blood app
[group('blood')]
blood-scenes: blood-tooling
    blood/.out/termy-tooling --list-scenes

# Render a scene of the Blood app to a PNG without a window (`just blood-snap ls` writes blood/.out/snap/ls.png)
[group('blood')]
blood-snap scene out="": blood-tooling
    out="${2:-blood/.out/snap/$1.png}" && mkdir -p "$(dirname "$out")" && blood/.out/termy-tooling --snap "$out" --scene "$1" --scale 2

[private]
blood-tooling:
    @{{ blood }} build app.tooling.main -o .out/termy-tooling

# Launch-to-first-frame median of the Blood app's window (Xvfb when headless)
[group('blood')]
blood-startup-bench *args: blood-build
    scripts/startup-bench.sh --bin blood/.out/termy "$@"

# Packages of the Blood app for this machine's glibc into blood/.out/package (scripts/package-linux.sh --blood)
[group('blood')]
[linux]
blood-package *args:
    scripts/package-linux.sh --blood "$@"

# The same packages built on Ubuntu 22.04 in Docker, so they start there and on anything newer
[group('blood')]
[linux]
blood-package-docker *args:
    docker build -q -t termy-blood-build -f packaging/linux/blood.Dockerfile blood/tools
    docker run --rm --user "$(id -u):$(id -g)" -v "$PWD:$PWD" -w "$PWD" -e APPIMAGETOOL -e APPIMAGE_RUNTIME termy-blood-build scripts/package-linux.sh --blood "$@"

# Packages of the Blood app into blood/.out/package (scripts/package-macos.sh --blood; docs/MACOS-BLOOD.md)
[group('blood')]
[macos]
blood-package *args:
    scripts/package-macos.sh --blood "$@"
