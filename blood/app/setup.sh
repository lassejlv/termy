#!/bin/sh
# Takes a Linux x86-64 machine (Ubuntu 24.04) to where blood/app builds, opens its window on a
# virtual display with a software Vulkan driver, and can be driven and photographed. Safe to run
# again.
#
#   blood/app/setup.sh && blood/app/display.sh blood/app/proto
set -eu

here=$(cd "$(dirname "$0")" && pwd)
"$here/../tools/setup.sh"

# Clang 19: the ui package's C is C23 with #embed. The dev packages: windows, input and text.
# imdkit is input methods on X11. Then the driver, the display, a window manager, and what drives
# and photographs the window; the fonts give the CJK and emoji fallbacks something to find.
sudo apt-get update -qq
sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq \
    clang-19 lld-19 lld \
    libwayland-dev libxkbcommon-dev libxcb1-dev libxcb-randr0-dev libxcb-imdkit-dev libxcb-cursor-dev libdbus-1-dev \
    libfreetype-dev libharfbuzz-dev libfontconfig-dev \
    mesa-vulkan-drivers xvfb openbox xdotool xclip wmctrl imagemagick \
    fonts-dejavu-core fonts-noto-cjk fonts-noto-color-emoji >/dev/null

WGPU=v29.0.1.1
WGPU_SHA256=95a4d90c071005a98d03eab348beaa6b07e16eb00d1dcdb9f8348f75eb97ec5a
if [ "$(cat /usr/local/lib/.wgpu-native 2>/dev/null || true)" != "$WGPU" ]; then
    dir=$(mktemp -d)
    trap 'rm -rf "$dir"' EXIT
    curl -fsSL -o "$dir/wgpu.zip" \
        "https://github.com/gfx-rs/wgpu-native/releases/download/$WGPU/wgpu-linux-x86_64-release.zip"
    echo "$WGPU_SHA256  $dir/wgpu.zip" | sha256sum -c --quiet
    unzip -q "$dir/wgpu.zip" -d "$dir/wgpu"
    sudo install -d /usr/local/include/webgpu /usr/local/lib
    sudo install -m 644 "$dir"/wgpu/include/webgpu/*.h /usr/local/include/webgpu/
    sudo install -m 755 "$dir/wgpu/lib/libwgpu_native.so" /usr/local/lib/
    echo "$WGPU" | sudo tee /usr/local/lib/.wgpu-native >/dev/null
    sudo ldconfig
fi

echo "ready: export BLOOD_CC=clang-19 before blood build, check and test"
