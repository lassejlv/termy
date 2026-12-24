#!/usr/bin/env bash
# Builds a universal (arm64 + x86_64, the default) or single-arch Termy.app, signs it with the
# hardened runtime, notarizes and staples it, and wraps it in a DMG (with an Applications link)
# and a ZIP. macOS only.
#
#   scripts/package-macos.sh --no-sign                  # unsigned dry run: ad-hoc signed app, DMG, ZIP
#   scripts/package-macos.sh --identity "Developer ID Application: NAME (TEAMID)"
#   scripts/package-macos.sh --identity ID --no-notarize --arch arm64
#
# Options: --arch universal|arm64|x86_64 (default universal; names the outputs
# Termy-X.Y.Z-macos-<arch>), --profile P (default dist), --no-build (reuse
# target/<triple>/P/termy), --out DIR (default target/package). The identity can also come from
# TERMY_SIGN_IDENTITY. CARGO picks the cargo binary (default: cargo on PATH).
#
# --blood packages the Blood app (blood/app) instead, into blood/.out/package: the same bundle,
# signature and files, for arm64 only (Blood has no Intel Mac target) and macOS 15 or newer. Needs
# blood/tools/setup.sh in place of cargo and the Rust targets; docs/MACOS-BLOOD.md has the steps.
#
# Notarization credentials, one of:
#   TERMY_NOTARY_PROFILE                                    a `notarytool store-credentials` profile
#   TERMY_NOTARY_KEY, TERMY_NOTARY_KEY_ID, TERMY_NOTARY_ISSUER   an App Store Connect API key (.p8)
# (scripts/setup-macos-signing.sh imports the same API key and certificate on a CI runner.)
#
# The signed app must pass scripts/check-macos-app.sh (usage strings, entitlements, layout).
#
# Needs Xcode command line tools (lipo, codesign, hdiutil, ditto, xcrun) and the Rust targets of
# the chosen arch: rustup target add aarch64-apple-darwin x86_64-apple-darwin. Written for the
# bash 3.2 macOS ships.
set -euo pipefail

die() { echo "package-macos: $*" >&2; exit 1; }
log() { echo "==> $*" >&2; }

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
profile=dist
blood=0
build=1
sign=1
notarize=1
out=""
arch=""
cargo="${CARGO:-cargo}"
identity="${TERMY_SIGN_IDENTITY:-}"
while [ $# -gt 0 ]; do
  case "$1" in
    --blood) blood=1; shift ;;
    --no-sign) sign=0; notarize=0; shift ;;
    --no-notarize) notarize=0; shift ;;
    --arch) [ $# -ge 2 ] || die "--arch needs a value"; arch="$2"; shift 2 ;;
    --identity) [ $# -ge 2 ] || die "--identity needs a value"; identity="$2"; shift 2 ;;
    --profile) [ $# -ge 2 ] || die "--profile needs a value"; profile="$2"; shift 2 ;;
    --no-build) build=0; shift ;;
    --out) [ $# -ge 2 ] || die "--out needs a value"; out="$2"; shift 2 ;;
    -h|--help) sed -n '2,28p' "$0"; exit 0 ;;
    *) die "unknown argument: $1" ;;
  esac
done

if [ "$blood" -eq 1 ]; then
  arch="${arch:-arm64}"
  out="${out:-$root/blood/.out/package}"
  [ "$arch" = arm64 ] || die "the Blood app builds for arm64 only, not: $arch"
  min_macos=15.0
else
  arch="${arch:-universal}"
  out="${out:-$root/target/package}"
  min_macos=13.0
fi
case "$arch" in
  universal) targets="aarch64-apple-darwin x86_64-apple-darwin"; lipo_archs="arm64 x86_64" ;;
  arm64) targets=aarch64-apple-darwin; lipo_archs=arm64 ;;
  x86_64) targets=x86_64-apple-darwin; lipo_archs=x86_64 ;;
  *) die "--arch must be universal, arm64 or x86_64, not: $arch" ;;
esac

[ "$(uname -s)" = Darwin ] || die "this script runs on macOS"
if [ "$blood" -eq 1 ]; then
  export PATH="$HOME/.blood/bin:$PATH"
  command -v blood >/dev/null || die "blood is required: run blood/tools/setup.sh"
else
  command -v "$cargo" >/dev/null || die "$cargo is required"
fi
for cmd in lipo codesign hdiutil ditto shasum tic plutil; do
  command -v "$cmd" >/dev/null || die "$cmd is required"
done
if [ "$sign" -eq 1 ]; then
  [ -n "$identity" ] || die "signing needs --identity or TERMY_SIGN_IDENTITY (or pass --no-sign)"
  security find-identity -v -p codesigning | grep -F "$identity" >/dev/null \
    || die "signing identity not found in the keychain: $identity"
fi
notary_args=()
if [ "$notarize" -eq 1 ]; then
  xcrun notarytool --help >/dev/null 2>&1 || die "xcrun notarytool is required"
  if [ -n "${TERMY_NOTARY_PROFILE:-}" ]; then
    notary_args=(--keychain-profile "$TERMY_NOTARY_PROFILE")
  elif [ -n "${TERMY_NOTARY_KEY:-}" ] && [ -n "${TERMY_NOTARY_KEY_ID:-}" ] && [ -n "${TERMY_NOTARY_ISSUER:-}" ]; then
    notary_args=(--key "$TERMY_NOTARY_KEY" --key-id "$TERMY_NOTARY_KEY_ID" --issuer "$TERMY_NOTARY_ISSUER")
  else
    die "notarization needs TERMY_NOTARY_PROFILE or TERMY_NOTARY_KEY/_KEY_ID/_ISSUER (or pass --no-notarize)"
  fi
fi

if [ "$blood" -eq 1 ]; then
  version="$(sed -n 's/^ *version: "\(.*\)"$/\1/p' "$root/blood/app/package.blood")"
  [ -n "$version" ] || die "no version in blood/app/package.blood"
else
  version="$("$cargo" pkgid --manifest-path "$root/Cargo.toml" -p termy)"
  version="${version##*@}"
fi
target_dir="${CARGO_TARGET_DIR:-$root/target}"
export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-$min_macos}"

if [ "$blood" -eq 1 ]; then
  # A stale shader library draws the same, but every launch then compiles the shaders.
  if ! sh "$root/blood/app/vendor/ui/mac/build-metallib.sh" --check 2>/dev/null; then
    fix="run sh blood/app/vendor/ui/mac/build-metallib.sh (needs Xcode) and commit what it writes"
    [ "$sign" -eq 0 ] || die "shaders.metallib is older than the shaders: $fix"
    log "shaders.metallib is older than the shaders, so each launch compiles them: $fix"
  fi
  if [ "$build" -eq 1 ]; then
    log "Building termy $version (Blood)"
    mkdir -p "$root/blood/.out/dist"
    (cd "$root/blood" && blood pkg fetch >&2 && blood build app.main -o .out/dist/termy >&2)
  fi
elif [ "$build" -eq 1 ]; then
  installed="$(rustup target list --installed 2>/dev/null || true)"
  for t in $targets; do
    echo "$installed" | grep -x "$t" >/dev/null || die "missing Rust target $t: rustup target add $t"
  done
  for t in $targets; do
    log "Building termy $version for $t ($profile)"
    "$cargo" build --manifest-path "$root/Cargo.toml" --profile "$profile" -p termy --target "$t" --locked
  done
fi

work="$(mktemp -d "${TMPDIR:-/tmp}/termy-package.XXXXXX")"
trap 'rm -rf "$work"' EXIT
mkdir -p "$out"
app="$work/Termy.app"
contents="$app/Contents"
mkdir -p "$contents/MacOS" "$contents/Resources"

log "Assembling Termy.app"
slices=""
for t in $targets; do
  slice="$target_dir/$t/$profile/termy"
  [ "$blood" -eq 0 ] || slice="$root/blood/.out/dist/termy"
  [ -x "$slice" ] || die "no binary at $slice"
  slices="$slices $slice"
done
# shellcheck disable=SC2086 # one argument per slice
if [ "$arch" = universal ]; then
  lipo -create $slices -output "$contents/MacOS/termy"
else
  cp $slices "$contents/MacOS/termy"
fi
for a in $lipo_archs; do
  lipo "$contents/MacOS/termy" -verify_arch "$a" || die "the binary lacks its $a slice"
done
if [ "$blood" -eq 1 ]; then
  # Everything the binary loads must be part of macOS: the bundle carries no libraries.
  foreign="$(otool -L "$contents/MacOS/termy" | awk 'NR > 1 && $1 !~ /^\/(usr\/lib|System)\// {print $1}')"
  [ -z "$foreign" ] || die "the binary loads a library macOS doesn't have: $foreign"
  # A binary built for a newer macOS than the bundle names wouldn't start where Finder says it does.
  minos="$(otool -l "$contents/MacOS/termy" | awk '$1 == "minos" {print $2; exit}')"
  [ "$(printf '%s\n' "$minos" "$min_macos" | sort -t. -k1,1n -k2,2n | tail -n1)" = "$min_macos" ] \
    || die "the binary needs macOS $minos, newer than the bundle's $min_macos"
fi
sed -e "s/@VERSION@/$version/g" -e "s/@BUILD@/$version/g" -e "s/@MIN_MACOS@/$min_macos/g" \
  "$root/packaging/macos/Info.plist" > "$contents/Info.plist"
plutil -lint "$contents/Info.plist" >/dev/null || die "invalid Info.plist"
printf 'APPL????' > "$contents/PkgInfo"
cp "$root/packaging/macos/termy.icns" "$contents/Resources/termy.icns"
mkdir -p "$contents/Resources/terminfo"
tic -x -o "$contents/Resources/terminfo" "$root/packaging/terminfo/termy.terminfo"
cp "$root/LICENSE" "$contents/Resources/LICENSE"
cp "$root/crates/app/assets/SymbolsNerdFontMono-LICENSE.txt" "$contents/Resources/"
cp "$root/crates/engine/src/config/themes/collection-LICENSE" "$contents/Resources/themes-LICENSE"
xattr -cr "$app"

if [ "$sign" -eq 1 ]; then
  log "Signing with $identity"
  codesign --force --options runtime --timestamp \
    --entitlements "$root/packaging/macos/termy.entitlements" --sign "$identity" "$app"
  codesign --verify --deep --strict --verbose=2 "$app"
  signature="$(codesign --display --verbose=2 "$app" 2>&1)"
  grep -q 'flags=.*runtime' <<<"$signature" || die "the hardened runtime is not on"
else
  log "Ad-hoc signing (--no-sign): runs on this Mac, Gatekeeper rejects it elsewhere"
  codesign --force --sign - --entitlements "$root/packaging/macos/termy.entitlements" "$app"
fi
"$root/scripts/check-macos-app.sh" "$app"

# Submits a file, waits, and fails unless Apple accepts it (printing the log when it doesn't).
notarize_file() {
  local file="$1" result id status
  log "Notarizing $(basename "$file")"
  result="$(xcrun notarytool submit "$file" "${notary_args[@]}" --wait --output-format json)"
  id="$(printf '%s' "$result" | sed -n 's/.*"id" *: *"\([^"]*\)".*/\1/p' | head -n1)"
  status="$(printf '%s' "$result" | sed -n 's/.*"status" *: *"\([^"]*\)".*/\1/p' | head -n1)"
  if [ "$status" != Accepted ]; then
    if [ -n "$id" ]; then xcrun notarytool log "$id" "${notary_args[@]}" >&2 || true; fi
    die "notarization of $(basename "$file") returned '${status:-no status}'"
  fi
  log "Notarization $id of $(basename "$file"): $status"
}

if [ "$notarize" -eq 1 ]; then
  ditto -c -k --keepParent "$app" "$work/notarize.zip"
  notarize_file "$work/notarize.zip"
  xcrun stapler staple "$app"
  xcrun stapler validate "$app"
fi

name="Termy-$version-macos-$arch"
dmg="$out/$name.dmg"
log "Writing $dmg"
dmg_root="$work/dmg"
mkdir -p "$dmg_root"
ditto "$app" "$dmg_root/Termy.app"
ln -s /Applications "$dmg_root/Applications"
rm -f "$dmg"
hdiutil create -volname Termy -srcfolder "$dmg_root" -fs HFS+ -format UDZO \
  -imagekey zlib-level=9 -ov "$dmg" >/dev/null
if [ "$sign" -eq 1 ]; then
  codesign --force --timestamp --sign "$identity" "$dmg"
  codesign --verify --verbose=2 "$dmg"
fi
if [ "$notarize" -eq 1 ]; then
  notarize_file "$dmg"
  xcrun stapler staple "$dmg"
  xcrun stapler validate "$dmg"
fi

zip="$out/$name.zip"
log "Writing $zip"
rm -f "$zip"
ditto -c -k --keepParent "$app" "$zip"

(cd "$out" && shasum -a 256 "$name.dmg" "$name.zip" > "$name.sha256")
if [ "$notarize" -eq 1 ]; then
  spctl --assess --type execute --verbose=2 "$app" || die "Gatekeeper rejects the app"
fi
log "Done:"
ls -l "$out" >&2
