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
export HOME="$scratch/home"
export XDG_CONFIG_HOME="$scratch/config"
export TERMY_INSTANCE_HOME="$scratch/instance"
mkdir -p "$HOME" "$XDG_CONFIG_HOME/termy" "$TERMY_INSTANCE_HOME"
printf 'auto_update = false\n' > "$XDG_CONFIG_HOME/termy/config.txt"

cat > "$scratch/check-window.swift" <<'SWIFT'
import CoreGraphics
import Foundation

let pid = Int(CommandLine.arguments[1])!
for _ in 0..<60 {
    let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
        as? [[String: Any]] ?? []
    if windows.contains(where: { ($0[kCGWindowOwnerPID as String] as? Int) == pid
        && ($0[kCGWindowLayer as String] as? Int) == 0 }) {
        exit(0)
    }
    Thread.sleep(forTimeInterval: 0.5)
}
exit(1)
SWIFT

"$bin/termy" > "$scratch/termy.log" 2>&1 &
pid=$!
if ! swift "$scratch/check-window.swift" "$pid"; then
  cat "$scratch/termy.log" >&2
  echo "Termy from the unsigned DMG did not open a window" >&2
  exit 1
fi
echo "Termy from the unsigned DMG opened a window on native $arch macOS"
python3 scripts/installer/smoke-packaged-pty.py "$bin/termy-cli" "$version"
