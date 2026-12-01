#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
for version in 0.0.0 1.2.3 1.0.0-rc.10 1.2.3-preview-2.0; do
  bash "$script_dir/validate-release-version.sh" "$version"
done

for version in "" v1.2.3 1.2 01.2.3 1.2.3- 1.2.3-rc..2 1.2.3-rc.02 1.2.3+local "1.2.3 " $'1.2.3\n'; do
  if bash "$script_dir/validate-release-version.sh" "$version" 2>/dev/null; then
    printf 'Unexpectedly accepted version %q\n' "$version" >&2
    exit 1
  fi
done
