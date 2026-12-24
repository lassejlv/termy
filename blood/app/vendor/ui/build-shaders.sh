#!/bin/sh
# Validate pkg/ui's WGSL shader (via naga when installed) and verify ABI, constant, and
# rounded-clip parity across all three backend shaders (Metal, WGSL, HLSL).
#
# Single-source naga CLI generation blocker (checked against naga 30.0.1):
#   1. No CLI binding-map flag: MSL emits [[user(fake0)]] on every buffer/texture/sampler
#      binding and injects synthetic _mslBufferSizes for arrayLength(&clips).
#   2. HLSL emits ByteAddressBuffer (t1..t5, t8) instead of StructuredBuffer<T> (t0..t5),
#      omits cbuffer DrawCB : register(b1), splits image_tex to space1, and emits bindless
#      nagaSamplerHeap[2048] / nagaGroup*SamplerIndexArray instead of static samplers s0/s1.
#   3. Naga redeclares GPU structs instead of #include "ui_types.metal.inc" and folds
#      @id(0) override constants rather than emitting [[function_constant(0)]].
#   4. Metal carries icon_fs, dual-source QuadFOut (index 0/1), and fs_blur/fs_frosted passes
#      not present in shaders.wgsl.inc.
# Until a small Rust naga driver supplies explicit binding maps and entry-point lowering, the
# three shader files stay in lockstep and are gated here.
set -eu
cd "$(dirname "$0")"

case "${1:---check}" in
    --check) ;;
    *) echo "usage: $0 [--check]" >&2; exit 2 ;;
esac

wgsl="linux/shaders.wgsl.inc"
msl="mac/shaders.metal.inc"
msl_types="mac/ui_types.metal.inc"
hlsl="win/shaders.hlsl"
clips_h="ui_clips.h"

fail=0
need() {
    file="$1"
    needle="$2"
    if ! grep -Fq -- "$needle" "$file"; then
        printf 'shader-parity: missing %s in %s\n' "$needle" "$file" >&2
        fail=1
    fi
}

# 1. ClipRect ABI (32 B: rect + radii) across all three shader backends.
need "$msl_types" "struct ClipRect {"
need "$msl_types" "static_assert(sizeof(ClipRect) == 32,"
need "$msl" "device const ClipRect *clips"
need "$wgsl" "struct ClipRect {"
need "$wgsl" "var<storage, read> clips: array<ClipRect>;"
need "$hlsl" "struct ClipRect {"
need "$hlsl" "StructuredBuffer<ClipRect>"

# 2. Shared rounded-rect SDF clip_coverage helper + sharp AABB fast path (max_r <= 0.01).
for f in "$msl" "$wgsl" "$hlsl"; do
    need "$f" "clip_coverage("
    need "$f" "max_r <= 0.01"
    need "$f" "qbox"
    need "$f" "1e9"
    need "$f" "quad_corner_radius("
    # Termy: the Metal and Vulkan targets blend in encoded sRGB and need no such correction.
    [ "$f" != "$hlsl" ] || need "$f" "txb_srgb_cov("
    need "$f" "0x3FFFu"
    need "$f" "& 32u) != 0u"
    need "$f" ">> 16u"
    need "$f" "clip_ix & 0xFFFFu"
done

# 3. Every primitive fragment shader invokes clip_coverage.
need_calls() {
    file="$1"
    min_calls="$2"
    count=$(grep -Fc "clip_coverage(" "$file" || true)
    if [ "$count" -lt "$min_calls" ]; then
        printf 'shader-parity: expected at least %s clip_coverage() occurrences in %s, found %s\n' \
            "$min_calls" "$file" "$count" >&2
        fail=1
    fi
}
# def + quad_fs + tri_fs + glyph_fs + icon_fs + stroke_fs + image_fs = 7
need_calls "$msl" 7
# def + quad_fs + vibrancy_fs + glyph_fs + stroke_fs + image_fs + tri_fs = 7
need_calls "$wgsl" 7
# def + quad_fs + vibrancy_fs + tri_fs + glyph_fs + stroke_fs + image_fs = 7
need_calls "$hlsl" 7

# 4. Clip-table capacity constant parity.
need "$clips_h" "#define UI_CLIP_CAP 16384u"
need "$clips_h" "#define UI_FLAG_CLIP_INDEX 32u"
need "$clips_h" "#define UI_RUN_CLIP_INDEX 0x40u"
need "$clips_h" "#define UI_ICON_CLIP_INDEX 0x40u"
need "$msl" "16384u"
need "$wgsl" "arrayLength(&clips)"
need "$hlsl" "clip_count"

# 4b. Verify checked-in macOS metallib matches ui_types.metal.inc + shaders.metal.inc.
if command -v shasum >/dev/null 2>&1; then
    if ! sh mac/build-metallib.sh --check; then
        fail=1
    fi
fi

# 4c. Verify checked-in Windows DXIL bytecode matches shaders.hlsl and its manifest hash.
if ! sh win/build-dxil.sh --check; then
    fail=1
fi

# 5. Validate WGSL via naga when available.
naga_bin="${NAGA:-}"
if [ -z "$naga_bin" ]; then
    if command -v naga >/dev/null 2>&1; then
        naga_bin="$(command -v naga)"
    elif [ -n "${HOME:-}" ] && [ -x "$HOME/.cargo/bin/naga" ]; then
        naga_bin="$HOME/.cargo/bin/naga"
    fi
fi

if [ -n "$naga_bin" ]; then
    tmp=$(mktemp -d "${TMPDIR:-/tmp}/ui-shaders.XXXXXXXX")
    trap 'rm -rf "$tmp"' EXIT
    cp "$wgsl" "$tmp/ui.wgsl"
    if ! "$naga_bin" "$tmp/ui.wgsl" >/dev/null; then
        printf 'shader-parity: naga validation failed for %s\n' "$wgsl" >&2
        fail=1
    else
        ver=$("$naga_bin" --version 2>/dev/null || echo "unknown")
        printf 'shader-parity: ok (naga %s validated %s)\n' "$ver" "$wgsl"
    fi
else
    printf 'shader-parity: ok (naga not installed; skipped WGSL parse check)\n'
fi

exit "$fail"