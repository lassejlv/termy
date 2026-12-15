#!/bin/sh
set -eu
umask 077

die() { echo "install.sh: $*" >&2; exit 1; }

[ "$#" = 0 ] || die "run ./install.sh as yourself to install in ~/.local/bin"
case "${HOME:-}" in /*) ;; *) die 'HOME must be absolute' ;; esac
here="$(CDPATH='' cd "$(dirname "$0")" && pwd)"
read -r arch < "$here/ARCH"
cpu="$(uname -m)"
if [ "$cpu" = arm64 ]; then cpu=aarch64; fi
if [ "$(uname -s)" != Linux ] || [ "$cpu" != "$arch" ]; then
  die "this package is for Linux $arch"
fi
bin="$HOME/.local/bin"
dest="$bin/termy"
if [ -e "$dest" ] || [ -L "$dest" ]; then
  die "$dest already exists; the desktop includes these commands. Run $here/bin/termy directly to keep both."
fi
mkdir -p "$bin"
tmp="$(mktemp "$bin/.termy.XXXXXXXX")"
trap 'rm -f "$tmp"' EXIT
cp "$here/bin/termy" "$tmp"
chmod 755 "$tmp"
"$tmp" --version
ln -T "$tmp" "$dest"
echo "Installed $dest. Run $dest server status to check it."
case ":${PATH:-}:" in *":$bin:"*) ;; *) echo 'Add ~/.local/bin to PATH to run termy by name.' ;; esac
