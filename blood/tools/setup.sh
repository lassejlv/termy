#!/bin/sh
# Takes a fresh Linux x86-64 machine to where check.sh passes: Blood 0.0.19, clang, lld and what the
# app links. Safe to run again. On macOS it only installs Blood (clang and ld come with the Xcode tools).
#
#   blood/tools/setup.sh && export PATH="$HOME/.blood/bin:$PATH"
set -eu

VERSION=0.0.19
INSTALLER_SHA256=2e2c0e901fda87443130bc45e69678974c581a466e645b441b3dc0d0dfe44ab8

if [ "$(uname -s)" = Linux ]; then
    # Clang 19: the C of the app and of its ui package is C23 with #embed. check.sh sets BLOOD_CC.
    # GNU ld cannot link `blood test` on 0.0.19 (anomalyco/blood#59), so lld. The dev packages are
    # windows, input, notifications and text: without their headers the ui package compiles to
    # stubs, and nothing of the app links. g++ is the `cc` and `c++` that the C library's tests call.
    missing=""
    for package in clang-19 lld-19 lld g++ libwayland-dev libxkbcommon-dev libxcb1-dev libxcb-randr0-dev \
        libxcb-imdkit-dev libxcb-cursor-dev libdbus-1-dev libfreetype-dev libharfbuzz-dev \
        libfontconfig-dev unzip; do
        dpkg-query -W -f '${Status}' "$package" 2>/dev/null | grep -q ' installed$' || missing="$missing $package"
    done
    if [ -n "$missing" ]; then
        sudo apt-get update -qq
        # shellcheck disable=SC2086
        sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq $missing >/dev/null
    fi

    # The GPU library the app draws with.
    WGPU=v29.0.1.1
    WGPU_SHA256=95a4d90c071005a98d03eab348beaa6b07e16eb00d1dcdb9f8348f75eb97ec5a
    if [ "$(cat /usr/local/lib/.wgpu-native 2>/dev/null || true)" != "$WGPU" ]; then
        dir=$(mktemp -d)
        curl -fsSL -o "$dir/wgpu.zip" \
            "https://github.com/gfx-rs/wgpu-native/releases/download/$WGPU/wgpu-linux-x86_64-release.zip"
        echo "$WGPU_SHA256  $dir/wgpu.zip" | sha256sum -c --quiet
        unzip -q "$dir/wgpu.zip" -d "$dir/wgpu"
        sudo install -d /usr/local/include/webgpu /usr/local/lib
        sudo install -m 644 "$dir"/wgpu/include/webgpu/*.h /usr/local/include/webgpu/
        sudo install -m 755 "$dir/wgpu/lib/libwgpu_native.so" /usr/local/lib/
        echo "$WGPU" | sudo tee /usr/local/lib/.wgpu-native >/dev/null
        sudo ldconfig
        rm -rf "$dir"
    fi
fi

if [ "$("$HOME/.blood/bin/blood" --version 2>/dev/null | cut -d' ' -f2)" != "$VERSION" ]; then
    dir=$(mktemp -d)
    trap 'rm -rf "$dir"' EXIT
    curl -fsSL -o "$dir/install.sh" \
        "https://raw.githubusercontent.com/anomalyco/blood/v$VERSION/tools/install/install.sh"
    if command -v sha256sum >/dev/null 2>&1; then sum=$(sha256sum "$dir/install.sh")
    else sum=$(shasum -a 256 "$dir/install.sh"); fi
    [ "${sum%% *}" = "$INSTALLER_SHA256" ] || { echo "setup: the Blood installer changed" >&2; exit 1; }
    sh "$dir/install.sh" --version "$VERSION"
fi

line='export PATH="$HOME/.blood/bin:$PATH"'
for profile in "$HOME/.profile" "$HOME/.bashrc"; do
    grep -qsF "$line" "$profile" || printf '%s\n' "$line" >>"$profile"
done

"$HOME/.blood/bin/blood" --version
