#!/usr/bin/env bash
set -euo pipefail

# Build the GPUI `termy` app into a drag-to-Applications macOS DMG.
#
# Signing and notarization are optional: without a signing identity this
# produces an unsigned DMG; with one it signs (and, if credentials are
# available, notarizes + staples) the bundle and disk image.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

usage() {
  cat <<EOF
Usage: $0 [options]

Build the GPUI Termy app as a drag-to-Applications DMG.

Build options:
  --version VERSION       Version (default: read from crates/desktop_app/Cargo.toml)
  --arch ARCH             Architecture: arm64 or x86_64 (default: host)
  --target TARGET         Target triple (aarch64-apple-darwin or x86_64-apple-darwin)
  --no-layout             Skip Finder icon-layout customization
  --prepare-app           Build and assemble the app without signing or making a DMG
  --prebuilt-app PATH     Package an already assembled Termy.app without running Cargo

Signing options (optional — omit for an unsigned DMG):
  --sign-identity NAME    Developer ID Application identity (enables signing)
  --entitlements PATH     Entitlements plist for app signing (default: scripts/macos/termy.entitlements; pass "" to disable)
  --no-sign-dmg           Sign the app but not the final DMG

Notarization options (require a signing identity):
  --notary-profile NAME   notarytool keychain profile name
  --notary-key PATH       App Store Connect API key file (.p8)
  --notary-key-id ID      App Store Connect API key ID
  --notary-issuer UUID    App Store Connect issuer ID
  --no-notarize           Skip notarization + stapling even when credentials exist

  --help, -h              Show this help message

Environment variable defaults:
  TERMY_SIGN_IDENTITY  TERMY_ENTITLEMENTS
  TERMY_NOTARY_PROFILE TERMY_NOTARY_KEY TERMY_NOTARY_KEY_ID TERMY_NOTARY_ISSUER
  TERMY_SPARKLE_FEED_URL TERMY_SPARKLE_PUBLIC_ED_KEY

Output:
  dist/Termy-<version>-macos-<arch>[-signed].dmg
EOF
}

die() { echo "Error: $*" >&2; exit 1; }
log() { echo "==> $*"; }
require_cmd() { command -v "$1" >/dev/null 2>&1 || die "'$1' is required"; }

read_version_from_cargo_toml() {
  awk '
    /^\[package\]$/ { in_package = 1; next }
    /^\[/ && in_package { exit }
    in_package && $1 == "version" {
      gsub(/"/, "", $3)
      print $3
      exit
    }
  ' "$REPO_ROOT/crates/desktop_app/Cargo.toml"
}

arch_to_target() {
  case "$1" in
    arm64|aarch64) echo "aarch64-apple-darwin" ;;
    x86_64|amd64) echo "x86_64-apple-darwin" ;;
    *) return 1 ;;
  esac
}

target_to_arch() {
  case "$1" in
    aarch64-apple-darwin) echo "arm64" ;;
    x86_64-apple-darwin) echo "x86_64" ;;
    *) return 1 ;;
  esac
}

ensure_termy_url_scheme() {
  local plist_path="$1/Contents/Info.plist"
  local plist_buddy="/usr/libexec/PlistBuddy"

  [[ -f "$plist_path" ]] || die "App bundle Info.plist not found at $plist_path"
  [[ -x "$plist_buddy" ]] || die "PlistBuddy is required to patch $plist_path"

  "$plist_buddy" -c "Delete :CFBundleURLTypes" "$plist_path" >/dev/null 2>&1 || true
  "$plist_buddy" -c "Add :CFBundleURLTypes array" "$plist_path"
  "$plist_buddy" -c "Add :CFBundleURLTypes:0 dict" "$plist_path"
  "$plist_buddy" -c "Add :CFBundleURLTypes:0:CFBundleURLName string com.lassevestergaard.termy.deeplink" "$plist_path"
  "$plist_buddy" -c "Add :CFBundleURLTypes:0:CFBundleURLSchemes array" "$plist_path"
  "$plist_buddy" -c "Add :CFBundleURLTypes:0:CFBundleURLSchemes:0 string termy" "$plist_path"
  /usr/bin/plutil -lint "$plist_path" >/dev/null
}

ensure_folder_document_type() {
  local plist_path="$1/Contents/Info.plist"
  local plist_buddy="/usr/libexec/PlistBuddy"

  [[ -f "$plist_path" ]] || die "App bundle Info.plist not found at $plist_path"
  [[ -x "$plist_buddy" ]] || die "PlistBuddy is required to patch $plist_path"

  "$plist_buddy" -c "Delete :CFBundleDocumentTypes" "$plist_path" >/dev/null 2>&1 || true
  "$plist_buddy" -c "Add :CFBundleDocumentTypes array" "$plist_path"
  "$plist_buddy" -c "Add :CFBundleDocumentTypes:0 dict" "$plist_path"
  "$plist_buddy" -c "Add :CFBundleDocumentTypes:0:CFBundleTypeName string Folder" "$plist_path"
  "$plist_buddy" -c "Add :CFBundleDocumentTypes:0:CFBundleTypeRole string Viewer" "$plist_path"
  "$plist_buddy" -c "Add :CFBundleDocumentTypes:0:LSHandlerRank string Alternate" "$plist_path"
  "$plist_buddy" -c "Add :CFBundleDocumentTypes:0:LSItemContentTypes array" "$plist_path"
  "$plist_buddy" -c "Add :CFBundleDocumentTypes:0:LSItemContentTypes:0 string public.folder" "$plist_path"
  "$plist_buddy" -c "Add :CFBundleDocumentTypes:0:LSItemContentTypes:1 string public.directory" "$plist_path"
  "$plist_buddy" -c "Add :CFBundleDocumentTypes:1 dict" "$plist_path"
  "$plist_buddy" -c "Add :CFBundleDocumentTypes:1:CFBundleTypeRole string Shell" "$plist_path"
  "$plist_buddy" -c "Add :CFBundleDocumentTypes:1:LSHandlerRank string Alternate" "$plist_path"
  "$plist_buddy" -c "Add :CFBundleDocumentTypes:1:LSItemContentTypes array" "$plist_path"
  "$plist_buddy" -c "Add :CFBundleDocumentTypes:1:LSItemContentTypes:0 string public.unix-executable" "$plist_path"
  /usr/bin/plutil -lint "$plist_path" >/dev/null
}

install_finder_open_tab_service() {
  local app_path="$1"
  local exe_path="$app_path/Contents/MacOS/$APP_NAME"
  local service_root="$app_path/Contents/Library/Services/Open new Termy tab here.workflow"
  local service_contents="$service_root/Contents"
  local info_source="$REPO_ROOT/scripts/file-manager/macos/Info.plist"
  local workflow_source="$REPO_ROOT/scripts/file-manager/macos/document.wflow"

  [[ -x "$exe_path" ]] || die "App binary not found at $exe_path"
  [[ -f "$info_source" ]] || die "Finder service Info.plist not found at $info_source"
  [[ -f "$workflow_source" ]] || die "Finder service workflow not found at $workflow_source"

  mkdir -p "$service_contents"
  cp "$info_source" "$service_contents/Info.plist"
  cp "$workflow_source" "$service_contents/document.wflow"
  /usr/bin/plutil -lint "$service_contents/Info.plist" "$service_contents/document.wflow" >/dev/null
}

ensure_local_network_usage_description() {
  local plist_path="$1/Contents/Info.plist"
  local plist_buddy="/usr/libexec/PlistBuddy"

  [[ -f "$plist_path" ]] || die "App bundle Info.plist not found at $plist_path"
  [[ -x "$plist_buddy" ]] || die "PlistBuddy is required to patch $plist_path"

  "$plist_buddy" -c "Delete :NSLocalNetworkUsageDescription" "$plist_path" >/dev/null 2>&1 || true
  "$plist_buddy" -c "Add :NSLocalNetworkUsageDescription string Termy uses the local network to connect to devices and services on your LAN, such as SSH hosts." "$plist_path"
  /usr/bin/plutil -lint "$plist_path" >/dev/null
}

ensure_bluetooth_usage_description() {
  local plist_path="$1/Contents/Info.plist"
  local plist_buddy="/usr/libexec/PlistBuddy"

  [[ -f "$plist_path" ]] || die "App bundle Info.plist not found at $plist_path"
  [[ -x "$plist_buddy" ]] || die "PlistBuddy is required to patch $plist_path"

  "$plist_buddy" -c "Delete :NSBluetoothAlwaysUsageDescription" "$plist_path" >/dev/null 2>&1 || true
  "$plist_buddy" -c "Add :NSBluetoothAlwaysUsageDescription string Termy uses Bluetooth so terminal sessions and tools can discover and communicate with Bluetooth devices." "$plist_path"
  "$plist_buddy" -c "Delete :NSBluetoothPeripheralUsageDescription" "$plist_path" >/dev/null 2>&1 || true
  "$plist_buddy" -c "Add :NSBluetoothPeripheralUsageDescription string Termy uses Bluetooth so terminal sessions and tools can discover and communicate with Bluetooth devices." "$plist_path"
  /usr/bin/plutil -lint "$plist_path" >/dev/null
}

ensure_microphone_usage_description() {
  local plist_path="$1/Contents/Info.plist"
  local plist_buddy="/usr/libexec/PlistBuddy"

  [[ -f "$plist_path" ]] || die "App bundle Info.plist not found at $plist_path"
  [[ -x "$plist_buddy" ]] || die "PlistBuddy is required to patch $plist_path"

  "$plist_buddy" -c "Delete :NSMicrophoneUsageDescription" "$plist_path" >/dev/null 2>&1 || true
  "$plist_buddy" -c "Add :NSMicrophoneUsageDescription string Termy uses the microphone so terminal sessions and tools can record or process audio input." "$plist_path"
  /usr/bin/plutil -lint "$plist_path" >/dev/null
}

ensure_app_icon() {
  local app_path="$1"
  local plist_path="$app_path/Contents/Info.plist"
  local resources_dir="$app_path/Contents/Resources"
  local plist_buddy="/usr/libexec/PlistBuddy"
  local icns_source="$REPO_ROOT/assets/termy.icns"

  [[ -f "$icns_source" ]] || die "App icon not found at $icns_source"
  [[ -f "$plist_path" ]] || die "App bundle Info.plist not found at $plist_path"
  [[ -x "$plist_buddy" ]] || die "PlistBuddy is required to patch $plist_path"

  mkdir -p "$resources_dir"
  cp "$icns_source" "$resources_dir/termy.icns"

  "$plist_buddy" -c "Delete :CFBundleIconFile" "$plist_path" >/dev/null 2>&1 || true
  "$plist_buddy" -c "Add :CFBundleIconFile string termy" "$plist_path"
  /usr/bin/plutil -lint "$plist_path" >/dev/null
}

# Sparkle (macOS auto updates). The private half of this EdDSA key is the
# SPARKLE_ED_PRIVATE_KEY GitHub Actions secret, used to sign each release DMG.
SPARKLE_PUBLIC_ED_KEY="${TERMY_SPARKLE_PUBLIC_ED_KEY:-1hTfFqyrg+XaxfZ5ywbvd20aT5YXvL15BschCg2L57o=}"
SPARKLE_FEED_URL="${TERMY_SPARKLE_FEED_URL:-}"
SPARKLE_CHECK_INTERVAL_SECONDS=21600

embed_sparkle() {
  local app_path="$1"
  local plist_path="$app_path/Contents/Info.plist"
  local plist_buddy="/usr/libexec/PlistBuddy"
  local frameworks_dir="$app_path/Contents/Frameworks"
  local sparkle_dir framework

  sparkle_dir="$("$SCRIPT_DIR/fetch-sparkle.sh")"
  framework="$frameworks_dir/Sparkle.framework"
  mkdir -p "$frameworks_dir"
  rm -rf "$framework"
  ditto "$sparkle_dir/Sparkle.framework" "$framework"
  # The XPC services are only needed by sandboxed apps; Termy is not sandboxed.
  rm -rf "$framework/Versions/B/XPCServices" "$framework/XPCServices"

  "$plist_buddy" -c "Delete :SUFeedURL" "$plist_path" >/dev/null 2>&1 || true
  "$plist_buddy" -c "Add :SUFeedURL string $SPARKLE_FEED_URL" "$plist_path"
  "$plist_buddy" -c "Delete :SUPublicEDKey" "$plist_path" >/dev/null 2>&1 || true
  "$plist_buddy" -c "Add :SUPublicEDKey string $SPARKLE_PUBLIC_ED_KEY" "$plist_path"
  # Checks are on by default (no first-run prompt); the app applies the
  # auto_update setting at launch.
  "$plist_buddy" -c "Delete :SUEnableAutomaticChecks" "$plist_path" >/dev/null 2>&1 || true
  "$plist_buddy" -c "Add :SUEnableAutomaticChecks bool true" "$plist_path"
  "$plist_buddy" -c "Delete :SUScheduledCheckInterval" "$plist_path" >/dev/null 2>&1 || true
  "$plist_buddy" -c "Add :SUScheduledCheckInterval integer $SPARKLE_CHECK_INTERVAL_SECONDS" "$plist_path"
  /usr/bin/plutil -lint "$plist_path" >/dev/null
}

# Sign Sparkle's nested code inside-out, before the enclosing app.
sign_sparkle() {
  local framework="$1/Contents/Frameworks/Sparkle.framework"
  local args=(--force --options runtime --timestamp --sign "$SIGN_IDENTITY")
  codesign "${args[@]}" "$framework/Versions/B/Autoupdate"
  codesign "${args[@]}" "$framework/Versions/B/Updater.app"
  codesign "${args[@]}" "$framework"
}

prepare_app() {
  require_cmd cargo
  require_cmd ditto
  cargo bundle --version >/dev/null 2>&1 || die "cargo-bundle not found. Install with: cargo install cargo-bundle --version 0.9.0 --locked"

  if [[ ! -f "$REPO_ROOT/assets/termy.icns" || "$REPO_ROOT/assets/termy_icon@1024px.png" -nt "$REPO_ROOT/assets/termy.icns" ]]; then
    log "Generating app icon"
    "$SCRIPT_DIR/generate-icon.sh"
  fi

  log "Building $APP_NAME v$VERSION for $ARCH ($TARGET)"
  (
    cd "$REPO_ROOT"
    cargo build --locked --release --target "$TARGET" -p termy -p termy_cli
    CARGO_BUNDLE_SKIP_BUILD=1 cargo bundle --release --format osx --target "$TARGET" --package termy
  )
  [[ -d "$APP_PATH" ]] || die "Could not find built app bundle at $APP_PATH"
  [[ -f "$CLI_BINARY_PATH" ]] || die "CLI binary not found at $CLI_BINARY_PATH"

  log "Installing termy-cli into app bundle"
  cp "$CLI_BINARY_PATH" "$APP_PATH/Contents/MacOS/termy-cli"
  chmod +x "$APP_PATH/Contents/MacOS/termy-cli"

  ensure_termy_url_scheme "$APP_PATH"
  ensure_folder_document_type "$APP_PATH"
  ensure_local_network_usage_description "$APP_PATH"
  ensure_bluetooth_usage_description "$APP_PATH"
  ensure_microphone_usage_description "$APP_PATH"
  install_finder_open_tab_service "$APP_PATH"
  ensure_app_icon "$APP_PATH"

  log "Embedding Sparkle updater (feed: $SPARKLE_FEED_URL)"
  embed_sparkle "$APP_PATH"
}

VERSION=""
ARCH=""
TARGET=""
SKIP_LAYOUT=0
PREPARE_APP=0
PREBUILT_APP=""

SIGN_IDENTITY="${TERMY_SIGN_IDENTITY:-}"
DEFAULT_ENTITLEMENTS="$REPO_ROOT/scripts/macos/termy.entitlements"
ENTITLEMENTS_EXPLICIT=0
[[ -n "${TERMY_ENTITLEMENTS+x}" ]] && ENTITLEMENTS_EXPLICIT=1
ENTITLEMENTS="${TERMY_ENTITLEMENTS-$DEFAULT_ENTITLEMENTS}"
NOTARY_PROFILE="${TERMY_NOTARY_PROFILE:-}"
NOTARY_KEY="${TERMY_NOTARY_KEY:-}"
NOTARY_KEY_ID="${TERMY_NOTARY_KEY_ID:-}"
NOTARY_ISSUER="${TERMY_NOTARY_ISSUER:-}"
NOTARIZE=1
SIGN_DMG=1

while [[ $# -gt 0 ]]; do
  case "$1" in
    --version) [[ $# -ge 2 ]] || die "--version requires a value"; VERSION="$2"; shift 2 ;;
    --arch) [[ $# -ge 2 ]] || die "--arch requires a value"; ARCH="$2"; shift 2 ;;
    --target) [[ $# -ge 2 ]] || die "--target requires a value"; TARGET="$2"; shift 2 ;;
    --sign-identity) [[ $# -ge 2 ]] || die "--sign-identity requires a value"; SIGN_IDENTITY="$2"; shift 2 ;;
    --entitlements) [[ $# -ge 2 ]] || die "--entitlements requires a value"; ENTITLEMENTS="$2"; ENTITLEMENTS_EXPLICIT=1; shift 2 ;;
    --notary-profile) [[ $# -ge 2 ]] || die "--notary-profile requires a value"; NOTARY_PROFILE="$2"; shift 2 ;;
    --notary-key) [[ $# -ge 2 ]] || die "--notary-key requires a value"; NOTARY_KEY="$2"; shift 2 ;;
    --notary-key-id) [[ $# -ge 2 ]] || die "--notary-key-id requires a value"; NOTARY_KEY_ID="$2"; shift 2 ;;
    --notary-issuer) [[ $# -ge 2 ]] || die "--notary-issuer requires a value"; NOTARY_ISSUER="$2"; shift 2 ;;
    --no-notarize) NOTARIZE=0; shift ;;
    --no-sign-dmg) SIGN_DMG=0; shift ;;
    --no-layout) SKIP_LAYOUT=1; shift ;;
    --prepare-app) PREPARE_APP=1; shift ;;
    --prebuilt-app) [[ $# -ge 2 && -n "$2" ]] || die "--prebuilt-app requires a path"; PREBUILT_APP="$2"; shift 2 ;;
    --help|-h) usage; exit 0 ;;
    *) die "Unknown option: $1 (use --help)" ;;
  esac
done

if [[ -z "$VERSION" ]]; then
  VERSION="$(read_version_from_cargo_toml)"
  [[ -n "$VERSION" ]] || die "Could not read version from crates/desktop_app/Cargo.toml"
fi
bash "$SCRIPT_DIR/validate-release-version.sh" "${VERSION#v}"

if [[ "$PREPARE_APP" -eq 1 ]]; then
  [[ -z "$PREBUILT_APP" ]] || die "Choose either --prepare-app or --prebuilt-app"
  [[ -z "$SIGN_IDENTITY$NOTARY_PROFILE$NOTARY_KEY$NOTARY_KEY_ID$NOTARY_ISSUER" ]] || die "--prepare-app must run without signing credentials"
fi

if [[ -z "$ARCH" && -z "$TARGET" ]]; then
  ARCH="$(uname -m)"
fi
if [[ -n "$ARCH" && -z "$TARGET" ]]; then
  TARGET="$(arch_to_target "$ARCH")" || die "Unsupported architecture: $ARCH"
fi
if [[ -n "$TARGET" && -z "$ARCH" ]]; then
  ARCH="$(target_to_arch "$TARGET")" || die "Unsupported target: $TARGET"
fi
if [[ -n "$ARCH" && -n "$TARGET" ]]; then
  EXPECTED_TARGET="$(arch_to_target "$ARCH")" || die "Unsupported architecture: $ARCH"
  [[ "$EXPECTED_TARGET" == "$TARGET" ]] || die "Mismatched --arch ($ARCH) and --target ($TARGET)"
fi

SIGN=0
if [[ -n "$SIGN_IDENTITY" ]]; then
  SIGN=1
else
  # Nothing to sign with — disable downstream signing/notarization cleanly.
  NOTARIZE=0
  SIGN_DMG=0
  IGNORED_SIGN_OPTS="$NOTARY_PROFILE$NOTARY_KEY$NOTARY_KEY_ID$NOTARY_ISSUER"
  [[ "$ENTITLEMENTS_EXPLICIT" -eq 1 ]] && IGNORED_SIGN_OPTS+="$ENTITLEMENTS"
  if [[ -n "$IGNORED_SIGN_OPTS" ]]; then
    log "No signing identity set; ignoring signing/notarization options (unsigned build)"
  fi
fi

# Resolve notarization credential mode up front so we fail fast on bad input.
NOTARY_MODE=""
if [[ "$NOTARIZE" -eq 1 ]]; then
  if [[ -n "$NOTARY_PROFILE" && -n "$NOTARY_KEY$NOTARY_KEY_ID$NOTARY_ISSUER" ]]; then
    die "Use either --notary-profile OR the API-key flags, not both"
  elif [[ -n "$NOTARY_PROFILE" ]]; then
    NOTARY_MODE="profile"
  elif [[ -n "$NOTARY_KEY$NOTARY_KEY_ID$NOTARY_ISSUER" ]]; then
    [[ -n "$NOTARY_KEY" ]] || die "Missing --notary-key (or TERMY_NOTARY_KEY)"
    [[ -n "$NOTARY_KEY_ID" ]] || die "Missing --notary-key-id (or TERMY_NOTARY_KEY_ID)"
    [[ -n "$NOTARY_ISSUER" ]] || die "Missing --notary-issuer (or TERMY_NOTARY_ISSUER)"
    [[ -f "$NOTARY_KEY" ]] || die "Notary API key file not found: $NOTARY_KEY"
    NOTARY_MODE="apikey"
  else
    # Signing without notarization credentials is a valid (ad-hoc) flow.
    NOTARIZE=0
    log "No notarization credentials provided; skipping notarization"
  fi
fi

if [[ "$SIGN" -eq 1 && -n "$ENTITLEMENTS" ]]; then
  [[ -f "$ENTITLEMENTS" ]] || die "Entitlements file not found: $ENTITLEMENTS"
  /usr/bin/plutil -lint "$ENTITLEMENTS" >/dev/null || die "Invalid entitlements plist: $ENTITLEMENTS"
fi

# One feed per architecture, served from the latest GitHub release.
[[ -n "$SPARKLE_FEED_URL" ]] || SPARKLE_FEED_URL="https://github.com/lassejlv/termy/releases/latest/download/appcast-$ARCH.xml"

APP_NAME="Termy"
SUFFIX=""
[[ "$SIGN" -eq 1 ]] && SUFFIX="-signed"
DMG_NAME="${APP_NAME}-${VERSION}-macos-${ARCH}${SUFFIX}"
VOLUME_NAME="${APP_NAME}-${VERSION}"

TARGET_RELEASE_DIR="$REPO_ROOT/target/$TARGET/release"
CLI_BINARY_PATH="$TARGET_RELEASE_DIR/termy-cli"
APP_PATH="${PREBUILT_APP:-$TARGET_RELEASE_DIR/bundle/osx/$APP_NAME.app}"
DIST_DIR="$REPO_ROOT/dist"
DMG_ROOT="$REPO_ROOT/target/dmg-root-$ARCH"
RW_DMG="$DIST_DIR/${DMG_NAME}-rw.dmg"
OUTPUT_DMG="$DIST_DIR/${DMG_NAME}.dmg"

if [[ "$PREPARE_APP" -eq 1 ]]; then
  prepare_app
  exit 0
fi

require_cmd hdiutil
require_cmd ditto

if [[ "$SIGN" -eq 1 ]]; then
  require_cmd codesign
  require_cmd security
  require_cmd xattr
  if ! security find-identity -v -p codesigning | grep -F "$SIGN_IDENTITY" >/dev/null 2>&1; then
    security find-identity -v -p codesigning >&2 || true
    die "Signing identity not found in keychain: $SIGN_IDENTITY"
  fi
fi
if [[ "$NOTARIZE" -eq 1 ]]; then
  require_cmd xcrun
  require_cmd spctl
  xcrun notarytool --help >/dev/null 2>&1 || die "xcrun notarytool is required for notarization"
fi

if [[ -z "$PREBUILT_APP" ]]; then
  prepare_app
else
  [[ -x "$APP_PATH/Contents/MacOS/termy" && -x "$APP_PATH/Contents/MacOS/termy-cli" ]] || die "Missing Termy executables in $APP_PATH"
fi

if [[ "$SIGN" -eq 1 ]]; then
  log "Signing app bundle with: $SIGN_IDENTITY"
  xattr -rc "$APP_PATH"
  sign_sparkle "$APP_PATH"
  CODESIGN_ARGS=(--force --options runtime --timestamp --sign "$SIGN_IDENTITY")
  [[ -n "$ENTITLEMENTS" ]] && CODESIGN_ARGS+=(--entitlements "$ENTITLEMENTS")
  # The bundled CLI is a separate executable that can host detached multiplexer sessions.
  # Sign it with the same runtime options and entitlements before the enclosing app.
  codesign "${CODESIGN_ARGS[@]}" "$APP_PATH/Contents/MacOS/termy-cli"
  codesign "${CODESIGN_ARGS[@]}" "$APP_PATH"
  codesign --verify --deep --strict --verbose=2 "$APP_PATH"
else
  # Removing the XPC services broke Sparkle's own seal; re-seal it ad hoc.
  codesign --force --sign - "$APP_PATH/Contents/Frameworks/Sparkle.framework"
fi

log "Preparing DMG staging folder"
rm -rf "$DMG_ROOT"
mkdir -p "$DMG_ROOT" "$DIST_DIR"
ditto "$APP_PATH" "$DMG_ROOT/$APP_NAME.app"
if [[ "$SIGN" -eq 1 ]]; then
  codesign --verify --deep --strict --verbose=2 "$DMG_ROOT/$APP_NAME.app"
fi
ln -s /Applications "$DMG_ROOT/Applications"

log "Creating temporary DMG"
rm -f "$RW_DMG" "$OUTPUT_DMG"
hdiutil create \
  -volname "$VOLUME_NAME" \
  -srcfolder "$DMG_ROOT" \
  -ov \
  -fs HFS+ \
  -format UDRW \
  "$RW_DMG" >/dev/null

DEVICE=""
cleanup() {
  if [[ -n "${DEVICE:-}" ]]; then
    hdiutil detach "$DEVICE" -quiet >/dev/null 2>&1 || true
  fi
  rm -rf "$DMG_ROOT"
}
trap cleanup EXIT

ATTACH_INFO="$(hdiutil attach -readwrite -noverify -noautoopen "$RW_DMG")"
ATTACH_LINE="$(printf '%s\n' "$ATTACH_INFO" | awk '/\/Volumes\// {print; exit}')"
DEVICE="${ATTACH_LINE%%[[:space:]]*}"
MOUNT_POINT="$(printf '%s\n' "$ATTACH_LINE" | sed -E 's@.*(/Volumes/.*)$@\1@')"
[[ -n "$DEVICE" && -n "$MOUNT_POINT" && -d "$MOUNT_POINT" ]] || die "Failed to mount temporary DMG. hdiutil output: $ATTACH_INFO"

if [[ "$SKIP_LAYOUT" -eq 0 && -x "/usr/bin/osascript" ]]; then
  log "Applying Finder layout"
  if ! /usr/bin/osascript <<EOF
tell application "Finder"
  tell disk "$VOLUME_NAME"
    open
    set current view of container window to icon view
    set toolbar visible of container window to false
    set statusbar visible of container window to false
    set bounds of container window to {120, 120, 660, 440}
    set opts to the icon view options of container window
    set arrangement of opts to not arranged
    set icon size of opts to 128
    set text size of opts to 12
    set position of item "$APP_NAME.app" to {150, 180}
    set position of item "Applications" to {390, 180}
    update without registering applications
    delay 1
    close
  end tell
end tell
EOF
  then
    echo "Warning: Finder layout customization failed; continuing without layout tweaks" >&2
  fi
else
  log "Skipping Finder layout customization"
fi

hdiutil detach "$DEVICE" -quiet
DEVICE=""

log "Converting to compressed DMG"
hdiutil convert "$RW_DMG" -format UDZO -imagekey zlib-level=9 -o "$OUTPUT_DMG" >/dev/null
rm -f "$RW_DMG"

if [[ "$SIGN" -eq 1 && "$SIGN_DMG" -eq 1 ]]; then
  log "Signing DMG"
  codesign --force --timestamp --sign "$SIGN_IDENTITY" "$OUTPUT_DMG"
  codesign --verify --verbose=2 "$OUTPUT_DMG"
fi

if [[ "$NOTARIZE" -eq 1 ]]; then
  log "Submitting DMG for notarization"
  NOTARY_ARGS=()
  if [[ "$NOTARY_MODE" == "profile" ]]; then
    NOTARY_ARGS+=(--keychain-profile "$NOTARY_PROFILE")
  else
    NOTARY_ARGS+=(--key "$NOTARY_KEY" --key-id "$NOTARY_KEY_ID" --issuer "$NOTARY_ISSUER")
  fi
  xcrun notarytool submit "$OUTPUT_DMG" "${NOTARY_ARGS[@]}" --wait

  log "Stapling notarization ticket"
  xcrun stapler staple "$OUTPUT_DMG"
  xcrun stapler validate "$OUTPUT_DMG"

  log "Assessing final DMG with Gatekeeper"
  spctl --assess --type open --context context:primary-signature --verbose=2 "$OUTPUT_DMG"
fi

echo "Done: $OUTPUT_DMG"
