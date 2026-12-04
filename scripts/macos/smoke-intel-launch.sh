#!/usr/bin/env bash
set -euo pipefail

scratch="$1"
version="$2"
target="$3"
repo="$PWD"
candidate="$scratch/Termy.app"
xcrun swiftc "$repo/scripts/macos/first-window.swift" -o "$scratch/first-window" -module-name TermyFirstWindowProbe

profile() {
  local root="$scratch/$1"
  export HOME="$root/home" CFFIXED_USER_HOME="$root/home"
  export XDG_CONFIG_HOME="$root/config" XDG_DATA_HOME="$root/data"
  export TERMY_INSTANCE_HOME="$root/instance" TERMY_LAUNCH_PROBE_FILE="$root/probe.txt"
  export TERMY_STARTUP_TRACE_FILE="$root/startup.trace"
  export TERMY_CRASH_LOG_PATH="$root/termy-crash.log"
  export RUST_LOG=termy=info,gpui_pre_apple=info,gpui_pre_macos=info
  mkdir -p "$HOME" "$XDG_CONFIG_HOME/termy" "$XDG_DATA_HOME" "$TERMY_INSTANCE_HOME" || return
  printf 'auto_update = false\n' > "$XDG_CONFIG_HOME/termy/config.txt"
}

launch() (
  profile "$1" || exit
  echo "=== $1 ==="
  status=0
  "$scratch/first-window" "$2" "$3" || status=$?
  if [[ "$2" != stock ]]; then
    "$3/Contents/MacOS/termy-cli" mux shutdown --force >/dev/null 2>&1 || true
  fi
  exit "$status"
)

cli_status=0
(
  profile candidate-cli || exit
  python3 scripts/installer/smoke-packaged-pty.py "$candidate/Contents/MacOS/termy-cli" "$version"
) || cli_status=$?

ordinary_status=0
launch candidate-ordinary workspace "$candidate" || ordinary_status=$?

if [[ -n "${INTEL_CONTROL_BASE:-}" ]]; then
  direct_status=0
  launch candidate-direct direct "$candidate" || direct_status=$?

  baseline_control() (
    set -euo pipefail
    [[ "$INTEL_CONTROL_BASE" =~ ^[a-f0-9]{40}$ ]] || exit 1
    git fetch --no-tags --depth=1 origin "$INTEL_CONTROL_BASE"
    base="$scratch/base-source"
    mkdir "$base"
    git archive "$INTEL_CONTROL_BASE" | tar -xf - -C "$base"
    ln -s "$repo/target" "$base/target"
    cd "$base"
    base_version="$(cargo metadata --locked --no-deps --format-version=1 |
      python3 -c 'import json, sys; print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"] == "termy"))')"
    ./scripts/build-dmg.sh --arch x86_64 --target "$target" --version "$base_version"
    dmg="dist/Termy-$base_version-macos-x86_64.dmg"
    mount="$scratch/base-mount"
    mkdir "$mount"
    hdiutil verify "$dmg"
    hdiutil attach -readonly -nobrowse -mountpoint "$mount" "$dmg"
    trap 'hdiutil detach "$mount"' EXIT
    ditto "$mount/Termy.app" "$scratch/Base.app"
    lipo "$scratch/Base.app/Contents/MacOS/termy" -verify_arch x86_64
    launch baseline-ordinary workspace "$scratch/Base.app"
  )
  set +e
  baseline_control
  base_status=$?
  set -e
  printf 'Intel launch statuses: ordinary=%s direct=%s baseline=%s CLI=%s\n' \
    "$ordinary_status" "$direct_status" "$base_status" "$cli_status"
  if (( ordinary_status != 0 || base_status != 0 )); then
    launch stock-window stock "$candidate" || true
  fi
fi

(( ordinary_status == 0 && cli_status == 0 ))
