#!/usr/bin/env bash
# Writes the update manifest (termy-update.json) the app's updater reads, for the packages in DIR:
# for each platform it updates itself on, the package's name, size and SHA-256.
#
#   scripts/update-manifest.sh DIR VERSION > DIR/termy-update.json
#
#   macos-aarch64   Termy-VERSION-macos-arm64.zip       the signed, notarized app (ditto zip)
#   macos-x86_64    Termy-VERSION-macos-universal.zip
#   linux-x86_64    Termy-VERSION-x86_64.AppImage
#   linux-aarch64   Termy-VERSION-aarch64.AppImage
#
# Fails if any of them is missing. The keys are Rust's std::env::consts OS-ARCH; .deb and tarball
# installs aren't listed, since they only link to the release (crates/app/src/updates).
set -euo pipefail

die() { echo "update-manifest: $*" >&2; exit 1; }

[[ $# -eq 2 ]] || die "usage: $0 DIR VERSION"
dir="$1"
version="$2"
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]] || die "'$version' isn't X.Y.Z or X.Y.Z-pre"

entries=(
  "macos-aarch64 Termy-$version-macos-arm64.zip"
  "macos-x86_64 Termy-$version-macos-universal.zip"
  "linux-x86_64 Termy-$version-x86_64.AppImage"
  "linux-aarch64 Termy-$version-aarch64.AppImage"
)

printf '{\n  "schema": 1,\n  "version": "%s",\n  "packages": {' "$version"
sep=""
for entry in "${entries[@]}"; do
  read -r target name <<<"$entry"
  file="$dir/$name"
  [[ -f "$file" ]] || die "no $name in $dir"
  size="$(wc -c < "$file" | tr -d ' ')"
  sha256="$(sha256sum "$file" | cut -d' ' -f1)"
  printf '%s\n    "%s": {"name": "%s", "size": %s, "sha256": "%s"}' "$sep" "$target" "$name" "$size" "$sha256"
  sep=","
done
printf '\n  }\n}\n'
