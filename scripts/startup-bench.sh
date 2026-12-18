#!/usr/bin/env bash
# Measures Termy's startup: process launch to the first presented frame of a live window.
#
#   scripts/startup-bench.sh [--runs N] [--bin PATH]
#
# Uses the current DISPLAY, or starts Xvfb on a free display when there is none. Each run gets a
# fresh config directory (a shell that only sleeps, so nothing else draws) and waits for the
# "termy: first frame" line the app prints with TERMY_STARTUP=1. Prints every run and the median.
# Run it on a quiet machine; it measures a warm page cache unless you drop caches between runs.
set -euo pipefail

runs=10
bin=target/release/termy
while [[ $# -gt 0 ]]; do
  case "$1" in
    --runs) runs="$2"; shift 2 ;;
    --bin) bin="$2"; shift 2 ;;
    -h|--help) sed -n '2,9p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done
[[ -x "$bin" ]] || { echo "no executable at $bin (cargo build --release -p termy)" >&2; exit 1; }

work="$(mktemp -d)"
export TERMY_RUNTIME_DIR="$work/runtime"
xvfb_pid=""
cleanup() {
  "$bin" ctl shutdown >/dev/null 2>&1 || true
  [[ -n "$xvfb_pid" ]] && kill "$xvfb_pid" 2>/dev/null
  rm -rf "$work"
}
trap cleanup EXIT

if [[ -z "${DISPLAY:-}" && -z "${WAYLAND_DISPLAY:-}" ]]; then
  command -v Xvfb >/dev/null || { echo "no DISPLAY and no Xvfb" >&2; exit 1; }
  for n in $(seq 90 120); do
    [[ -e "/tmp/.X11-unix/X$n" || -e "/tmp/.X$n-lock" ]] && continue
    Xvfb ":$n" -screen 0 1920x1080x24 -nolisten tcp >/dev/null 2>&1 &
    xvfb_pid=$!
    export DISPLAY=":$n"
    for _ in $(seq 50); do [[ -e "/tmp/.X11-unix/X$n" ]] && break; sleep 0.1; done
    break
  done
fi

mkdir -p "$work/config/termy"
printf '[shell]\nprogram = "/bin/sleep"\nargs = ["60"]\nintegration = "none"\n' > "$work/config/termy/config.toml"

times=()
for i in $(seq "$runs"); do
  log="$work/run-$i.log"
  start=$(date +%s%N)
  XDG_CONFIG_HOME="$work/config" TERMY_STARTUP=1 "$bin" 2>"$log" &
  pid=$!
  ms=""
  for _ in $(seq 1000); do
    if grep -q 'termy: first frame' "$log"; then
      ms=$(( ($(date +%s%N) - start) / 1000000 ))
      break
    fi
    kill -0 "$pid" 2>/dev/null || break
    sleep 0.002
  done
  kill "$pid" 2>/dev/null || true
  wait "$pid" 2>/dev/null || true
  if [[ -z "$ms" ]]; then
    echo "run $i: no first frame" >&2
    cat "$log" >&2
    exit 1
  fi
  inner=$(sed -n 's/.*first frame \([0-9.]*\) ms after main.*/\1/p' "$log")
  echo "run $i: ${ms} ms to first frame (${inner} ms after main)"
  times+=("$ms")
done
median=$(printf '%s\n' "${times[@]}" | sort -n | awk '{a[NR]=$1} END {print a[int((NR+1)/2)]}')
echo "median: ${median} ms over $runs runs"
