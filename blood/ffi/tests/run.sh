#!/bin/sh
# Builds tests/c/smoke.c of the Rust crate, unchanged, against the shared library and the static
# one that check.sh put into .out, and runs both.
set -eu
cd "$(dirname "$0")/../.."
out=${1:-.out}
ffi=../crates/ffi
flags="-std=c11 -Wall -Wextra -Werror -pedantic -I$ffi/include"
libs="-lpthread -lm"
[ "$(uname -s)" = Darwin ] || libs="-lgcc_s -lutil -lrt -lpthread -lm -ldl -lc"
# shellcheck disable=SC2086
cc $flags "$ffi/tests/c/smoke.c" -L"$out" -ltermy -Wl,-rpath,"$(cd "$out" && pwd)" -o "$out/smoke-shared"
# shellcheck disable=SC2086
cc $flags "$ffi/tests/c/smoke.c" "$out/libtermy.a" $libs -o "$out/smoke-static"
"$out/smoke-shared"
"$out/smoke-static"
