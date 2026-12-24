#!/bin/sh
# Every check the Blood tree must pass before a push: generated files, types, tests, the guide's
# examples, the libraries, the example programs, and the macOS half lowered from here.
set -eu
cd "$(dirname "$0")/.."
export PATH="$HOME/.blood/bin:$PATH"
[ "$(blood --version | cut -d' ' -f2)" = 0.0.19 ] || { echo "check: run blood/tools/setup.sh first" >&2; exit 1; }

step() { printf '== %s\n' "$*"; "$@"; }

# The app's C embeds its font with C23's #embed, so it needs the clang 19 that tools/setup.sh
# installs.
if [ -z "${BLOOD_CC:-}" ] && command -v clang-19 >/dev/null; then export BLOOD_CC=clang-19; fi

mkdir -p .out
step blood pkg fetch
step python3 tools/embed.py --check
step blood check
step blood build ffi --emit cdylib -o .out/libtermy.so
step blood build ffi --emit staticlib -o .out/libtermy.a
step blood test
step python3 tools/check_guide.py
# A build leaves the test files out, so it finds names that only they have. Needs blood/app/setup.sh.
if [ -n "${BLOOD_CC:-}" ]; then
    step blood build app.main -o .out/termy
    step blood build app.tooling.main -o .out/termy-tooling
fi
step ffi/tests/run.sh
step examples/cabi/run.sh
step examples/session/run.sh
step examples/server/run.sh
step blood build session.main --target macos-arm64 --emit ir -o .out/macos-ir
if [ -n "${BLOOD_CC:-}" ]; then step blood build app.main --target macos-arm64 --emit ir -o .out/macos-app-ir; fi
step blood build control.main --target macos-arm64 --emit ir -o .out/macos-server-ir
echo 'blood: all checks passed'
