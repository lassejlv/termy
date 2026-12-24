#!/usr/bin/env python3
"""Generate crates/engine/src/width/tables.rs from the Unicode Character Database.

Usage: python3 gen_width.py <ucd-dir> > ../src/width/tables.rs
       python3 gen_width.py <ucd-dir> --blood > ../../../blood/engine/width/tables.blood

<ucd-dir> must hold these files from https://www.unicode.org/Public/<version>/ucd/:
UnicodeData.txt, EastAsianWidth.txt, DerivedCoreProperties.txt,
auxiliary/GraphemeBreakProperty.txt, emoji/emoji-data.txt and
emoji/emoji-variation-sequences.txt (all flattened into one directory).

Each code point gets one property byte:
  bits 0-1  width: 0, 1 or 2 terminal cells
  bits 2-5  grapheme cluster break class (UAX #29), see CLASSES
  bit  6    may join the cluster before it on its own: zero width, or an
            emoji modifier
  bit  7    a regional indicator, which joins only another one
The bytes are stored in a three-level trie with deduplicated blocks. Code points
with emoji variation sequences (VS15/VS16 change their presentation) and emoji
modifier bases are listed separately, sorted.
The bytes are stored in a three-level trie with deduplicated blocks.
"""
import os
import re
import sys

N = 0x110000


def records(path):
    with open(path, encoding="utf-8") as f:
        for line in f:
            line = line.split("#", 1)[0].strip()
            if not line:
                continue
            fields = [x.strip() for x in line.split(";")]
            span = fields[0]
            if ".." in span:
                a, b = span.split("..")
                yield int(a, 16), int(b, 16), fields[1:]
            else:
                cp = int(span, 16)
                yield cp, cp, fields[1:]


def main():
    ucd = sys.argv[1]
    path = lambda name: os.path.join(ucd, name)

    version = re.search(r"(\d+\.\d+\.\d+)", open(path("EastAsianWidth.txt"), encoding="utf-8").readline()).group(1)

    width = [1] * N
    for a, b, (eaw,) in records(path("EastAsianWidth.txt")):
        if eaw in ("W", "F"):
            for cp in range(a, b + 1):
                width[cp] = 2

    for a, b, fields in records(path("emoji-data.txt")):
        if fields[0] == "Emoji_Presentation":
            for cp in range(a, b + 1):
                width[cp] = 2

    zero_categories = {"Mn", "Me", "Cf", "Cc", "Zl", "Zp"}
    first = None
    with open(path("UnicodeData.txt"), encoding="utf-8") as f:
        for line in f:
            fields = line.split(";")
            cp, name, category = int(fields[0], 16), fields[1], fields[2]
            if name.endswith(", First>"):
                first = cp
                continue
            start = first if name.endswith(", Last>") else cp
            first = None
            if category in zero_categories:
                for c in range(start, cp + 1):
                    width[c] = 0

    for a, b, fields in records(path("DerivedCoreProperties.txt")):
        if fields[0] == "Default_Ignorable_Code_Point":
            for cp in range(a, b + 1):
                width[cp] = 0

    for cp in list(range(0x1160, 0x1200)) + list(range(0xD7B0, 0xD800)):
        width[cp] = 0
    width[0x115F] = 2  # Hangul choseong filler starts a wide syllable block

    # Each class's position in the list is its number; keep in step with
    # ClusterClass in src/width/mod.rs.
    classes = ["Other", "Control", "Extend", "SpacingMark", "V", "T", "LV", "LVT",
               "Regional_Indicator", "Pictographic", "Consonant", "ExtendNoConjunct",
               "ZWJ", "Linker", "Prepend", "L"]
    number = {name: i for i, name in enumerate(classes)}
    gcb = ["Other"] * N
    for a, b, (prop,) in records(path("GraphemeBreakProperty.txt")):
        for cp in range(a, b + 1):
            gcb[cp] = "Control" if prop in ("CR", "LF") else prop
    incb = [None] * N
    for a, b, fields in records(path("DerivedCoreProperties.txt")):
        if fields[0] == "InCB":
            for cp in range(a, b + 1):
                incb[cp] = fields[1]
    for a, b, fields in records(path("emoji-data.txt")):
        if fields[0] == "Extended_Pictographic":
            for cp in range(a, b + 1):
                assert gcb[cp] == "Other" and incb[cp] is None, hex(cp)
                gcb[cp] = "Pictographic"
    for cp in range(N):
        if incb[cp] == "Consonant":
            assert gcb[cp] == "Other", hex(cp)
            gcb[cp] = "Consonant"
        elif incb[cp] == "Linker":
            assert gcb[cp] == "Extend", hex(cp)
            gcb[cp] = "Linker"
        elif gcb[cp] == "Extend" and incb[cp] != "Extend":
            gcb[cp] = "ExtendNoConjunct"
        elif gcb[cp] == "ZWJ":
            assert incb[cp] == "Extend", hex(cp)
    cls = [number[g] for g in gcb]

    vs_bases = sorted(
        {int(line.split("#", 1)[0].split(";")[0].split()[0], 16)
         for line in open(path("emoji-variation-sequences.txt"), encoding="utf-8")
         if line.split("#", 1)[0].strip()}
    )

    modifier = [False] * N
    modifier_bases = []
    for a, b, fields in records(path("emoji-data.txt")):
        for cp in range(a, b + 1):
            if fields[0] == "Emoji_Modifier":
                modifier[cp] = True
            elif fields[0] == "Emoji_Modifier_Base":
                modifier_bases.append(cp)
    regional = number["Regional_Indicator"]
    props = bytes(
        width[cp] | cls[cp] << 2 | (width[cp] == 0 or modifier[cp]) << 6 | (cls[cp] == regional) << 7
        for cp in range(N)
    )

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

    ty = lambda w: "u8" if w == 1 else "u16"
    print(f"// Generated by crates/engine/tools/gen_width.py from Unicode {version}. Do not edit.")
    if blood:
        print("namespace engine.width")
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
    print(emit("EMOJI_VS_BASES", "u32", vs_bases))
    print()
    print(emit("EMOJI_MODIFIER_BASES", "u32", sorted(set(modifier_bases))))


main()
