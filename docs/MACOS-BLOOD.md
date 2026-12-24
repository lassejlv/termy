# The Blood app on a Mac

How to build, start and package the Blood port of Termy (`blood/`) on macOS, and what to check first. **None of this has been run.** The port was written on Linux: its Blood code is type-checked and lowered for macOS there, but nothing was linked, and the C and Objective-C behind it has never been through Apple's compiler. Expect the first build to stop on something small.

## What you need

- An Apple silicon Mac with macOS 15 or newer. Blood has no Intel Mac target, so there is no universal app.
- Xcode 16.3 or newer. The Command Line Tools are enough to build and start the app; rebuilding the shaders needs Xcode itself. If `xcrun metal` says the Metal toolchain is missing, run `xcodebuild -downloadComponent MetalToolchain`.
- Nothing else. The app uses only frameworks that come with macOS, and no `libwgpu_native`.

## Build and start

From the root of a checkout of `blood-port`:

```sh
blood/tools/setup.sh                          # installs Blood 0.0.19 into ~/.blood
export PATH="$HOME/.blood/bin:$PATH"
sh blood/app/vendor/ui/mac/build-metallib.sh  # rebuilds shaders.metallib; optional, see below
cd blood
mkdir -p .out
blood pkg fetch
blood build app.main -o .out/termy
TERMY_RUNTIME_DIR="$(mktemp -d)" .out/termy   # a window running your shell
```

`TERMY_RUNTIME_DIR` gives this Termy a session server of its own, so it neither joins nor disturbs an installed Termy. Settings are still read from your usual config file. With [just](https://github.com/casey/just), `just blood-build` and `just blood-run` do the same as the last two lines.

## The shaders

`blood/app/vendor/ui/mac/shaders.metallib` is a compiled copy of the Metal shaders, and Termy has changed the shaders since it was made. The app compares the two at launch and compiles the source itself when they differ. It draws the same either way, but starts more slowly.

```sh
sh blood/app/vendor/ui/mac/build-metallib.sh           # writes shaders.metallib and shaders_metallib.inc
sh blood/app/vendor/ui/mac/build-metallib.sh --check   # prints nothing when they are current
```

Commit both files, then build again: the library is part of the program.

## What to check first

In this order, because each step needs the one before it. Stop at the first that fails and keep its whole output.

1. **It compiles.** The Objective-C and C no compiler has seen as macOS code: `blood/app/vendor/ui/mac/*.m` and `termy_*.inc`, `blood/app/vendor/ui/desktop/`, `blood/app/platform/platform.c` and `crash.c`, `blood/server/local/spawn.c`, `blood/server/shim.c`, `blood/engine/shim.c`, `blood/engine/pty/unix.c`, `blood/engine/image/file.c`.
2. **The tests pass**: `blood test engine`, then `server`, then `app`. They cover the parts with a macOS half of their own: the pty and child exit (kqueue), the config watch, finding a program's folder, memory use.
3. **The server works without a window.** This starts the session host the way the app does:

   ```sh
   export TERMY_RUNTIME_DIR="$(mktemp -d)"
   .out/termy server start && .out/termy ctl session new check && .out/termy ctl ls
   .out/termy server stop --yes
   ```
4. **It draws.** `just blood-snap ls` renders a scene to `blood/.out/snap/ls.png` with no window. Lines starting `ui metal` on stderr are shader or pipeline errors. If only a prebuilt library fails, check it with `build-metallib.sh --check`.
5. **The window opens and runs a shell.** Type `ls`, resize the window, scroll, select and copy, paste.
6. **Keys**: ⌘ shortcuts, Option as text and as Alt, dead keys, an input method such as Pinyin or Japanese.
7. **The Mac parts**: ⌘T opens a native tab, ⌘1–9 and dragging tabs, the menu bar, ⌘W with a program running, ⌘Q and reopening to get the sessions back, a click on the Dock icon with no window open, light and dark, `[window] translucent`.
8. **The C library**: `just blood-lib-run`. It was not even lowered for macOS on Linux.

Notifications, permission prompts, the `termy://` link, Install Termy CLI and updates need the app bundle below.

## Package it

```sh
scripts/package-macos.sh --blood --no-sign      # ad-hoc signed Termy.app in a DMG and a ZIP
open blood/.out/package
```

It writes `Termy-X.Y.Z-macos-arm64.dmg`, `.zip` and `.sha256`. The bundle is the Rust app's: the same `Info.plist`, icon, terminfo, licenses, bundle id and entitlements, checked by the same `scripts/check-macos-app.sh`. The differences:

- arm64 only, and `LSMinimumSystemVersion` is 15.0 instead of 13.0.
- The script fails if the binary loads a library that isn't part of macOS, or was built for a newer macOS than the bundle names.
- A signed build fails while `shaders.metallib` is out of date. `--no-sign` only warns.

Then check the bundle's session host, which decides whether privacy prompts name Termy (asks for `sudo`):

```sh
dir="$(mktemp -d)" && ditto -x -k blood/.out/package/Termy-*-macos-arm64.zip "$dir"
sudo -v && scripts/check-macos-app.sh --host "$dir/Termy.app"
```

After that, go through [MACOS-PERMISSIONS.md](MACOS-PERMISSIONS.md) by hand.

Signing and notarizing take the same identity and credentials as the Rust app ([RELEASING.md](RELEASING.md#3-macos-on-a-mac-with-xcode-command-line-tools)):

```sh
export TERMY_SIGN_IDENTITY="Developer ID Application: NAME (TEAMID)" TERMY_NOTARY_PROFILE=termy
scripts/package-macos.sh --blood
```

If Apple rejects the build, the script prints its log. The hardened runtime needs no entitlement beyond the Rust app's as far as reading the code shows: nothing in the app generates code or loads a library from outside macOS.
