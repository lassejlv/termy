#!/usr/bin/env bash
set -euo pipefail

die() { echo "package-server-linux: $*" >&2; exit 1; }

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
arch="$(uname -m)"
out="$root/target/package"
while (($#)); do
  case "$1" in
    --arch) arch="${2:?--arch needs a value}"; shift 2 ;;
    --out) out="${2:?--out needs a directory}"; shift 2 ;;
    -h|--help) echo "Usage: scripts/package-server-linux.sh [--arch x86_64|aarch64] [--out DIR]"; exit 0 ;;
    *) die "unknown argument: $1" ;;
  esac
done
case "$arch" in
  x86_64) machine="Advanced Micro Devices X86-64" ;;
  arm64|aarch64) arch=aarch64; machine=AArch64 ;;
  *) die "unsupported architecture $arch" ;;
esac

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
target="$arch-unknown-linux-musl"
target_dir="${CARGO_TARGET_DIR:-$root/target}"
ln -s "$root/crates" "$work/crates"
awk '
  /^members =/ { print "members = [\"crates/engine\", \"crates/server\"]"; next }
  /^\[/ { skip = ($0 == "[patch.crates-io]") }
  !skip { print }
' "$root/Cargo.toml" > "$work/Cargo.toml"
manifest="$work/Cargo.toml"
cp "$root/Cargo.lock" "$work/Cargo.lock"
cargo metadata --format-version 1 --filter-platform "$target" --manifest-path "$manifest" > "$work/metadata.json"
python3 - "$root" "$work" <<'PY'
import json, sys, tomllib
from pathlib import Path

root, work = map(Path, sys.argv[1:])

def locked(directory):
    packages = tomllib.loads((directory / "Cargo.lock").read_text())["package"]
    return {(p["name"], p["version"], p.get("source"), p.get("checksum")) for p in packages}

if not locked(work) <= locked(root):
    sys.exit("headless dependencies differ from the workspace lockfile")

with (work / "third-party-LICENSES").open("wb") as notices:
    for package in json.loads((work / "metadata.json").read_text())["packages"]:
        if package["name"] in ("termy-server", "termy-engine"):
            continue
        if not (package["source"] or "").startswith("registry+"):
            sys.exit("unexpected non-registry dependency")
        source = Path(package["manifest_path"]).parent
        files = sorted(source.glob("LICENSE*")) + sorted(source.glob("NOTICE*"))
        if package["name"] == "aws-lc-sys":
            files.extend(sorted((source / "aws-lc/third_party").rglob("LICENSE")))
        if not files:
            sys.exit(f"missing licenses for {package['name']}")
        for path in files:
            header = f"\n{package['name']} {package['version']} / {path.relative_to(source)}\n\n"
            notices.write(header.encode() + path.read_bytes() + b"\n")
PY

cc="CC_${target//-/_}"
if [[ -z "${!cc:-}" ]]; then
  if command -v "$arch-linux-musl-gcc" >/dev/null; then
    export "$cc=$arch-linux-musl-gcc"
  elif [[ "$arch" == "$(uname -m)" ]] && command -v musl-gcc >/dev/null; then
    export "$cc=musl-gcc"
  elif command -v zig >/dev/null; then
    export "$cc=zig cc" "AR_${target//-/_}=zig ar"
    export "CFLAGS_${target//-/_}=-target $arch-linux-musl -fno-sanitize=undefined"
  else
    die "install Zig or a musl C toolchain for $arch to build the TLS provider"
  fi
fi
version="$(cargo pkgid --frozen --manifest-path "$manifest" -p termy-server)"
version="${version##*@}"
cargo build --frozen --manifest-path "$manifest" -p termy-server --bin termy-headless \
  --profile dist --target "$target" --target-dir "$target_dir" --config "target.$target.linker='rust-lld'"

bin="$target_dir/$target/dist/termy-headless"
[[ -x "$bin" ]] || die "no executable at $bin"
elf="$(LC_ALL=C readelf -Whld "$bin")"
[[ "$elf" == *ELF64* && "$elf" == *"$machine"* ]] || die "not a 64-bit $arch executable"
[[ "$elf" != *INTERP* && "$elf" != *NEEDED* ]] || die "unexpected dynamic dependency"

name="termy-server-$version-linux-$arch"
stage="$work/$name"
install -dm755 "$stage" "$stage/bin"
install -m755 "$bin" "$stage/bin/termy"
install -m755 "$root/packaging/linux/install-server.sh" "$stage/install.sh"
printf '%s\n' "$arch" > "$stage/ARCH"
chmod 644 "$stage/ARCH"
install -m644 "$root/LICENSE" "$root/packaging/linux/musl-COPYRIGHT" "$root/docs/CONTROL.md" "$stage/"
install -m644 "$work/third-party-LICENSES" "$stage/"
install -m644 "$root/packaging/terminfo/termy.terminfo" "$stage/"
install -m644 "$root/crates/engine/src/config/themes/collection-LICENSE" "$stage/themes-LICENSE"
install -m644 "$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html" "$stage/rust-COPYRIGHT.html"
mkdir -p "$out"
tar -C "$work" --sort=name --mtime="@${SOURCE_DATE_EPOCH:-0}" --owner=0 --group=0 --numeric-owner \
  -cf - "$name" | gzip -n > "$out/$name.tgz"
(
  cd "$out"
  sha256sum "$name.tgz" > "$name.tgz.sha256"
  sha256sum -c "$name.tgz.sha256"
)
echo "Wrote $out/$name.tgz and its .sha256"
