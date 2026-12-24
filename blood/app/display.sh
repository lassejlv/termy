#!/bin/sh
# Builds a package's window and opens it on a virtual X display with Mesa's software Vulkan.
#
#   blood/app/display.sh blood/app            # the app
#   blood/app/display.sh blood/app/proto --bench 100
#
# The display is $DISPLAY, or :99 started here. Photograph it with `import -window root out.png`,
# drive it with xdotool. UI_FRAME_TRACE=1 prints each frame's times.
set -eu

package=$1
shift
export PATH="$HOME/.blood/bin:$PATH" BLOOD_CC="${BLOOD_CC:-clang-19}"
name=$(sed -n 's/^ *entry: "\(.*\)"$/\1/p' "$package/package.blood")
out="${TMPDIR:-/tmp}/$(printf %s "$name" | tr . -)"
(cd "$package" && blood build "$name" -o "$out")

if [ -z "${DISPLAY:-}" ]; then
    export DISPLAY=:99
    [ -e /tmp/.X11-unix/X99 ] || { Xvfb :99 -screen 0 1920x1080x24 >/dev/null 2>&1 & sleep 1; }
fi
pgrep -x openbox >/dev/null || { openbox >/dev/null 2>&1 & sleep 0.5; }
unset WAYLAND_DISPLAY
VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json exec "$out" "$@"
