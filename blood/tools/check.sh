#!/bin/sh
# Every check the Blood tree must pass before a push: generated files, types, tests, the guide's
# examples, the libraries, the example programs, and the macOS half lowered from here.
set -eu
cd "$(dirname "$0")/.."
export PATH="$HOME/.blood/bin:$PATH"
[ "$(blood --version | cut -d' ' -f2)" = 0.0.19 ] || { echo "check: run blood/tools/setup.sh first" >&2; exit 1; }

step() { printf '== %s\n' "$*"; "$@"; }

# The tests that run the program check nothing without TERMY_BIN, and each says when it did: so the
# count is what shows that they ran.
drive() {
    want=$(cat app/tests/control_tests.blood app/tests/control/*_tests.blood app/tests/personal_tests.blood | grep -c '^test "')
    want=$((want + $(sed -n '/^namespace app.tests.closing$/,$p' app/tests/tabs_tests.blood | grep -c '^test "')))
    want=$((want + $(sed -n '/^namespace app.tests.exiting$/,$p' app/tests/mod_tests.blood | grep -c '^test "')))
    TERMY_BIN=.out/termy BLOOD_NO_VERDICT_CACHE=1 blood test app.tests.control app.tests.control.lifecycle app.tests.control.reattach \
        app.tests.control.recovery app.tests.control.tabs app.tests.personal app.tests.closing app.tests.exiting --show-output >.out/drive.log 2>&1 || { cat .out/drive.log; return 1; }
    ran=$(grep -c '^termy test: checked the program$' .out/drive.log || true)
    echo "$ran of $want tests ran .out/termy"
    [ "$ran" = "$want" ]
}

# The app's C embeds its font with C23's #embed, so it needs the clang 19 that tools/setup.sh
# installs.
if [ -z "${BLOOD_CC:-}" ] && command -v clang-19 >/dev/null; then export BLOOD_CC=clang-19; fi

mkdir -p .out
step blood pkg fetch
step python3 tools/embed.py --check
step blood check
step blood build ffi --emit cdylib -o .out/libtermy.so
step blood build ffi --emit staticlib -o .out/libtermy.a
# Before the tests, which run .out/termy as a session host. A build leaves the test files out, so it
# finds names that only they have. Needs clang 19.
if [ -n "${BLOOD_CC:-}" ]; then
    step blood build app.main -o .out/termy
    step drive
    step blood build app.tooling.main -o .out/termy-tooling
    if [ "$(uname -s)" = Linux ]; then step app/tests/render/run.sh; fi
fi
step blood test
for shell in zsh fish starship; do
    command -v "$shell" >/dev/null || echo "note: $shell is not installed, so its shell integration test checked nothing"
done
step python3 tools/check_guide.py
step ffi/tests/run.sh
step examples/cabi/run.sh
step examples/session/run.sh
step examples/server/run.sh
step blood build session.main --target macos-arm64 --emit ir -o .out/macos-ir
if [ -n "${BLOOD_CC:-}" ]; then step blood build app.main --target macos-arm64 --emit ir -o .out/macos-app-ir; fi
step blood build control.main --target macos-arm64 --emit ir -o .out/macos-server-ir
echo 'blood: all checks passed'
