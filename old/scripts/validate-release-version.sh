#!/usr/bin/env bash
set -euo pipefail
export LC_ALL=C

fail() {
  echo "Expected X.Y.Z with an optional SemVer prerelease (e.g. 1.2.3-rc.1)." >&2
  exit 1
}

[[ $# -eq 1 ]] || fail
number='(0|[1-9][0-9]*)'
identifier='[0-9A-Za-z-]+'
[[ "$1" =~ ^$number\.$number\.$number(-$identifier(\.$identifier)*)?$ ]] || fail
if [[ "$1" == *-* ]]; then
  IFS=. read -r -a identifiers <<< "${1#*-}"
  for part in "${identifiers[@]}"; do
    [[ ! "$part" =~ ^0[0-9]+$ ]] || fail
  done
fi
