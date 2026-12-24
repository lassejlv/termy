#!/bin/sh
# The host and its clients end to end, in directories of their own: start, sessions, a split, input,
# a window, and the guarded stop.
set -eu
cd "$(dirname "$0")"
out=${1:-../../.out/server}
mkdir -p "$out"
blood build control.main -o "$out/control"
termy=$(cd "$out" && pwd)/control
dir=$(mktemp -d "${TMPDIR:-/tmp}/termy-control.XXXXXX")
export TERMY_RUNTIME_DIR="$dir/run" XDG_STATE_HOME="$dir/state" HOME="$dir" SHELL=/bin/sh
unset TERMY_PANE ENV
trap '"$termy" server stop --yes >/dev/null 2>&1 || true; rm -rf "$dir"' EXIT
[ "$("$termy" ctl start)" = running ]
[ "$("$termy" ctl session new work -- /bin/cat)" = s1 ]
[ "$("$termy" ctl split right --percent 30 -- /bin/cat)" = p4 ]
"$termy" ctl send -p p3 --enter 'over the socket' >/dev/null
[ "$("$termy" ctl wait -p p3 socket)" = matched ]
status=0; "$termy" ctl run --wait --no-focus -- /bin/sh -c 'exit 7' >/dev/null || status=$?
[ "$status" = 7 ]
"$termy" view 'from the window' 800 | grep -q '^|from the window'
if "$termy" server stop 2>/dev/null; then exit 1; fi
"$termy" server stop --yes >/dev/null
"$termy" server logs | grep -q 'stopped reason=requested'
echo 'server: ok'
