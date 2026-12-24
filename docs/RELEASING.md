# Releasing Termy

Every artifact is built from a clean checkout of the release commit by one script per platform.
Each step below is one command. Prereleases run the same commands in a GitHub workflow
([Prereleases](#prereleases)); a stable release is still cut by hand.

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

`just release-check` runs the four checks; on Linux and macOS, `just package` runs this
platform's script below.

Packages build with the `dist` profile (`Cargo.toml`): fat LTO, one codegen unit, stripped.
It takes about twice as long as `--release`, which stays the everyday build.

## 2. Linux (x86_64 or aarch64, built on that architecture)

Needs `libxkbcommon-dev libwayland-dev` to build, `dpkg-deb` and `tic` (Debian/Ubuntu have
both), and optionally [appimagetool](https://github.com/AppImage/appimagetool/releases) for the
AppImage. Build on the oldest distribution you support: the binary needs the glibc it was
built against or newer (2.35 when built on Debian 13, i.e. Ubuntu 22.04+, Debian 12+).

```sh
scripts/package-linux.sh --appimagetool /path/to/appimagetool-x86_64.AppImage \
  --appimage-runtime /path/to/runtime-x86_64
```

`--appimage-runtime` is the [type2 runtime](https://github.com/AppImage/type2-runtime/releases)
the AppImage starts with; without it appimagetool downloads one from the moving `continuous`
release. The prerelease workflow pins both by version and SHA-256. The .deb's file name keeps the
version's `-` (GitHub renames a `~` in release asset names), while its control file says
`X.Y.Z~alpha.N` so Debian sorts prereleases before the release.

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

## 3. macOS (on a Mac with Xcode command line tools)

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
scripts/package-macos.sh --no-sign                     # dry run: ad-hoc signed app, DMG, ZIP
scripts/package-macos.sh --no-sign --arch arm64        # one slice only (arm64 or x86_64)

export TERMY_SIGN_IDENTITY="Developer ID Application: NAME (TEAMID)"
export TERMY_NOTARY_PROFILE=termy                      # xcrun notarytool store-credentials termy ...
#   or TERMY_NOTARY_KEY=/path/AuthKey.p8 TERMY_NOTARY_KEY_ID=... TERMY_NOTARY_ISSUER=...
scripts/package-macos.sh
```

It builds both slices (`MACOSX_DEPLOYMENT_TARGET=13.0`, Rune's minimum), `lipo`s them into
`Termy.app/Contents/MacOS/termy` (`--arch arm64` or `--arch x86_64` builds and ships that
one slice instead, and only needs its Rust target; the default `--arch universal` is what a
release ships), writes `Info.plist` from `packaging/macos/Info.plist`
(bundle id `com.lassevestergaard.termy`, the previous Termy's), adds the icon, the compiled
terminfo and the licenses, signs with the hardened runtime and `packaging/macos/termy.entitlements`,
checks the app with `scripts/check-macos-app.sh` (privacy usage strings, entitlements on every
executable, layout), notarizes and staples the app, then builds, signs, notarizes and staples
`Termy-X.Y.Z-macos-universal.dmg` (with an Applications link) and zips the stapled app.
Checksums go to `Termy-X.Y.Z-macos-universal.sha256`; a single-arch build names all three
`-macos-arm64` or `-macos-x86_64`. `CARGO=/path/to/cargo` picks the cargo it runs. On a CI runner,
`scripts/setup-macos-signing.sh` imports the same certificate and API key into a temporary
keychain and exports `TERMY_SIGN_IDENTITY` and `TERMY_NOTARY_KEY`.

Check the result the way a user's Mac will:

```sh
spctl --assess --type execute --verbose=2 /Volumes/Termy/Termy.app
xcrun stapler validate target/package/Termy-*-macos-universal.dmg
```

`scripts/check-macos-app.sh --team V62Z6SMR4K --host /Volumes/Termy/Termy.app` also checks the
Developer ID requirement that keeps privacy grants across updates and starts the app's session
host to confirm it is the responsible process for its panes (it asks for `sudo` to run
`launchctl procinfo`). Privacy prompts themselves can only be checked by hand; see
[MACOS-PERMISSIONS.md](MACOS-PERMISSIONS.md).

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
tag. For a prerelease the workflow below does this.

## Prereleases

A prerelease is `X.Y.Z-alpha.N`, `-beta.N` or `-rc.N`, built from `main` by
[`.github/workflows/prerelease.yml`](../.github/workflows/prerelease.yml). It must never reach
people on the stable channel:

- The GitHub release is a **draft prerelease, never latest** (`--latest=false`). GitHub's
  `/releases/latest` skips prereleases, and that is all the old app reads: its Sparkle feed
  (`releases/latest/download/appcast-<arch>.xml`), its Windows updater, `install-linux.sh`, and the
  download page and version on termy.sh. The prerelease ships no `appcast-*.xml`.
- AUR and winget are published only by the previous app's `finalize-stable-release.yml` (on
  `legacy`, below), on a stable release published from a commit that has that workflow. Tags on
  `main` don't run `legacy`'s workflows. Homebrew has no tap or cask for Termy.
- This app's own updater (`crates/app/src/updates`) reads GitHub's release list, which leaves
  drafts out, so a release reaches it only once it is published. It offers a prerelease build
  newer prereleases and releases, a release build only releases, never a lower version, and only
  releases that carry `termy-update.json`: the old app's releases have none, so 1.5.0-alpha.1 is
  never sent back to 1.0.0-rc.13. Pick a version above the old app's latest. A future stable
  release of this app must ship `termy-update.json` too (`scripts/update-manifest.sh`), or
  prerelease builds won't be offered it.
- termy.sh's Releases list shows every `v*` release, labelled "Pre-release".

Steps:

1. Bump `[workspace.package] version` in `Cargo.toml` (and `Cargo.lock` with `cargo update -w`).
   Write the notes to `docs/releases/X.Y.Z-alpha.N.md` (the full version): what's new and the known gaps.
2. Run `just release-check`. Merge to `main`; a pull request that touches the workflow, the
   packaging scripts, `packaging/` or `docs/releases/` runs a dry run (below).
3. Tag the merged commit and push the tag:

   ```sh
   git fetch origin main && git checkout origin/main
   git tag -a vX.Y.Z-alpha.N -m "Termy X.Y.Z-alpha.N"
   git push origin vX.Y.Z-alpha.N
   ```

   The workflow checks that the tag matches the version, that the commit is on `main` and that
   the notes exist. It builds the macOS app (universal and arm64), signs it with Developer ID,
   notarizes and staples the app and DMGs, and builds the Linux tarball, .deb and AppImage on
   x86_64 and aarch64 (Ubuntu 22.04, glibc 2.35). It writes `checksums.txt` and the updater's
   manifest `termy-update.json` (each self-updating platform's package: the macOS ZIPs and the
   AppImages, with size and SHA-256), and creates the draft prerelease with the notes. It fails
   rather than edit a release that already exists.
4. Check the draft's files on a Mac and on Linux. Then publish it from the release page with
   **Set as a pre-release** still ticked and **Set as the latest release** unticked.

A pull request run, or a manual run from the Actions tab (only once the workflow is on the
default branch), is a **dry run**. It runs the same builds unsigned: macOS packages ad-hoc
signed with `--no-sign`, because signing secrets are only released to `main` and `v*` tags. It
uploads the files and `checksums.txt` as the `termy-X.Y.Z-dry-run-unsigned` artifact of the run,
and publishes nothing.

Signing uses the secrets the previous app's release workflow already has, in the `macos-signing`
environment (deployments from the `main` branch and `v*` and `next-v*` tags): `APPLE_CERTIFICATE_P12_BASE64`,
`APPLE_CERTIFICATE_PASSWORD`, `APPLE_NOTARY_KEY_P8_BASE64`, `APPLE_NOTARY_KEY_ID`,
`APPLE_NOTARY_ISSUER_ID`, and the `APPLE_TEAM_ID` variable.

## The Blood build

`--blood` makes the package scripts build the app in `blood/` instead. File names, desktop entry, icons, terminfo and install paths are the Rust build's; the output goes to `blood/.out/package`. The version is the one in `blood/app/package.blood`.

```sh
just blood-package-docker                    # Linux, built on Ubuntu 22.04 (packaging/linux/blood.Dockerfile)
just blood-package                           # this machine's OS, against its own glibc
scripts/package-macos.sh --blood --no-sign   # on an Apple silicon Mac; docs/MACOS-BLOOD.md
```

The Docker build needs glibc 2.34 or newer, like Ubuntu 22.04, Debian 12 and Fedora 35. One made on Ubuntu 24.04 needs 2.38. For the AppImage, set `APPIMAGETOOL` and `APPIMAGE_RUNTIME` to the two files described under [Linux](#2-linux-x86_64-or-aarch64-built-on-that-architecture), somewhere inside the checkout so the container sees them.

The .deb's `Depends` come from `dpkg-shlibdeps`, so they name the versions of the machine it was built on, plus the Vulkan loader and a driver (`mesa-vulkan-drivers | vulkan-icd`). The tarball and the AppImage carry neither: Termy exits and says what to install when they are missing. The script fails when the binary links a library it doesn't know: decide then whether every desktop has it, or whether it belongs in `lib/termy`.

The release workflow does not build this yet. It would need:

- **Version**: read from `blood/app/package.blood`; today every job reads `Cargo.toml` or `cargo pkgid`.
- **Linux**: clang 19 from apt.llvm.org, `blood/tools/setup.sh`, `patchelf` and `--blood`, or the Dockerfile above. For aarch64, `blood/tools/setup.sh` has to fetch wgpu-native's aarch64 archive, and nothing has been built there.
- **macOS**: a runner with Xcode 16.3 or newer, `blood/tools/setup.sh`, and one arm64 build in place of the two slices and `lipo`. The checks that expect two DMGs and two ZIPs expect one of each, and the `local::macos` cargo test becomes `blood test server/local`. `shaders.metallib` must be current, or signing stops.
- **Updates**: `scripts/update-manifest.sh` fails without a universal ZIP. Its `macos-x86_64` entry has to go, and Intel Macs then stay on the last Rust release.
- **Paths**: the pull request trigger lists `crates/server/src/local/**`; add `blood/**`.

## The previous app (`legacy`)

The previous Termy (1.0.0-rc.13 and older, and Termy Next's `next-v*` releases) is on the
`legacy` branch, which starts at the last commit of its code on `main` (b9baabd9). It stays the
stable channel until this app ships a stable release: GitHub's latest release is still
v1.0.0-rc.13, and its Sparkle feed, Windows updater, `install-linux.sh`, termy.sh, AUR and
winget all follow that.

Its release workflows (`release.yml`, `finalize-stable-release.yml` with AUR and winget,
`aur-publish.yml`, `release-next.yml`) exist only on `legacy`. GitHub runs a release's workflows
from the tagged commit, so a hotfix is cut there: branch from `legacy`, merge back into
`legacy`, then tag that commit and publish the release as before (`legacy`'s own
`docs/RELEASING.md`). Nothing from `legacy` is merged into `main`.

`scripts/install-linux.sh` stays on `main` unchanged, because its documented URL is
`raw.githubusercontent.com/lassejlv/termy/main/scripts/install-linux.sh`. It installs the latest
stable release's Linux tarball, which must contain `termy-cli`; replace it before this app's
first stable release, whose tarball doesn't.

## Terminfo

Termy ships its own entry (`packaging/terminfo/termy.terminfo`: xterm-256color plus truecolor,
styled and colored underlines, cursor shapes, synchronized output, bracketed paste, focus
reports, OSC 52). It is opt-in, `[shell] term = "termy"`: the default stays
`xterm-256color`, because machines reached over ssh rarely have a `termy` entry and programs
there would fall back to a dumb terminal. The .deb installs it system-wide, the tarball's
`install.sh` into `~/.terminfo`, the app bundle carries it in `Contents/Resources/terminfo`
(`TERMINFO=/Applications/Termy.app/Contents/Resources/terminfo` or `tic -x -o ~/.terminfo` the
source to use it). Copy it to a remote host with `infocmp -x termy | ssh host tic -x -`.
