#!/bin/sh
# Builds and runs render_test.c against the renderer's own sources. Needs clang 19 and no display.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
ui="$here/../../vendor/ui"
out="$here/../../../.out"
mkdir -p "$out"
${BLOOD_CC:-clang-19} -std=c23 -O2 -g -fsanitize=address,undefined -fno-sanitize-recover=undefined -Wall -Wextra -Wshadow -Werror -I"$ui" -I"$ui/linux" \
    "$here/render_test.c" "$ui/linux/termy_damage.c" "$ui/linux/termy_cpu.c" -lm -o "$out/render_test"
"$out/render_test"
