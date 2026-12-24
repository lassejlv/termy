#!/bin/sh
# Every check the Blood tree must pass before a push: generated files, types, tests, the guide's
# examples, the libraries, the example programs, and the macOS half lowered from here.
set -eu
cd "$(dirname "$0")/.."
export PATH="$HOME/.blood/bin:$PATH"
[ "$(blood --version | cut -d' ' -f2)" = 0.0.19 ] || { echo "check: run blood/tools/setup.sh first" >&2; exit 1; }

step() { printf '== %s\n' "$*"; "$@"; }

mkdir -p .out
step blood pkg fetch
step python3 tools/embed.py --check
step blood check
step blood test
step python3 tools/check_guide.py
step blood build ffi --emit cdylib -o .out/libtermy.so
step blood build ffi --emit staticlib -o .out/libtermy.a
step examples/cabi/run.sh
step examples/session/run.sh
step blood build session.main --target macos-arm64 --emit ir -o .out/macos-ir
echo 'blood: all checks passed'
