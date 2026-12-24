#!/bin/sh
# Installs this Termy tarball. Default prefix: ~/.local (no root needed).
#
#   ./install.sh [--prefix DIR] [--uninstall]
#
# Copies bin/termy, the libraries in lib/termy when the tarball has them, the desktop file and icons
# under PREFIX, and the compiled terminfo entry (`termy`, opt-in with `[shell] term = "termy"`) to
# ~/.terminfo, or /usr/share/terminfo as root.
set -eu
# Termy refuses to keep its state under a ~/.local that others can write to, which a group-writable
# umask (Ubuntu's default) would make here.
umask 022

prefix="${HOME}/.local"
uninstall=0
while [ $# -gt 0 ]; do
  case "$1" in
    --prefix) prefix="$2"; shift 2 ;;
    --uninstall) uninstall=1; shift ;;
    -h|--help) sed -n '2,8p' "$0"; exit 0 ;;
    *) echo "install.sh: unknown argument: $1" >&2; exit 2 ;;
  esac
done
if [ "$(id -u)" -eq 0 ]; then terminfo=/usr/share/terminfo; else terminfo="${HOME}/.terminfo"; fi
here="$(cd "$(dirname "$0")" && pwd)"

files="bin/termy share/applications/com.lassevestergaard.termy.desktop share/termy/termy.terminfo"
for icon in "$here"/share/icons/hicolor/*/apps/termy.png; do
  files="$files share/icons/hicolor/$(basename "$(dirname "$(dirname "$icon")")")/apps/termy.png"
done
# The libraries the Blood build carries.
for lib in "$here"/lib/termy/*; do
  if [ -f "$lib" ]; then files="$files lib/termy/$(basename "$lib")"; fi
done

if [ "$uninstall" -eq 1 ]; then
  for f in $files; do rm -f "$prefix/$f"; done
  rmdir "$prefix/lib/termy" 2>/dev/null || true
  rm -f "$terminfo/t/termy" "$terminfo/x/xterm-termy"
  echo "Removed Termy from $prefix"
  exit 0
fi

for f in $files; do
  mkdir -p "$(dirname "$prefix/$f")"
  rm -f "$prefix/$f"   # a running Termy keeps the files it has open
  cp "$here/$f" "$prefix/$f"
done
chmod 755 "$prefix/bin/termy"
mkdir -p "$terminfo/t" "$terminfo/x"
cp "$here/share/terminfo/t/termy" "$terminfo/t/termy"
cp "$here/share/terminfo/x/xterm-termy" "$terminfo/x/xterm-termy"
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q "$prefix/share/applications" || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q -t "$prefix/share/icons/hicolor" || true
echo "Installed Termy to $prefix/bin/termy"
case ":$PATH:" in *":$prefix/bin:"*) ;; *) echo "Add $prefix/bin to PATH to run termy from a shell." ;; esac
