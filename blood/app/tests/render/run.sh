#!/bin/sh
# Builds and runs render_test.c against the renderer's own sources. Needs clang 19 and a Vulkan
# driver, a software one too (mesa-vulkan-drivers), and no display.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
ui="$here/../../vendor/ui"
out="$here/../../../.out"
mkdir -p "$out"
# shellcheck disable=SC2046 # one flag a word
${BLOOD_CC:-clang-19} -std=c23 -O2 -g -fsanitize=address,undefined -fno-sanitize-recover=undefined -Wall -Wextra -Wshadow -Werror \
    -I"$ui" -I"$ui/linux" -isystem /usr/local/include $(pkg-config --cflags freetype2 harfbuzz fontconfig | sed 's/-I/-isystem /g') \
    "$here/render_test.c" "$ui/linux/termy_damage.c" "$ui/linux/termy_bounds.c" "$ui/linux/termy_blocks.c" "$ui/linux/text_linux.c" \
    -L/usr/local/lib -Wl,-rpath,/usr/local/lib -lwgpu_native $(pkg-config --libs freetype2 harfbuzz fontconfig) -lm -o "$out/render_test"
# The driver keeps what it allocated until the process ends.
ASAN_OPTIONS=detect_leaks=0 "$out/render_test"
