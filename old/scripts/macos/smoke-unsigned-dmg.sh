#!/usr/bin/env bash
set -euo pipefail

arch="$1"
target="$2"
[[ "$(uname -m)" == "$arch" ]] || { echo "Expected a native $arch runner" >&2; exit 1; }
version="$(cargo metadata --locked --no-deps --format-version=1 |
  python3 -c 'import json, sys; print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"] == "termy"))')"
./scripts/build-dmg.sh --arch "$arch" --target "$target" --version "$version"
dmg="dist/Termy-$version-macos-$arch.dmg"

scratch="$(mktemp -d "$RUNNER_TEMP/termy-smoke.XXXXXX")"
mount="$scratch/mount"
pid=""
mounted=0
cleanup() {
  if [[ -n "$pid" ]]; then
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
    "$bin/termy-cli" mux shutdown --force >/dev/null 2>&1 || true
  fi
  if [[ "$mounted" == 1 ]]; then hdiutil detach "$mount"; fi
}
trap cleanup EXIT

mkdir -p "$mount"
hdiutil verify "$dmg"
hdiutil attach -readonly -nobrowse -mountpoint "$mount" "$dmg"
mounted=1
ditto "$mount/Termy.app" "$scratch/Termy.app"
bin="$scratch/Termy.app/Contents/MacOS"
lipo "$bin/termy" -verify_arch "$arch"
lipo "$bin/termy-cli" -verify_arch "$arch"
if [[ "$arch" == x86_64 ]]; then
  hdiutil detach "$mount"
  mounted=0
  bash scripts/macos/smoke-intel-launch.sh "$scratch" "$version" "$target"
  exit
fi

export HOME="$scratch/home"
export XDG_CONFIG_HOME="$scratch/config"
export TERMY_INSTANCE_HOME="$scratch/instance"
export TERMY_CRASH_LOG_PATH="$scratch/termy-crash.log"
mkdir -p "$HOME" "$XDG_CONFIG_HOME/termy" "$TERMY_INSTANCE_HOME"
printf 'auto_update = false\n' > "$XDG_CONFIG_HOME/termy/config.txt"

cli_status=0
python3 scripts/installer/smoke-packaged-pty.py "$bin/termy-cli" "$version" || cli_status=$?
printf 'Packaged CLI/PTY exit status: %s\n' "$cli_status"

cat > "$scratch/check-window.swift" <<'SWIFT'
import AppKit
import CoreGraphics
import Darwin
import Foundation
import Metal

let pid = pid_t(CommandLine.arguments[1])!
let console = CGSessionCopyCurrentDictionary() != nil
print("Metal default device: \(MTLCreateSystemDefaultDevice()?.name ?? "NONE"); Metal device count: \(MTLCopyAllDevices().count)")
print("CG session available: \(console); main display active: \(CGDisplayIsActive(CGMainDisplayID()) != 0)")
for _ in 0..<60 {
    let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
        as? [[String: Any]] ?? []
    if let window = windows.first(where: { ($0[kCGWindowOwnerPID as String] as? Int) == Int(pid)
        && ($0[kCGWindowLayer as String] as? Int) == 0 }) {
        print("Observed on-screen layer-zero window \(window[kCGWindowNumber as String] ?? "unknown")")
        exit(0)
    }
    if kill(pid, 0) != 0 && errno == ESRCH { break }
    Thread.sleep(forTimeInterval: 0.5)
}
let app = NSRunningApplication(processIdentifier: pid)
print("LaunchServices sees app: \(app != nil); finished launching: \(app?.isFinishedLaunching == true)")
let windows = CGWindowListCopyWindowInfo(.excludeDesktopElements, kCGNullWindowID)
    as? [[String: Any]] ?? []
let owned = windows.filter { ($0[kCGWindowOwnerPID as String] as? Int) == Int(pid) }
print("WindowServer windows: \(windows.count); owned by Termy: \(owned.count)")
for window in owned {
    print("Termy window: layer=\(window[kCGWindowLayer as String] ?? "unknown"), onScreen=\(window[kCGWindowIsOnscreen as String] ?? "unknown"), bounds=\(window[kCGWindowBounds as String] ?? "unknown")")
}
exit(1)
SWIFT

printf 'Runner uid=%s console uid=%s\n' "$(id -u)" "$(stat -f '%u' /dev/console)"
pgrep -x WindowServer || true
RUST_LOG=termy=info,gpui_pre_apple=info,gpui_pre_macos=info "$bin/termy" > "$scratch/termy.log" 2>&1 &
pid=$!
if ! swift "$scratch/check-window.swift" "$pid"; then
  if kill -0 "$pid" 2>/dev/null; then
    ps -p "$pid" -o pid=,stat=,etime= || true
  else
    app_status=0
    wait "$pid" || app_status=$?
    printf 'Termy exited before a window was observed (status %s)\n' "$app_status"
  fi
  cat "$scratch/termy.log" >&2
  if [[ -f "$TERMY_CRASH_LOG_PATH" ]]; then tail -60 "$TERMY_CRASH_LOG_PATH" >&2; fi
  /usr/bin/log show --last 2m --style compact --predicate \
    'process == "termy" OR (process == "ReportCrash" AND eventMessage CONTAINS[c] "termy")' 2>/dev/null |
    tail -60 || true
  echo "Termy from the unsigned DMG did not open a window" >&2
  exit 1
fi
echo "Termy from the unsigned DMG opened a window on native $arch macOS"
exit "$cli_status"
