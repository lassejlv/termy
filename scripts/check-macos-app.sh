#!/usr/bin/env bash
# Checks that a built Termy.app carries what macOS privacy prompts need, so programs run in Termy
# can ask for the microphone, camera, contacts, folders and the rest the way they do in Ghostty and
# iTerm2. Prints the evidence and fails on the first gap. macOS only; bash 3.2.
#
#   scripts/check-macos-app.sh Termy.app                  # layout, Info.plist, every executable
#   scripts/check-macos-app.sh --team TEAMID Termy.app    # also a Developer ID signature whose
#                                                         # designated requirement survives updates
#   scripts/check-macos-app.sh --host Termy.app           # also start the app's session host and
#                                                         # check TCC's responsible process (sudo)
#
# Checked: the bundle layout; a valid Info.plist bound to the signature, with every usage string
# below; every Mach-O executable in the bundle signed as com.lassevestergaard.termy with every
# entitlement below. --host starts the bundle's host from this shell under an isolated runtime
# directory and needs `sudo launchctl procinfo`: the host and the shell in its first pane must
# both name the host as their responsible process (crates/server/src/local/macos.rs), not this
# shell's terminal.
set -euo pipefail

bundle_id=com.lassevestergaard.termy

# Hardened-runtime resource entitlements, as Ghostty's macos/Ghostty.entitlements.
entitlements="
com.apple.security.automation.apple-events
com.apple.security.device.audio-input
com.apple.security.device.camera
com.apple.security.personal-information.addressbook
com.apple.security.personal-information.calendars
com.apple.security.personal-information.location
com.apple.security.personal-information.photos-library
"

# Usage strings TCC shows when a program in Termy asks (packaging/macos/Info.plist).
usage_keys="
NSAppDataUsageDescription
NSAppleEventsUsageDescription
NSAudioCaptureUsageDescription
NSBluetoothAlwaysUsageDescription
NSCalendarsFullAccessUsageDescription
NSCalendarsUsageDescription
NSCalendarsWriteOnlyAccessUsageDescription
NSCameraUsageDescription
NSContactsUsageDescription
NSDesktopFolderUsageDescription
NSDocumentsFolderUsageDescription
NSDownloadsFolderUsageDescription
NSFileProviderDomainUsageDescription
NSLocalNetworkUsageDescription
NSLocationAlwaysAndWhenInUseUsageDescription
NSLocationUsageDescription
NSLocationWhenInUseUsageDescription
NSMicrophoneUsageDescription
NSMotionUsageDescription
NSNetworkVolumesUsageDescription
NSPhotoLibraryAddUsageDescription
NSPhotoLibraryUsageDescription
NSRemindersFullAccessUsageDescription
NSRemindersUsageDescription
NSRemovableVolumesUsageDescription
NSSpeechRecognitionUsageDescription
NSSystemAdministrationUsageDescription
"

die() { echo "check-macos-app: $*" >&2; exit 1; }

team=""
host=0
while [ $# -gt 1 ]; do
  case "$1" in
    --team) [ $# -ge 3 ] || die "--team needs a value"; team="$2"; shift 2 ;;
    --host) host=1; shift ;;
    *) die "unknown argument: $1" ;;
  esac
done
[ $# -eq 1 ] || die "usage: $0 [--team TEAMID] [--host] Termy.app"
[ "$(uname -s)" = Darwin ] || die "this script runs on macOS"
app="$(cd "$1" && pwd)"
contents="$app/Contents"
plist="$contents/Info.plist"
buddy=/usr/libexec/PlistBuddy
work="$(mktemp -d "${TMPDIR:-/tmp}/termy-check.XXXXXX")"
trap 'rm -rf "$work"' EXIT

echo "== $app"
for path in Info.plist PkgInfo MacOS/termy Resources/termy.icns Resources/terminfo; do
  [ -e "$contents/$path" ] || die "missing Contents/$path"
done
[ -n "$(ls -A "$contents/Resources/terminfo")" ] || die "Contents/Resources/terminfo is empty"
echo "layout: ok"

plutil -lint "$plist"
[ "$("$buddy" -c 'Print :CFBundleIdentifier' "$plist")" = "$bundle_id" ] || die "CFBundleIdentifier isn't $bundle_id"
exe="$contents/MacOS/$("$buddy" -c 'Print :CFBundleExecutable' "$plist")"
[ -x "$exe" ] || die "CFBundleExecutable $exe isn't an executable"
for key in $usage_keys; do
  value="$("$buddy" -c "Print :$key" "$plist" 2>/dev/null)" || die "Info.plist lacks $key"
  case "$value" in
    *Termy*) printf '%-44s %s\n' "$key" "$value" ;;
    *) die "$key doesn't name Termy: $value" ;;
  esac
done

codesign --verify --deep --strict --verbose=2 "$app"
codesign -dv --verbose=2 "$app" > "$work/sig.txt" 2>&1
grep -E '^(Identifier|Format|CodeDirectory|Info.plist|TeamIdentifier)' "$work/sig.txt"
grep -qx "Identifier=$bundle_id" "$work/sig.txt" || die "the app isn't signed as $bundle_id"
grep -q '^Info.plist entries=' "$work/sig.txt" || die "Info.plist isn't bound to the signature"

if [ -n "$team" ]; then
  grep -q 'flags=.*runtime' "$work/sig.txt" || die "the hardened runtime is not on"
  codesign -d -r- "$app" > "$work/req.txt" 2>&1
  grep '^designated' "$work/req.txt"
  # TCC stores this requirement with each grant (Full Disk Access too): it names the bundle id and
  # team, not a hash of this build, so the next signed version keeps the grants.
  grep -q "^designated => identifier \"$bundle_id\" and anchor apple generic" "$work/req.txt" \
    || die "the designated requirement doesn't name $bundle_id under Apple's anchor"
  grep -Eq "certificate leaf\[subject\.OU\] = \"?$team\"?" "$work/req.txt" \
    || die "the designated requirement doesn't name team $team"
fi

count=0
while IFS= read -r -d '' file; do
  case "$(file -b "$file")" in Mach-O*) ;; *) continue ;; esac
  count=$((count + 1))
  echo "-- entitlements of ${file#"$app/"}"
  codesign -d --entitlements - --xml "$file" 2>/dev/null > "$work/ent.plist" || true
  [ -s "$work/ent.plist" ] || die "${file#"$app/"} has no entitlements"
  plutil -convert xml1 -o - "$work/ent.plist"
  for key in $entitlements; do
    [ "$("$buddy" -c "Print :$key" "$work/ent.plist" 2>/dev/null)" = true ] \
      || die "${file#"$app/"} lacks the entitlement $key"
  done
  codesign -dv "$file" > "$work/file-sig.txt" 2>&1
  grep -qx "Identifier=$bundle_id" "$work/file-sig.txt" \
    || die "${file#"$app/"} isn't signed as $bundle_id, so TCC wouldn't count it as Termy"
done < <(find "$contents" -type f -perm -u+x -print0)
[ "$count" -ge 1 ] || die "no Mach-O executable in the bundle"
echo "executables: $count, every one with all entitlements"

if [ "$host" -eq 1 ]; then
  # Prints the responsible pid launchctl reports for a process.
  responsible() {
    local info
    info="$(sudo -n launchctl procinfo "$1" 2>&1)" || { echo "$info" >&2; die "launchctl procinfo $1 failed"; }
    printf '%s\n' "$info" > "$work/proc.txt"
    grep -E '^[[:space:]]*responsible (pid|path)' "$work/proc.txt" >&2 || true
    sed -n 's/^[[:space:]]*responsible pid = \([0-9]*\).*/\1/p' "$work/proc.txt"
  }
  run="$work/run"
  mkdir -m 700 "$run"
  export TERMY_RUNTIME_DIR="$run"
  echo "-- this shell ($$), for contrast"
  responsible $$ > /dev/null
  "$exe" server start
  host_pid="$("$exe" server status --json | sed -n 's/.*"pid":\([0-9]*\).*/\1/p')"
  [ -n "$host_pid" ] || die "no host pid from server status"
  "$exe" ctl session new tcc-check > /dev/null
  pane_pid=""
  for _ in 1 2 3 4 5 6 7 8 9 10; do
    listing="$("$exe" ctl ls --json)"
    pane_pid="$(printf '%s\n' "$listing" | sed -n 's/.*"pid":\([0-9]*\).*/\1/p')"
    [ -n "$pane_pid" ] && break
    sleep 0.5
  done
  [ -n "$pane_pid" ] || die "no pane pid from ctl ls"
  echo "-- host $host_pid"
  host_resp="$(responsible "$host_pid")"
  echo "-- pane shell $pane_pid"
  pane_resp="$(responsible "$pane_pid")"
  "$exe" server stop --yes > /dev/null || true
  [ "$host_resp" = "$host_pid" ] || die "the host's responsible process is $host_resp, not itself ($host_pid)"
  [ "$pane_resp" = "$host_pid" ] || die "the pane's responsible process is $pane_resp, not the host ($host_pid)"
  echo "responsible process: the host ($host_pid) for itself and its panes"
fi
echo "ok: $app"
