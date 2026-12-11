# Building Termy

Use a current stable [Rust toolchain](https://rustup.rs/) and Git. Cargo fetches
[Rune](https://github.com/lassejlv/rune) at the revision pinned in the workspace.

| Platform | What you need |
| --- | --- |
| macOS | Xcode Command Line Tools. The app targets macOS 13 and later. |
| Linux | A C toolchain, `pkg-config`, and development files for xkbcommon and Wayland (`libxkbcommon-dev` and `libwayland-dev` on Debian and Ubuntu). To open a window you need X11 or Wayland and Vulkan or EGL. Mesa’s `mesa-vulkan-drivers` includes a software Vulkan driver. |
| Windows | The MSVC Rust toolchain, Visual Studio C++ Build Tools and the Windows SDK. |

## Run the desktop app

From the repository root:

```sh
cargo run -p termy
```

This opens your shell. For an optimized build, use `cargo run --release -p termy`.
See [Using Termy](USAGE.md) for launch options.

## Check a change

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

For engine-only work, run `cargo test -p termy-engine` and benchmark changes
to printing, scrolling or parsing with `cargo bench -p termy-engine`.

The [engine](../crates/engine) runs without a window. To embed it, build
`cargo build -p termy-ffi` and use the [C header](../crates/ffi/include/termy.h).
The [architecture guide](../ARCHITECTURE.md) covers the engine, C ABI and app.

## Render without a display

Debug builds include the scene tools. Run these from the repository root:

```sh
mkdir -p out
cargo run -p termy -- --list-scenes
cargo run -p termy -- --snap out/vim.png --scene vim --scale 2
cargo run -p termy -- --tree out/tree.json --scene ls
cargo run -p termy -- --scene typing --script crates/app/scripts/typing.json --snap out/typing.png --at mark:end --scale 2
```

The last command runs a [scripted session](../crates/app/scripts/typing.json)
and captures the frame at its `end` marker. To use the tools in a release
build, put `--release --features tooling` before `--`. To measure frame times
at 200 columns by 50 rows:

```sh
cargo test -p termy --release -- --ignored frame_timings --nocapture
```

## Verify on macOS

Run [`scripts/verify-macos.sh`](../scripts/verify-macos.sh) on a Mac to build
the app and library, run the tests, render light and dark scenes, and check
shell integration, font fallback and a live window. `--quick` skips the full
workspace test run; `--no-window` skips the live window. The script prints
the location of a `termy-macos-report-<date>.tar.gz` archive. On Linux it
serves as a dry run, not a macOS runtime test.

## Package and install

The [packaging guide](RELEASING.md) describes the `dist` profile and the
scripts that produce each artifact. If you built a package locally:

- **Linux:** Install the `.deb` with `sudo apt install ./termy_X.Y.Z_amd64.deb`
  (substitute your package’s filename),
  or extract the tarball and run its `install.sh`. The default prefix is
  `~/.local`; use `--prefix DIR` to change it or `--uninstall` to remove it.
  You can also run an executable AppImage directly.
- **macOS:** Open the disk image and drag Termy to Applications.
- **Windows:** Extract the zip and run `termy.exe`.
