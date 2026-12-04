#!/usr/bin/env python3
"""Diagnose hosted ARM64 facade timing with warmed, interleaved A/A and A/B."""

from itertools import permutations
import json
import os
from pathlib import Path
import platform
import runpy
from statistics import median
import sys
from types import SimpleNamespace


if platform.machine() != "arm64" or platform.system() != "Darwin":
    raise SystemExit("this control requires a native Apple silicon runner")

report_dir = Path(sys.argv[1])
helpers = runpy.run_path(str(Path(__file__).with_name("benchmark-terminal-facades.py")))
baseline = report_dir / "baseline"
candidate = report_dir / "candidate"
roles = ("reference", "repeat", "candidate")
mib = int(os.environ["FACADE_MIB"])
report = {
    "platform": platform.platform(),
    "mib": mib,
    "baseline": helpers["fingerprint"](baseline),
    "candidate": helpers["fingerprint"](candidate),
    "warmups": [],
    "pairs": [],
}

try:
    for mode in ("feed", "damage"):
        args = SimpleNamespace(mib=mib, timeout=30, consume_damage=mode == "damage")

        def run(role, case, pair, order):
            binary, label = (candidate, "candidate") if role == "candidate" else (baseline, "baseline")
            sample = helpers["measure"](binary, label, case, pair, order, args)
            if sample["engine"] != "custom":
                raise RuntimeError(f"{role}/{case} did not use the custom engine")
            return sample

        for case in ("plain", "combining", "varied-combining", "fragmented"):
            for role in ("reference", "candidate"):
                report["warmups"].append({"mode": mode, "role": role, **run(role, case, 0, 0)})
            aa, ab = [], []
            for pair, order in enumerate(permutations(roles), start=1):
                samples = {role: run(role, case, pair, index) for index, role in enumerate(order, 1)}
                if len({sample["bytes"] for sample in samples.values()}) != 1:
                    raise RuntimeError(f"{mode}/{case}/{pair}: processed bytes differ")
                speeds = {role: sample["mib_per_second"] for role, sample in samples.items()}
                aa.append(speeds["repeat"] / speeds["reference"])
                ab.append(speeds["candidate"] / speeds["reference"])
                report["pairs"].append({
                    "mode": mode, "case": case, "order": order, "samples": samples,
                    "aa": aa[-1], "ab": ab[-1],
                })
            print(
                f"{mode}/{case}: A/A {median(aa):.3f}x ({min(aa):.3f}–{max(aa):.3f}); "
                f"A/B {median(ab):.3f}x ({min(ab):.3f}–{max(ab):.3f})",
                flush=True,
            )
finally:
    (report_dir / "same-host-control.json").write_text(json.dumps(report, indent=2) + "\n")
