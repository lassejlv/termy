#!/bin/sh
# Takes a Linux x86-64 machine (Ubuntu 24.04) to where blood/app opens its window on a virtual
# display with a software Vulkan driver, and can be driven and photographed. Safe to run
# again.
#
#   blood/app/setup.sh && blood/app/display.sh blood/app/proto
set -eu

here=$(cd "$(dirname "$0")" && pwd)
"$here/../tools/setup.sh"

# What building needs is in tools/setup.sh. Here: the driver, the display, a window manager, and
# what drives and photographs the window; the fonts give the CJK and emoji fallbacks something to
# find.
sudo apt-get update -qq
sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq \
    mesa-vulkan-drivers xvfb openbox xdotool xclip wmctrl imagemagick \
    fonts-dejavu-core fonts-noto-cjk fonts-noto-color-emoji >/dev/null

echo "ready: export BLOOD_CC=clang-19 before blood build, check and test"
