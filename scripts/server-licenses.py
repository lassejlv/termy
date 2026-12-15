import json
from pathlib import Path
import sys


def locked(path):
    import tomllib

    packages = tomllib.loads(Path(path).read_text())["package"]
    return {(p["name"], p["version"], p.get("source"), p.get("checksum")) for p in packages}


if len(sys.argv) == 3 and not locked(sys.argv[2]) <= locked(sys.argv[1]):
    sys.exit("headless dependencies differ from the workspace lockfile")

metadata = json.load(sys.stdin)
packages = {p["id"]: p for p in metadata["packages"]}
edges = {n["id"]: n["dependencies"] for n in metadata["resolve"]["nodes"]}
pending = [next(k for k, p in packages.items() if p["name"] == "termy-server" and not p["source"])]
seen = set()
while pending:
    key = pending.pop()
    if key not in seen:
        seen.add(key)
        pending.extend(edges[key])

for package in sorted((packages[k] for k in seen), key=lambda p: (p["name"], p["version"])):
    if package["name"] in ("termy-server", "termy-engine") and not package["source"]:
        continue
    if not (package["source"] or "").startswith("registry+"):
        sys.exit(f"unexpected non-registry server dependency: {package['name']}")
    source = Path(package["manifest_path"]).parent
    files = sorted(source.glob("LICENSE*")) + sorted(source.glob("NOTICE*"))
    if package["name"] == "aws-lc-sys":
        files.extend(sorted((source / "aws-lc/third_party").rglob("LICENSE")))
    if not files:
        sys.exit(f"missing licenses for {package['name']}")
    for path in files:
        header = f"\n{package['name']} {package['version']} / {path.relative_to(source)}\n\n"
        sys.stdout.buffer.write(header.encode() + path.read_bytes() + b"\n")
