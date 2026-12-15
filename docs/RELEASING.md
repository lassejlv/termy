# Releasing Termy

Every artifact is built from a clean checkout of the release commit by one script per platform.
There is no CI; each step below is one command, so a workflow later is a matter of running the
same commands on the matching runner.

## 1. Version

The version is `[workspace.package] version` in `Cargo.toml` (all crates share it). Bump it,
run the checks, commit, and tag:

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy -p termy-engine -p termy-ffi --all-targets --target aarch64-apple-darwin -- -D warnings
cargo test --workspace
git tag -a vX.Y.Z -m "Termy X.Y.Z"
```

Packages build with the `dist` profile (`Cargo.toml`): fat LTO, one codegen unit, stripped.
It takes about twice as long as `--release`, which stays the everyday build.
Mac and Linux packaging use Python 3 to collect the server's dependency notices, including
the TLS provider, from the locked Cargo sources.

For an isolated Linux remote CLI regression test, run the following as a normal user with
unprivileged user, mount and network namespaces enabled, Python 3, iproute2, util-linux
and `/usr/bin/tailscale` installed. No daemon login is needed: inside the test's private
mount namespace a fixture covers that executable. Two private network namespaces exercise
real TLS and PTYs without routing to any live network.

```sh
cargo test -p termy-server --test remote -- --ignored
```

## 2. Linux (x86_64 or aarch64, built on that architecture)

Needs `libxkbcommon-dev libwayland-dev` to build, `dpkg-deb` and `tic` (Debian/Ubuntu have
both), and optionally [appimagetool](https://github.com/AppImage/appimagetool/releases) for the
AppImage. Build on the oldest distribution you support: the binary needs the glibc it was
built against or newer (2.35 when built on Debian 13, i.e. Ubuntu 22.04+, Debian 12+).

```sh
scripts/package-linux.sh --appimagetool /path/to/appimagetool-x86_64.AppImage
```

Output in `target/package/`:

| File | Contents |
| --- | --- |
| `termy-X.Y.Z-linux-x86_64.tar.gz` | `bin/termy`, `share/` (desktop file, hicolor icons, terminfo, licenses), `install.sh` (default prefix `~/.local`) |
| `termy_X.Y.Z_amd64.deb` | `/usr/bin/termy`, desktop file, icons, `/usr/share/terminfo/{t/termy,x/xterm-termy}` |
| `Termy-X.Y.Z-x86_64.AppImage` | the same tree in an AppDir |

The script refuses a binary that links anything beyond libc, libm and libgcc_s, because the
.deb's `Depends` would go stale: display, GPU and font libraries are opened with `dlopen`.
Smoke-test the results without installing system-wide:

```sh
dpkg-deb -x target/package/termy_*_amd64.deb /tmp/termy-deb && /tmp/termy-deb/usr/bin/termy
tar -xzf target/package/termy-*-linux-x86_64.tar.gz -C /tmp && /tmp/termy-*/install.sh --prefix /tmp/termy-prefix
scripts/startup-bench.sh --bin target/dist/termy       # first frame under Xvfb when there is no DISPLAY
```

### Headless Linux (native or cross-build)

Use a Linux rustup toolchain, Bash, coreutils, GNU binutils (`readelf`), Python 3.11+, awk, tar, gzip and a C compiler for the TLS provider. [Zig](https://ziglang.org/download/) on PATH works for both CPUs (tested with 0.15.2). Alternatively install `musl-gcc` for the native CPU or `<arch>-linux-musl-gcc` for the target. The script uses Rust's musl libraries and `rust-lld` for the final link.

The first build needs registry access for the locked dependencies. To build offline with a populated cache, set `CARGO_NET_OFFLINE=true`. A temporary workspace uses this checkout's release profile, lockfile and only the server and engine sources: otherwise Cargo resolves the desktop's Rune patches even for `-p termy-server`. Metadata resolution prunes the lockfile; the script verifies each remaining package's name, version, source and checksum against the checkout before a frozen build.

```sh
rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl
scripts/package-server-linux.sh --arch x86_64
scripts/package-server-linux.sh --arch aarch64
(cd target/package && sha256sum -c termy-server-*.tgz.sha256)
```

Each `termy-server-X.Y.Z-linux-ARCH.tgz` contains an executable `bin/termy`, `install.sh`, `ARCH`, the terminfo source, the CLI guide and licenses, including `third-party-LICENSES` from the registry sources. Tailscale is not bundled. Keep the `.tgz` suffix: the desktop updater treats Linux `.tar.gz` files as desktop builds. Packaging rejects the wrong ELF architecture, a dynamic interpreter and shared-library dependencies.

Smoke-test the [per-user install](CONTROL.md#headless-linux-install) on the matching architecture. Isolate the endpoint as well as the home so this can't contact a real server:

```sh
(
  set -eu
  sandbox=$(mktemp -d)
  export HOME="$sandbox" XDG_CONFIG_HOME="$sandbox/config" XDG_STATE_HOME="$sandbox/state"
  export TERMY_RUNTIME_DIR="$sandbox/run"
  pkg="termy-server-0.1.0-linux-$(uname -m)"
  tar -xzf "target/package/$pkg.tgz" -C "$sandbox"
  "$sandbox/$pkg/install.sh"
  export PATH="$HOME/.local/bin:$PATH"
  termy ctl ls
  termy server status
  termy server logs
  termy server stop
  rm -rf "$sandbox"
)
```

## 3. macOS (on a Mac with Xcode command line tools)

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
scripts/package-macos.sh --no-sign                     # dry run: ad-hoc signed app, DMG, ZIP

export TERMY_SIGN_IDENTITY="Developer ID Application: NAME (TEAMID)"
export TERMY_NOTARY_PROFILE=termy                      # xcrun notarytool store-credentials termy ...
#   or TERMY_NOTARY_KEY=/path/AuthKey.p8 TERMY_NOTARY_KEY_ID=... TERMY_NOTARY_ISSUER=...
scripts/package-macos.sh
```

It builds both slices (`MACOSX_DEPLOYMENT_TARGET=13.0`, Rune's minimum), `lipo`s them into
`Termy.app/Contents/MacOS/termy`, writes `Info.plist` from `packaging/macos/Info.plist`
(bundle id `com.lassevestergaard.termy`, the previous Termy's), adds the icon, the compiled
terminfo and the licenses, signs with the hardened runtime and `packaging/macos/termy.entitlements`,
notarizes and staples the app, then builds, signs, notarizes and staples
`Termy-X.Y.Z-macos-universal.dmg` (with an Applications link) and zips the stapled app.
Checksums go to `Termy-X.Y.Z-macos-universal.sha256`. On a CI runner,
`old/scripts/setup-macos-signing.sh` imports the same certificate and API key into a temporary
keychain and exports `TERMY_SIGN_IDENTITY` and `TERMY_NOTARY_KEY`.

Check the result the way a user's Mac will:

```sh
spctl --assess --type execute --verbose=2 /Volumes/Termy/Termy.app
xcrun stapler validate target/package/Termy-*-macos-universal.dmg
```

## 4. Windows (untested skeleton)

```powershell
scripts\package-windows.ps1              # x64; -Arch arm64 for ARM
```

Builds `termy.exe` with the MSVC toolchain, stages it with the licenses, writes
`Termy-X.Y.Z-windows-x64.zip` and its SHA-256, and, when Inno Setup 6's `iscc.exe` is on
`PATH`, `Termy-X.Y.Z-windows-x64-setup.exe` from `packaging/windows/termy.iss` (per-user
install, the previous Termy's AppId so it upgrades in place). Nothing is code-signed yet.

## 5. Publish

Upload everything in `target/package/` (plus the `.sha256` files) to the GitHub release for the
tag. A later workflow is these jobs: Linux x86_64 and aarch64 runners → step 2; a macOS runner
→ `old/scripts/setup-macos-signing.sh` then step 3; a Windows runner → step 4; then one job that
creates the release from the artifacts.

## Terminfo

Termy ships its own entry (`packaging/terminfo/termy.terminfo`: xterm-256color plus truecolor,
styled and colored underlines, cursor shapes, synchronized output, bracketed paste, focus
reports, OSC 52). It is opt-in, `[shell] term = "termy"`: the default stays
`xterm-256color`, because machines reached over ssh rarely have a `termy` entry and programs
there would fall back to a dumb terminal. The .deb installs it system-wide, the tarball's
`install.sh` into `~/.terminfo`, the app bundle carries it in `Contents/Resources/terminfo`
(`TERMINFO=/Applications/Termy.app/Contents/Resources/terminfo` or `tic -x -o ~/.terminfo` the
source to use it). Copy it to a remote host with `infocmp -x termy | ssh host tic -x -`.
