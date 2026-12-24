#!/usr/bin/env python3
"""Compile and test every ```blood block of blood/PORTING.md, each in a namespace of its own."""
import os
import re
import subprocess
import sys
import tempfile

BLOOD = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
text = open(os.path.join(BLOOD, "PORTING.md"), encoding="utf-8").read()
blocks = [(text.count("\n", 0, m.start()) + 2, m.group(1)) for m in re.finditer(r"^```blood\n(.*?)^```", text, re.M | re.S)]
with tempfile.TemporaryDirectory(prefix="termy-guide-") as root:
    with open(os.path.join(root, "package.blood"), "w") as f:
        f.write('Package {\n    name: "guide"\n    toolchain: "0.0.19"\n    ffi: Ffi { symbols: ["prctl", "kqueue", "getppid"] }\n}\n')
    for line, body in blocks:
        with open(os.path.join(root, f"line_{line}_tests.blood"), "w") as f:
            f.write(f"namespace guide.line_{line}\n" + body)
    for command in (["blood", "check"], ["blood", "test"]):
        done = subprocess.run(command, cwd=root, capture_output=True, text=True)
        if done.returncode:
            sys.exit(f"PORTING.md: `{' '.join(command)}` failed (files are named after the block's first line)\n{done.stdout}{done.stderr}")
print(f"ok: {len(blocks)} blocks of PORTING.md")
