#!/usr/bin/env bash
set -euo pipefail

# Download the pinned Sparkle release (framework + signing tools) into
# target/sparkle/<version> and print that directory. Reuses an earlier
# download when it is already there.

SPARKLE_VERSION="2.10.1"
SPARKLE_SHA256="1a856d2a9edb8e628de88121d7be04cf0e2167f8641650b78fca00b14244cf27"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
DEST="$REPO_ROOT/target/sparkle/$SPARKLE_VERSION"

die() { echo "Error: $*" >&2; exit 1; }

if [[ $# -eq 1 && "$1" == "--fresh" ]]; then
  DEST="$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/sparkle-tools.XXXXXX")"
elif [[ $# -ne 0 ]]; then
  die "Usage: $0 [--fresh]"
elif [[ -d "$DEST/Sparkle.framework" && -x "$DEST/bin/sign_update" ]]; then
  echo "$DEST"
  exit 0
fi

archive="$(mktemp -t sparkle.XXXXXX)"
trap 'rm -f "$archive"' EXIT

echo "==> Downloading Sparkle $SPARKLE_VERSION" >&2
curl -fsSL -o "$archive" \
  "https://github.com/sparkle-project/Sparkle/releases/download/$SPARKLE_VERSION/Sparkle-$SPARKLE_VERSION.tar.xz"
echo "$SPARKLE_SHA256  $archive" | shasum -a 256 -c - >/dev/null \
  || die "Sparkle $SPARKLE_VERSION archive checksum mismatch"

rm -rf "$DEST"
mkdir -p "$DEST"
tar -xf "$archive" -C "$DEST"
[[ -d "$DEST/Sparkle.framework" ]] || die "Sparkle.framework missing from the archive"
[[ -x "$DEST/bin/sign_update" ]] || die "sign_update missing from the archive"

echo "$DEST"
