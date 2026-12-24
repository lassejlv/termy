#!/bin/sh
# Takes a fresh Linux x86-64 machine to a working Blood 0.0.19 with clang and lld. Safe to run
# again. On macOS it only installs Blood (clang and ld come with the Xcode tools).
#
#   blood/tools/setup.sh && export PATH="$HOME/.blood/bin:$PATH"
set -eu

VERSION=0.0.19
INSTALLER_SHA256=2e2c0e901fda87443130bc45e69678974c581a466e645b441b3dc0d0dfe44ab8

if [ "$(uname -s)" = Linux ]; then
    missing=""
    # Clang 19: the C of the app and of its ui package is C23 with #embed. check.sh sets BLOOD_CC.
    command -v clang-19 >/dev/null 2>&1 || missing="$missing clang-19"
    command -v ld.lld-19 >/dev/null 2>&1 || missing="$missing lld-19"
    # GNU ld cannot link `blood test` on 0.0.19 (anomalyco/blood#59).
    command -v ld.lld >/dev/null 2>&1 || missing="$missing lld"
    if [ -n "$missing" ]; then
        sudo apt-get update -qq
        # shellcheck disable=SC2086
        sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq $missing >/dev/null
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
