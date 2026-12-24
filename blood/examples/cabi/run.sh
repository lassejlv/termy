#!/bin/sh
# Builds the shared library and the static one, and runs the C program against each.
set -eu
cd "$(dirname "$0")"
out=${1:-../../.out/cabi}
mkdir -p "$out"
blood build cabi --emit cdylib -o "$out/libcabi.so"
blood build cabi --emit staticlib -o "$out/libcabi.a"
${BLOOD_CC:-clang} -std=gnu11 -Wall -Wextra -Werror main.c -I. -L"$out" -lcabi -Wl,-rpath,"$(cd "$out" && pwd)" -o "$out/shared"
${BLOOD_CC:-clang} -std=gnu11 -Wall -Wextra -Werror main.c -I. "$out/libcabi.a" -lm -lpthread -o "$out/static"
"$out/shared"
"$out/static"
