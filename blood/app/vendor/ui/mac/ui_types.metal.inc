#ifndef UI_TYPES_METAL
#define UI_TYPES_METAL
#include <metal_stdlib>
using namespace metal;

struct QuadInst {
    float4 rect;
    float4 clip;
    uint kind;
    uint flags;
    half4 radii;
    half4 border;
    half4 fill;
    half4 second_ink;
    half4 shadow;
};
static_assert(sizeof(QuadInst) == 80, "QuadInst: size");
static_assert(alignof(QuadInst) == 16, "QuadInst: align");
static_assert(__builtin_offsetof(QuadInst, rect) == 0, "QuadInst.rect: offset");
static_assert(__builtin_offsetof(QuadInst, clip) == 16, "QuadInst.clip: offset");
static_assert(__builtin_offsetof(QuadInst, kind) == 32, "QuadInst.kind: offset");
static_assert(__builtin_offsetof(QuadInst, flags) == 36, "QuadInst.flags: offset");
static_assert(__builtin_offsetof(QuadInst, radii) == 40, "QuadInst.radii: offset");
static_assert(__builtin_offsetof(QuadInst, border) == 48, "QuadInst.border: offset");
static_assert(__builtin_offsetof(QuadInst, fill) == 56, "QuadInst.fill: offset");
static_assert(__builtin_offsetof(QuadInst, second_ink) == 64, "QuadInst.second_ink: offset");
static_assert(__builtin_offsetof(QuadInst, shadow) == 72, "QuadInst.shadow: offset");

struct GlyphInst {
    float2 pos;
    half4 color;
    half2 size;
    half2 uv_pos;
    half2 uv_size;
    uint clip_ix;
};
static_assert(sizeof(GlyphInst) == 32, "GlyphInst: size");
static_assert(alignof(GlyphInst) == 8, "GlyphInst: align");
static_assert(__builtin_offsetof(GlyphInst, pos) == 0, "GlyphInst.pos: offset");
static_assert(__builtin_offsetof(GlyphInst, color) == 8, "GlyphInst.color: offset");
static_assert(__builtin_offsetof(GlyphInst, size) == 16, "GlyphInst.size: offset");
static_assert(__builtin_offsetof(GlyphInst, uv_pos) == 20, "GlyphInst.uv_pos: offset");
static_assert(__builtin_offsetof(GlyphInst, uv_size) == 24, "GlyphInst.uv_size: offset");
static_assert(__builtin_offsetof(GlyphInst, clip_ix) == 28, "GlyphInst.clip_ix: offset");

struct StrokeInst {
    float4 ctrl;
    float4 end_w;
    half4 arc;
    half4 ink;
    uint4 meta;
};
static_assert(sizeof(StrokeInst) == 64, "StrokeInst: size");
static_assert(alignof(StrokeInst) == 16, "StrokeInst: align");
static_assert(__builtin_offsetof(StrokeInst, ctrl) == 0, "StrokeInst.ctrl: offset");
static_assert(__builtin_offsetof(StrokeInst, end_w) == 16, "StrokeInst.end_w: offset");
static_assert(__builtin_offsetof(StrokeInst, arc) == 32, "StrokeInst.arc: offset");
static_assert(__builtin_offsetof(StrokeInst, ink) == 40, "StrokeInst.ink: offset");
static_assert(__builtin_offsetof(StrokeInst, meta) == 48, "StrokeInst.meta: offset");

struct TriInst {
    float2 a;
    float2 b;
    float2 c;
    half4 ink_a;
    half4 ink_b;
    half4 ink_c;
    uint4 meta;
};
static_assert(sizeof(TriInst) == 64, "TriInst: size");
static_assert(alignof(TriInst) == 16, "TriInst: align");
static_assert(__builtin_offsetof(TriInst, a) == 0, "TriInst.a: offset");
static_assert(__builtin_offsetof(TriInst, b) == 8, "TriInst.b: offset");
static_assert(__builtin_offsetof(TriInst, c) == 16, "TriInst.c: offset");
static_assert(__builtin_offsetof(TriInst, ink_a) == 24, "TriInst.ink_a: offset");
static_assert(__builtin_offsetof(TriInst, ink_b) == 32, "TriInst.ink_b: offset");
static_assert(__builtin_offsetof(TriInst, ink_c) == 40, "TriInst.ink_c: offset");
static_assert(__builtin_offsetof(TriInst, meta) == 48, "TriInst.meta: offset");

struct ImageInst {
    float4 rect;
    float4 clip;
    float4 uv;
    half4 tint;
    uint image;
    uint flags;
};
static_assert(sizeof(ImageInst) == 64, "ImageInst: size");
static_assert(alignof(ImageInst) == 16, "ImageInst: align");
static_assert(__builtin_offsetof(ImageInst, rect) == 0, "ImageInst.rect: offset");
static_assert(__builtin_offsetof(ImageInst, clip) == 16, "ImageInst.clip: offset");
static_assert(__builtin_offsetof(ImageInst, uv) == 32, "ImageInst.uv: offset");
static_assert(__builtin_offsetof(ImageInst, tint) == 48, "ImageInst.tint: offset");
static_assert(__builtin_offsetof(ImageInst, image) == 56, "ImageInst.image: offset");
static_assert(__builtin_offsetof(ImageInst, flags) == 60, "ImageInst.flags: offset");

struct IconRun {
    float4 rect;
    float4 clip;
    uint byte_off;
    uint byte_len;
    ushort size_milli;
    uchar kind;
    uchar weight;
    uchar rgba[4];
};
static_assert(sizeof(IconRun) == 48, "IconRun: size");
static_assert(alignof(IconRun) == 16, "IconRun: align");
static_assert(__builtin_offsetof(IconRun, rect) == 0, "IconRun.rect: offset");
static_assert(__builtin_offsetof(IconRun, clip) == 16, "IconRun.clip: offset");
static_assert(__builtin_offsetof(IconRun, byte_off) == 32, "IconRun.byte_off: offset");
static_assert(__builtin_offsetof(IconRun, byte_len) == 36, "IconRun.byte_len: offset");
static_assert(__builtin_offsetof(IconRun, size_milli) == 40, "IconRun.size_milli: offset");
static_assert(__builtin_offsetof(IconRun, kind) == 42, "IconRun.kind: offset");
static_assert(__builtin_offsetof(IconRun, weight) == 43, "IconRun.weight: offset");
static_assert(__builtin_offsetof(IconRun, rgba) == 44, "IconRun.rgba: offset");

struct FrameUniforms {
    float2 viewport_pt;
    float scale;
    uint frame_ix;
};
static_assert(sizeof(FrameUniforms) == 16, "FrameUniforms: size");
static_assert(alignof(FrameUniforms) == 8, "FrameUniforms: align");
static_assert(__builtin_offsetof(FrameUniforms, viewport_pt) == 0, "FrameUniforms.viewport_pt: offset");
static_assert(__builtin_offsetof(FrameUniforms, scale) == 8, "FrameUniforms.scale: offset");
static_assert(__builtin_offsetof(FrameUniforms, frame_ix) == 12, "FrameUniforms.frame_ix: offset");

struct FrostUniforms {
    float4 rect;
    float2 viewport_pt;
    float radius;
    float alpha;
    float scale;
    uint squircle;
    float2 pad;
};
static_assert(sizeof(FrostUniforms) == 48, "FrostUniforms: size");
static_assert(alignof(FrostUniforms) == 16, "FrostUniforms: align");
static_assert(__builtin_offsetof(FrostUniforms, rect) == 0, "FrostUniforms.rect: offset");
static_assert(__builtin_offsetof(FrostUniforms, viewport_pt) == 16, "FrostUniforms.viewport_pt: offset");
static_assert(__builtin_offsetof(FrostUniforms, radius) == 24, "FrostUniforms.radius: offset");
static_assert(__builtin_offsetof(FrostUniforms, alpha) == 28, "FrostUniforms.alpha: offset");
static_assert(__builtin_offsetof(FrostUniforms, scale) == 32, "FrostUniforms.scale: offset");
static_assert(__builtin_offsetof(FrostUniforms, squircle) == 36, "FrostUniforms.squircle: offset");
static_assert(__builtin_offsetof(FrostUniforms, pad) == 40, "FrostUniforms.pad: offset");

struct ClipRect {
    float4 rect;
    float4 radii;
};
static_assert(sizeof(ClipRect) == 32, "ClipRect: size");
static_assert(alignof(ClipRect) == 16, "ClipRect: align");
static_assert(__builtin_offsetof(ClipRect, rect) == 0, "ClipRect.rect: offset");
static_assert(__builtin_offsetof(ClipRect, radii) == 16, "ClipRect.radii: offset");

#endif
