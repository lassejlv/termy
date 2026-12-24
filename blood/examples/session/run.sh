#!/bin/sh
# Builds the example, runs the shell once, and passes a frame between two processes.
set -eu
cd "$(dirname "$0")"
out=${1:-../../.out/session}
mkdir -p "$out"
blood build session.main -o "$out/session"
"$out/session" 2>&1 | grep -q 'got blood'
socket=$(mktemp -u "${TMPDIR:-/tmp}/termy-example.XXXXXX")
"$out/session" serve "$socket" &
while [ ! -S "$socket" ]; do sleep 0.05; done
[ "$("$out/session" connect "$socket" 'over the socket' 2>&1)" = 'over the socket' ]
wait
rm -f "$socket"
echo 'session: ok'
