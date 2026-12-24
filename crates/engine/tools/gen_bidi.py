#!/usr/bin/env python3
"""Generate crates/engine/src/bidi/tables.rs from the Unicode Character Database.

Usage: python3 gen_bidi.py <ucd-dir> > ../src/bidi/tables.rs
       python3 gen_bidi.py <ucd-dir> --blood > ../../../blood/engine/bidi/tables.blood

<ucd-dir> must hold these files from https://www.unicode.org/Public/<version>/ucd/:
extracted/DerivedBidiClass.txt, UnicodeData.txt, BidiBrackets.txt and
BidiMirroring.txt (all flattened into one directory).

Each code point gets one property byte:
  bits 0-4  Bidi_Class, numbered as CLASSES (keep in step with BidiClass in
            src/bidi/mod.rs)
  bit  5    Bidi_Mirrored
  bits 6-7  Bidi_Paired_Bracket_Type: 0 none, 1 open, 2 close
The bytes are stored in a three-level trie with deduplicated blocks. Bracket
pairs and mirrored glyphs are sorted (code point, counterpart) lists.
"""
import os
import re
import sys

N = 0x110000
CLASSES = ["L", "R", "AL", "EN", "ES", "ET", "AN", "CS", "NSM", "BN", "B", "S", "WS", "ON",
           "LRE", "LRO", "RLE", "RLO", "PDF", "LRI", "RLI", "FSI", "PDI"]
LONG = {
    "Left_To_Right": "L", "Right_To_Left": "R", "Arabic_Letter": "AL", "European_Number": "EN",
    "European_Separator": "ES", "European_Terminator": "ET", "Arabic_Number": "AN",
    "Common_Separator": "CS", "Nonspacing_Mark": "NSM", "Boundary_Neutral": "BN",
    "Paragraph_Separator": "B", "Segment_Separator": "S", "White_Space": "WS",
    "Other_Neutral": "ON",
}


def span(text):
    if ".." in text:
        a, b = text.split("..")
        return int(a, 16), int(b, 16)
    return int(text, 16), int(text, 16)


def records(path):
    with open(path, encoding="utf-8") as f:
        for line in f:
            line = line.split("#", 1)[0].strip()
            if line:
                fields = [x.strip() for x in line.split(";")]
                yield (*span(fields[0]), fields[1:])


def main():
    ucd = sys.argv[1]
    path = lambda name: os.path.join(ucd, name)
    version = re.search(r"(\d+\.\d+\.\d+)", open(path("DerivedBidiClass.txt"), encoding="utf-8").readline()).group(1)

    number = {name: i for i, name in enumerate(CLASSES)}
    cls = [0] * N
    with open(path("DerivedBidiClass.txt"), encoding="utf-8") as f:
        for line in f:
            m = re.match(r"#\s*@missing:\s*([0-9A-F.]+)\s*;\s*(\w+)", line)
            if m:
                a, b = span(m.group(1))
                cls[a : b + 1] = [number[LONG[m.group(2)]]] * (b - a + 1)
    for a, b, (c,) in records(path("DerivedBidiClass.txt")):
        cls[a : b + 1] = [number[c]] * (b - a + 1)

    mirrored = [0] * N
    with open(path("UnicodeData.txt"), encoding="utf-8") as f:
        for line in f:
            fields = line.split(";")
            if fields[9] == "Y":
                mirrored[int(fields[0], 16)] = 1

    bracket = [0] * N
    pairs = []
    for a, _, (pair, kind) in records(path("BidiBrackets.txt")):
        bracket[a] = 1 if kind == "o" else 2
        pairs.append((a, int(pair, 16)))
    mirrors = [(a, int(m, 16)) for a, _, (m,) in records(path("BidiMirroring.txt"))]

    props = bytes(cls[cp] | mirrored[cp] << 5 | bracket[cp] << 6 for cp in range(N))

    best = None
    for s1 in range(6, 13):
        for s2 in range(2, s1):
            stage3, leaf_ids, leaves = [], {}, []
            for i in range(0, N, 1 << s2):
                leaf = props[i : i + (1 << s2)]
                if leaf not in leaf_ids:
                    leaf_ids[leaf] = len(leaf_ids)
                    stage3.append(leaf)
                leaves.append(leaf_ids[leaf])
            per_mid = 1 << (s1 - s2)
            stage2, mid_ids, stage1 = [], {}, []
            for i in range(0, len(leaves), per_mid):
                mid = tuple(leaves[i : i + per_mid])
                if mid not in mid_ids:
                    mid_ids[mid] = len(mid_ids)
                    stage2.extend(mid)
                stage1.append(mid_ids[mid])
            w1 = 1 if len(mid_ids) <= 256 else 2
            w2 = 1 if len(leaf_ids) <= 256 else 2
            size = len(stage1) * w1 + len(stage2) * w2 + len(stage3) * (1 << s2)
            if best is None or size < best[0]:
                best = (size, s1, s2, stage1, stage2, b"".join(stage3), w1, w2)

    size, s1, s2, stage1, stage2, stage3, w1, w2 = best
    print(f"best: shifts {s1}/{s2}, {size} bytes", file=sys.stderr)

    blood = "--blood" in sys.argv[2:]
    head = "pub const" if blood else "#[rustfmt::skip]\npub(super) static"
    const = "pub const" if blood else "pub(super) const"
    end = "" if blood else ";"

    def emit(name, ty, data):
        out = [f"{head} {name}: [{ty}; {len(data)}] = ["]
        for i in range(0, len(data), 24):
            out.append("    " + ", ".join(str(v) for v in data[i : i + 24]) + ",")
        out.append("]" + end)
        return "\n".join(out)

    def emit_pairs(name, data):
        out = [f"{head} {name}: [(u32, u32); {len(data)}] = ["]
        for i in range(0, len(data), 6):
            out.append("    " + " ".join(f"(0x{a:04X}, 0x{b:04X})," for a, b in data[i : i + 6]))
        out.append("]" + end)
        return "\n".join(out)

    ty = lambda w: "u8" if w == 1 else "u16"
    print(f"// Generated by crates/engine/tools/gen_bidi.py from Unicode {version}. Do not edit.")
    if blood:
        print("namespace engine.bidi")
    print()
    print(f"{const} SHIFT1: u32 = {s1}{end}")
    print(f"{const} SHIFT2: u32 = {s2}{end}")
    print()
    print(emit("STAGE1", ty(w1), stage1))
    print()
    print(emit("STAGE2", ty(w2), stage2))
    print()
    print(emit("STAGE3", "u8", list(stage3)))
    print()
    print(emit_pairs("BRACKET_PAIRS", sorted(pairs)))
    print()
    print(emit_pairs("MIRRORS", sorted(mirrors)))


main()
