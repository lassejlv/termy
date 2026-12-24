#!/usr/bin/env bash
# Builds Termy's Linux release packages from this checkout:
#
#   termy-VERSION-linux-ARCH.tar.gz   bin/, share/ (desktop file, icons, terminfo, docs), install.sh
#   termy_VERSION_DEBARCH.deb         /usr/bin/termy and /usr/share, built with dpkg-deb
#   Termy-VERSION-ARCH.AppImage       when appimagetool is available (--appimagetool or PATH)
#
#   scripts/package-linux.sh [--blood] [--profile dist] [--no-build] [--out DIR]
#                            [--appimagetool PATH] [--appimage-runtime PATH] [--no-appimage] [--no-deb]
#
# The binary comes from `cargo build --profile PROFILE -p termy` (default `dist`: fat LTO, one
# codegen unit, stripped). Everything lands in target/package unless --out says otherwise.
# Needs: cargo, tic (ncurses-bin), tar, gzip; dpkg-deb for the .deb.
#
# --blood packages the Blood app (blood/app) instead, under the same names and layout plus
# lib/termy/, the libraries a machine may lack; into blood/.out/package. Needs blood/tools/setup.sh
# and patchelf in place of cargo, and dpkg-dev for the .deb.
set -euo pipefail

die() { echo "package-linux: $*" >&2; exit 1; }
log() { echo "==> $*" >&2; }

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
profile=dist
blood=0
build=1
out=""
appimagetool="${APPIMAGETOOL:-}"
appimage_runtime="${APPIMAGE_RUNTIME:-}"
want_appimage=1
want_deb=1
while [[ $# -gt 0 ]]; do
  case "$1" in
    --profile) [[ $# -ge 2 ]] || die "--profile needs a value"; profile="$2"; shift 2 ;;
    --blood) blood=1; shift ;;
    --no-build) build=0; shift ;;
    --out) [[ $# -ge 2 ]] || die "--out needs a value"; out="$2"; shift 2 ;;
    --appimagetool) [[ $# -ge 2 ]] || die "--appimagetool needs a value"; appimagetool="$2"; shift 2 ;;
    --appimage-runtime) [[ $# -ge 2 ]] || die "--appimage-runtime needs a value"; appimage_runtime="$2"; shift 2 ;;
    --no-appimage) want_appimage=0; shift ;;
    --no-deb) want_deb=0; shift ;;
    -h|--help) sed -n '2,17p' "$0"; exit 0 ;;
    *) die "unknown argument: $1" ;;
  esac
done

if [[ "$blood" -eq 1 ]]; then
  export PATH="$HOME/.blood/bin:$PATH"
  tools="blood patchelf strip ldd"
  out="${out:-$root/blood/.out/package}"
else
  tools=cargo
  out="${out:-$root/target/package}"
fi
for cmd in $tools tic tar gzip; do command -v "$cmd" >/dev/null || die "$cmd is required"; done

if [[ "$blood" -eq 1 ]]; then
  version="$(sed -n 's/^ *version: "\(.*\)"$/\1/p' "$root/blood/app/package.blood")"
  [[ -n "$version" ]] || die "no version in blood/app/package.blood"
else
  version="$(cargo pkgid --manifest-path "$root/Cargo.toml" -p termy)"
  version="${version##*@}"
fi
arch="$(uname -m)"
case "$arch" in
  x86_64) deb_arch=amd64 ;;
  aarch64) deb_arch=arm64 ;;
  *) die "unsupported architecture $arch" ;;
esac

if [[ "$blood" -eq 1 ]]; then
  bin="$root/blood/.out/dist/termy"
  if [[ "$build" -eq 1 ]]; then
    log "Building termy $version (Blood)"
    mkdir -p "$(dirname "$bin")"
    # Blood builds for AVX2 unless told otherwise; the packages run wherever the Rust ones do.
    (cd "$root/blood" && blood pkg fetch >&2 &&
      BLOOD_CC="${BLOOD_CC:-clang-19}" BLOOD_CPU=generic blood build app.main -o "$bin" >&2)
  fi
else
  if [[ "$build" -eq 1 ]]; then
    log "Building termy $version ($profile)"
    cargo build --manifest-path "$root/Cargo.toml" --profile "$profile" -p termy --locked
  fi
  bin="${CARGO_TARGET_DIR:-$root/target}/$profile/termy"
fi
[[ -x "$bin" ]] || die "no binary at $bin"

# Libraries the packages carry in lib/termy. The .deb carries only the GPU library, which Debian
# doesn't package; its Depends name the X11 ones, which few desktops outside Debian install.
gpu_lib=libwgpu_native.so
x11_libs="libxcb-imdkit.so.1 libxcb-cursor.so.0 libxcb-util.so.1 libxcb-image.so.0 libxcb-render-util.so.0"

# The Rust binary links only libc, libm and libgcc_s; it opens the display, GPU and font libraries
# with dlopen. A new DT_NEEDED entry means the .deb Depends below must learn about it. The Blood
# binary opens the ones termy_lazy.c lists: here a library that links them all and calls the same
# functions stands in for it (uses). A new one means deciding whether every desktop has it or
# lib/termy must.
desktop_libs=""
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
uses="$bin"
if [[ "$blood" -eq 1 ]]; then
  lazy="$root/blood/app/vendor/ui/linux/termy_lazy.c"
  uses="$work/uses.so"
  mapfile -t opened < <(sed -n 's/^    L([A-Z]*, "\(.*\)").*/\1/p' "$lazy")
  {
    grep -o 'F([a-zA-Z][a-zA-Z0-9_]*)' "$lazy" | sed 's/F(\(.*\))/extern void \1(void);/'
    echo 'void *const uses[] = {'
    grep -o 'F([a-zA-Z][a-zA-Z0-9_]*)' "$lazy" | sed 's/F(\(.*\))/  (void *)\1,/'
    echo '};'
  } > "$work/uses.c"
  "${BLOOD_CC:-clang-19}" -shared -fPIC -Wl,-z,defs -Wl,--no-as-needed -L/usr/local/lib -Wl,-rpath,/usr/local/lib \
    "$work/uses.c" "${opened[@]/#/-l:}" -o "$uses" || die "termy_lazy.c names a function or a library that isn't here"
  desktop_libs="$gpu_lib $x11_libs libxcb.so.1 libxcb-randr.so.0 libwayland-client.so.0 libwayland-cursor.so.0
    libxkbcommon.so.0 libharfbuzz.so.0 libfontconfig.so.1 libfreetype.so.6 libdbus-1.so.3"
fi
needed="$(LC_ALL=C objdump -p "$uses" | awk '/NEEDED/ {print $2}' | sort | tr '\n' ' ')"
for lib in $needed; do
  case "$lib" in
    libc.so.6|libm.so.6|libgcc_s.so.1|ld-linux-*.so.*) ;;
    *) grep -qw -- "$lib" <<<"$desktop_libs" || die "unexpected shared library dependency $lib: update the .deb Depends" ;;
  esac
done
# The newest glibc symbol version it needs, ignoring weak symbols (std probes pidfd_spawnp).
glibc="$(LC_ALL=C objdump -T "$bin" | awk '$2 != "w" && /GLIBC_[0-9]/ {match($0, /GLIBC_[0-9.]+/); print substr($0, RSTART + 6, RLENGTH - 6)}' | sort -V | tail -n1)"
[[ -n "$glibc" ]] || die "could not read the glibc version from $bin"

mkdir -p "$out"

# Copies a library the binary opens into lib/termy, found the way the loader finds it here.
bundle() {
  local lib="$1" dir="$2" path
  path="$(ldd "$uses" | awk -v lib="$lib" '$1 == lib && $3 ~ /^\// {print $3}')"
  [[ -n "$path" ]] || die "$lib isn't installed here"
  install -Dm644 "$path" "$dir/$lib"
  strip --strip-unneeded "$dir/$lib"
  # shellcheck disable=SC2016 # the loader expands $ORIGIN
  patchelf --set-rpath '$ORIGIN' "$dir/$lib"
}

# One staged tree (prefix layout) that every package is cut from. The desktop entry is named
# after the app id the window reports (rune::set_app_id in crates/app/src/main.rs).
desktop=crates/app/assets/linux/com.lassevestergaard.termy.desktop
stage="$work/stage"
install_tree() {
  local prefix="$1"
  install -Dm755 "$bin" "$prefix/bin/termy"
  install -Dm644 "$root/$desktop" "$prefix/share/applications/$(basename "$desktop")"
  local icon
  for icon in "$root"/packaging/icons/hicolor/*/apps/termy.png; do
    local size
    size="$(basename "$(dirname "$(dirname "$icon")")")"
    install -Dm644 "$icon" "$prefix/share/icons/hicolor/$size/apps/termy.png"
  done
  mkdir -p "$prefix/share/terminfo"
  tic -x -o "$prefix/share/terminfo" "$root/packaging/terminfo/termy.terminfo"
  install -Dm644 "$root/packaging/terminfo/termy.terminfo" "$prefix/share/termy/termy.terminfo"
  install -Dm644 "$root/README.md" "$prefix/share/doc/termy/README.md"
  install -Dm644 "$root/LICENSE" "$prefix/share/doc/termy/LICENSE"
  install -Dm644 "$root/crates/app/assets/SymbolsNerdFontMono-LICENSE.txt" \
    "$prefix/share/doc/termy/SymbolsNerdFontMono-LICENSE.txt"
  install -Dm644 "$root/crates/engine/src/config/themes/collection-LICENSE" \
    "$prefix/share/doc/termy/themes-LICENSE"
  [[ "$blood" -eq 1 ]] || return 0
  # shellcheck disable=SC2016 # the loader expands $ORIGIN
  patchelf --set-rpath '$ORIGIN/../lib/termy' "$prefix/bin/termy"
  bundle "$gpu_lib" "$prefix/lib/termy"
  install -Dm644 "$root/packaging/linux/wgpu-native-LICENSE" "$prefix/share/doc/termy/wgpu-native-LICENSE"
  install -Dm644 "$root/blood/app/vendor/LICENSE" "$prefix/share/doc/termy/blood-LICENSE"
  local lib package
  for lib in $x11_libs; do
    bundle "$lib" "$prefix/lib/termy"
    # The package's name is the library's: libxcb-util.so.1 is in libxcb-util1.
    package="${lib/.so./}"
    if [[ -f "/usr/share/doc/$package/copyright" ]]; then
      install -Dm644 "/usr/share/doc/$package/copyright" "$prefix/share/doc/termy/$package-LICENSE"
    else
      die "no license for $lib in /usr/share/doc/$package"
    fi
  done
}
install_tree "$stage"

# --- tarball -------------------------------------------------------------------------------
name="termy-$version-linux-$arch"
tree="$work/$name"
cp -a "$stage" "$tree"
install -Dm755 "$root/packaging/linux/install.sh" "$tree/install.sh"
tarball="$out/$name.tar.gz"
log "Writing $tarball"
tar -C "$work" --owner=0 --group=0 --numeric-owner -czf "$tarball" "$name"

# --- .deb ----------------------------------------------------------------------------------
if [[ "$want_deb" -eq 1 ]]; then
  command -v dpkg-deb >/dev/null || die "dpkg-deb is required for the .deb (or pass --no-deb)"
  deb_root="$work/deb"
  mkdir -p "$deb_root/usr"
  cp -a "$stage/." "$deb_root/usr/"
  if [[ "$blood" -eq 1 ]]; then
    for lib in $x11_libs; do rm "$deb_root/usr/lib/termy/$lib" "$deb_root/usr/share/doc/termy/${lib/.so./}-LICENSE"; done
  fi
  # Debian keeps licenses in copyright, not next to the docs.
  rm "$deb_root/usr/share/doc/termy/LICENSE"
  {
    echo "Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/"
    echo "Upstream-Name: termy"
    echo "Source: https://github.com/lassejlv/termy"
    echo
    echo "Files: *"
    echo "Copyright: Lasse Vestergaard"
    echo "License: MIT"
    sed 's/^$/./; s/^/ /' "$root/LICENSE"
  } > "$deb_root/usr/share/doc/termy/copyright"
  gzip -9n "$deb_root/usr/share/doc/termy/README.md"
  installed_kb="$(du -sk "$deb_root/usr" | cut -f1)"
  # Debian sorts "~" before everything, so 0.2.0~beta.1 comes before 0.2.0; "-" would start
  # a Debian revision instead. The file keeps the plain version: GitHub renames "~" in release
  # asset names to ".", which would no longer match checksums.txt.
  deb_version="${version//-/\~}"
  mkdir -p "$deb_root/DEBIAN"
  # Depends: what the binary links (glibc, libgcc) plus what it always dlopens (fontconfig,
  # xkbcommon, a Vulkan loader or EGL). Recommends: the X11 libraries (Wayland needs only
  # libwayland-client), Wayland's EGL glue, and a Vulkan driver for machines without one.
  depends="libc6 (>= $glibc), libgcc-s1, libfontconfig1, libxkbcommon0, libvulkan1 | libegl1, libwayland-client0 | libx11-xcb1"
  recommends="libxkbcommon-x11-0, libx11-6, libx11-xcb1, libxcb1, libxcursor1, libxi6, libwayland-egl1, mesa-vulkan-drivers"
  if [[ "$blood" -eq 1 ]]; then
    # What the binary and the GPU library link and open, with the versions they need, from the packages
    # installed here. The Vulkan loader is opened with dlopen, and a driver by the loader: Mesa's,
    # which can draw without a GPU, or the one that came with the machine's. Nothing else draws.
    command -v dpkg-shlibdeps >/dev/null || die "dpkg-shlibdeps (dpkg-dev) is required for the .deb"
    mkdir -p "$work/shlibs/debian"
    printf 'Source: termy\n\nPackage: termy\nArchitecture: any\n' > "$work/shlibs/debian/control"
    depends="$(cd "$work/shlibs" && dpkg-shlibdeps -O --ignore-missing-info -l"$deb_root/usr/lib/termy" \
      "$deb_root/usr/bin/termy" "$uses" "$deb_root/usr/lib/termy/$gpu_lib" 2>"$work/shlibs.log" | sed -n 's/^shlibs:Depends=//p')"
    [[ -n "$depends" ]] || { cat "$work/shlibs.log" >&2; die "dpkg-shlibdeps found no dependencies"; }
    depends="$depends, libvulkan1, mesa-vulkan-drivers | vulkan-icd"
    # The keymap straight from the X server (x11_linux.c), which works without it, only slower.
    recommends="libxkbcommon-x11-0"
  fi
  cat > "$deb_root/DEBIAN/control" <<EOF
Package: termy
Version: $deb_version
Architecture: $deb_arch
Maintainer: Lasse Vestergaard <77295879+lassejlv@users.noreply.github.com>
Installed-Size: $installed_kb
Depends: $depends
${recommends:+Recommends: $recommends
}Section: x11
Priority: optional
Homepage: https://github.com/lassejlv/termy
Description: fast, minimal terminal emulator
 Termy is a GPU-rendered terminal emulator with a from-scratch VT engine:
 truecolor, styled underlines, the kitty keyboard protocol, OSC 8 links,
 OSC 52 clipboard, shell integration for bash, zsh and fish, and live config.
EOF
  deb="$out/termy_${version}_$deb_arch.deb"
  log "Writing $deb"
  dpkg-deb --root-owner-group -Zxz --build "$deb_root" "$deb" >/dev/null
fi

# --- AppImage ------------------------------------------------------------------------------
if [[ "$want_appimage" -eq 1 ]]; then
  if [[ -z "$appimagetool" ]]; then
    appimagetool="$(command -v appimagetool || true)"
  fi
  if [[ -z "$appimagetool" ]]; then
    log "Skipping the AppImage: no appimagetool (pass --appimagetool PATH or --no-appimage)"
  else
    appdir="$work/Termy.AppDir"
    mkdir -p "$appdir/usr"
    cp -a "$stage/." "$appdir/usr/"
    ln -s usr/bin/termy "$appdir/AppRun"
    cp "$root/$desktop" "$appdir/"
    cp "$root/packaging/icons/hicolor/256x256/apps/termy.png" "$appdir/termy.png"
    ln -s termy.png "$appdir/.DirIcon"
    appimage="$out/Termy-$version-$arch.AppImage"
    log "Writing $appimage"
    # appimagetool is itself an AppImage; extract-and-run works without FUSE. Without
    # --appimage-runtime it downloads the runtime it prepends from type2-runtime's moving
    # "continuous" release.
    runtime_args=()
    if [[ -n "$appimage_runtime" ]]; then
      [[ -f "$appimage_runtime" ]] || die "no AppImage runtime at $appimage_runtime"
      runtime_args=(--runtime-file "$appimage_runtime")
    fi
    ARCH="$arch" APPIMAGE_EXTRACT_AND_RUN=1 "$appimagetool" --no-appstream "${runtime_args[@]}" "$appdir" "$appimage" >&2
  fi
fi

log "Done:"
ls -l "$out" >&2
