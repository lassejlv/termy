// The frame's clip table, the same on both GPU hosts (mac/metal_mac.m, linux/wgpu_linux.c).
// FrameBuffers.clips (blood_ui_present_frame's clips) fill clip-buffer slots 0..fb_cn, and each
// StrokeInst.meta[0] / TriInst.meta[0] names one of them or UI_NO_CLIP. The host appends the clips
// it shapes TextRuns and IconRuns with from fb_cn on, so neither overwrites the other.
#ifndef UI_CLIPS_H
#define UI_CLIPS_H

#include <math.h>
#include <stdbool.h>
#include <stdint.h>
#include <string.h>
#include "mac/ui_types.h"

#ifndef UI_NO_CLIP
#define UI_NO_CLIP 0xFFFFFFFFu
#endif
// StrokeInst.meta[2] bit: the stroke draws on the modal overlay layer (ui.canvas.STROKE_OVERLAY).
#define UI_STROKE_OVERLAY 4u
// QuadInst.flags / ImageInst.flags bit 2: modal overlay layer (matches ui.engine.QUAD_OVERLAY).
#ifndef UI_FLAG_OVERLAY
#define UI_FLAG_OVERLAY 4u
#endif
// QuadInst.flags / ImageInst.flags bit 5: bits 16..31 select FrameBuffers.clips[slot].
#ifndef UI_FLAG_CLIP_INDEX
#define UI_FLAG_CLIP_INDEX 32u
#endif
// Bits 8..15: ascending 8-bit draw band (0..=255), honored independently on base and overlay layers
// and ignored by all GPU shaders (matches *_DRAW_BAND_* / MAX_DRAW_BAND in pkg/ui/gpu/abi.blood).
#ifndef UI_FLAG_DRAW_BAND_SHIFT
#define UI_FLAG_DRAW_BAND_SHIFT 8u
#endif
#ifndef UI_FLAG_DRAW_BAND_MASK
#define UI_FLAG_DRAW_BAND_MASK 0xFF00u
#endif
#ifndef UI_MAX_DRAW_BAND
#define UI_MAX_DRAW_BAND 255u
#endif
// TriInst.meta[1] and StrokeInst.meta[2] bits 8..15: ascending 8-bit draw band (0..=255).
#ifndef UI_TRI_BAND_SHIFT
#define UI_TRI_BAND_SHIFT 8u
#endif
#ifndef UI_TRI_BAND_MASK
#define UI_TRI_BAND_MASK 0xFF00u
#endif
#ifndef UI_STROKE_BAND_SHIFT
#define UI_STROKE_BAND_SHIFT 8u
#endif
#ifndef UI_STROKE_BAND_MASK
#define UI_STROKE_BAND_MASK 0xFF00u
#endif
// Legacy overlay-band macro names kept for existing callers and parity checks.
#ifndef UI_FLAG_OVERLAY_BAND_SHIFT
#define UI_FLAG_OVERLAY_BAND_SHIFT 8u
#endif
#ifndef UI_FLAG_OVERLAY_BAND_MASK
#define UI_FLAG_OVERLAY_BAND_MASK 0xFF00u
#endif
#ifndef UI_MAX_OVERLAY_BAND
#define UI_MAX_OVERLAY_BAND 255u
#endif
// TextRun.align bit 2: optically center single-line text on cap height (matches ui.RUN_TRIM_CAP).
#ifndef UI_RUN_TRIM_CAP
#define UI_RUN_TRIM_CAP 0x04u
#endif
// TextRun.align bit 3: clip lane 1 holds a bit-copied uint32_t draw band (0..=255). Always paired
// with UI_RUN_CLIP_INDEX; lane 0 holds a slot in 0..fb_cn or UI_NO_CLIP when unclipped.
// Termy: lane 2 above 1 draws the run that much wider, from lane 3, points across.
#ifndef UI_RUN_BANDED
#define UI_RUN_BANDED 0x08u
#endif
// TextRun.align / IconRun.kind bit 6: lane 0 of clip holds a bit-copied uint32_t slot in 0..fb_cn.
#ifndef UI_RUN_CLIP_INDEX
#define UI_RUN_CLIP_INDEX 0x40u
#endif
#ifndef UI_ICON_CLIP_INDEX
#define UI_ICON_CLIP_INDEX 0x40u
#endif
// IconRun kind/weight masks and split 8-bit draw band (low nibble in kind[2..5], high in weight[4..7]).
#ifndef UI_ICON_KIND_MASK
#define UI_ICON_KIND_MASK 0x03u
#endif
#ifndef UI_ICON_BAND_LO_SHIFT
#define UI_ICON_BAND_LO_SHIFT 2u
#endif
#ifndef UI_ICON_BAND_LO_MASK
#define UI_ICON_BAND_LO_MASK 0x3Cu
#endif
#ifndef UI_ICON_WEIGHT_MASK
#define UI_ICON_WEIGHT_MASK 0x07u
#endif
#ifndef UI_ICON_BAND_HI_MASK
#define UI_ICON_BAND_HI_MASK 0xF0u
#endif
// 256-bit occupancy mask covering draw bands 0..=255.
#ifndef UI_BAND_MASK_WORDS
#define UI_BAND_MASK_WORDS 8u
#endif

// The clip-table ceiling, the same fact as `MAX_CLIPS` in pkg/ui/gpu/abi.blood and the three hosts
// (a `_Static_assert` in each host keeps them equal). A frame may carry this many distinct clips;
// one that names a slot past its `fb_cn` (or past this cap) is dropped by the host.
#define UI_CLIP_CAP 16384u

// Whether `cix` names one of the frame's clips (or none at all). A slot at or past `fb_cn` would
// read a shaped text or icon clip, and one past the table would read out of bounds: either falls
// closed — the host drops the instance — and never draws it across the whole window.
static inline bool clip_ok(uint32_t cix, uint32_t fb_cn) {
    return cix == UI_NO_CLIP || cix < fb_cn;
}

static inline bool inst_clip_ok(uint32_t flags, uint32_t fb_cn) {
    return (flags & UI_FLAG_CLIP_INDEX) == 0u || (flags >> 16u) < fb_cn;
}

static inline uint32_t ui_draw_band(uint32_t flags) {
    return (flags >> UI_FLAG_DRAW_BAND_SHIFT) & UI_MAX_DRAW_BAND;
}

static inline uint32_t ui_overlay_band(uint32_t flags) {
    return ui_draw_band(flags);
}

static inline uint32_t ui_run_band(const TextRun *tr) {
    if (!tr || (tr->align & (UI_RUN_BANDED | UI_RUN_CLIP_INDEX)) != (UI_RUN_BANDED | UI_RUN_CLIP_INDEX)) {
        return 0u;
    }
    uint32_t lane1 = 0u;
    memcpy(&lane1, (const uint8_t *)&tr->clip + sizeof(uint32_t), sizeof(lane1));
    return lane1 & UI_MAX_DRAW_BAND;
}

static inline uint32_t ui_icon_band(const IconRun *ic) {
    if (!ic) return 0u;
    return (uint32_t)(ic->weight & UI_ICON_BAND_HI_MASK)
        | (((uint32_t)(ic->kind & UI_ICON_BAND_LO_MASK)) >> UI_ICON_BAND_LO_SHIFT);
}

static inline uint32_t ui_tri_band(const TriInst *t) {
    return t ? ((t->meta[1] >> UI_TRI_BAND_SHIFT) & UI_MAX_DRAW_BAND) : 0u;
}

static inline uint32_t ui_stroke_band(const StrokeInst *s) {
    return s ? ((s->meta[2] >> UI_STROKE_BAND_SHIFT) & UI_MAX_DRAW_BAND) : 0u;
}

static inline void ui_band_mask_set(uint32_t mask[8], uint32_t b) {
    if (mask && b <= UI_MAX_DRAW_BAND) mask[b >> 5u] |= (1u << (b & 31u));
}

static inline bool ui_band_mask_has(const uint32_t mask[8], uint32_t b) {
    return mask != NULL && b <= UI_MAX_DRAW_BAND && (mask[b >> 5u] & (1u << (b & 31u))) != 0u;
}

static inline void ui_band_mask_or(uint32_t dst[8], const uint32_t src[8]) {
    if (!dst || !src) return;
    for (uint32_t i = 0u; i < UI_BAND_MASK_WORDS; i++) dst[i] |= src[i];
}

// Returns the lowest set band >= `from` in 0..=255, or 256u if none remain.
static inline uint32_t ui_band_mask_next(const uint32_t mask[8], uint32_t from) {
    if (!mask || from > UI_MAX_DRAW_BAND) return 256u;
    uint32_t w = from >> 5u;
    uint32_t bits = mask[w] & (~0u << (from & 31u));
    while (bits == 0u) {
        w++;
        if (w >= UI_BAND_MASK_WORDS) return 256u;
        bits = mask[w];
    }
#if defined(__clang__) || defined(__GNUC__)
    return (w << 5u) + (uint32_t)__builtin_ctz((unsigned int)bits);
#else
    uint32_t bit = 0u;
    if ((bits & 0xFFFFu) == 0u) { bit += 16u; bits >>= 16u; }
    if ((bits & 0xFFu) == 0u) { bit += 8u; bits >>= 8u; }
    if ((bits & 0xFu) == 0u) { bit += 4u; bits >>= 4u; }
    if ((bits & 0x3u) == 0u) { bit += 2u; bits >>= 2u; }
    if ((bits & 0x1u) == 0u) { bit += 1u; }
    return (w << 5u) + bit;
#endif
}

// Partitions src[0..src_count) into base instances followed by overlay instances, dropping invalid
// clip slots and stopping at dst_cap (preserving the same prefix when truncated). Zero heap
// allocations and zero reads from dst; base and overlay bands are tracked and stable-sorted
// independently, keeping an O(n) single-pass fast path whenever bands are already non-decreasing.
#define UI_DEFINE_PARTITION_BANDED(impl_name, fn_name, elem_t, is_ov_expr, clip_ok_expr, band_expr) \
static inline void impl_name(                                                                       \
    const elem_t *src, uint64_t src_count, uint32_t fb_cn,                                          \
    elem_t *dst, uint32_t dst_cap, bool sort_base,                                                  \
    uint32_t *out_base, uint32_t *out_base_max_band, uint32_t *base_mask,                           \
    uint32_t *out_ov, uint32_t *out_ov_max_band, uint32_t *ov_mask                                  \
) {                                                                                                 \
    if (base_mask) {                                                                                \
        for (uint32_t wi = 0u; wi < UI_BAND_MASK_WORDS; wi++) base_mask[wi] = 0u;                   \
    }                                                                                               \
    if (ov_mask) {                                                                                  \
        for (uint32_t wi = 0u; wi < UI_BAND_MASK_WORDS; wi++) ov_mask[wi] = 0u;                     \
    }                                                                                               \
    uint32_t base_n = 0u, base_max = 0u, ov_n = 0u, ov_max = 0u;                                    \
    if (src && dst && src_count > 0uLL && dst_cap > 0u) {                                           \
        {                                                                                           \
            uint32_t counts[UI_MAX_DRAW_BAND + 1u];                                                 \
            bool counts_init = false;                                                               \
            bool sorted = true;                                                                     \
            uint32_t prev_b = 0u;                                                                   \
            uint64_t scan_end = 0uLL;                                                               \
            for (uint64_t i = 0uLL; i < src_count && base_n < dst_cap; i++) {                       \
                const elem_t *it = &src[i];                                                         \
                if ((is_ov_expr) || !(clip_ok_expr)) continue;                                      \
                if (sort_base) {                                                                    \
                    uint32_t b = (band_expr);                                                       \
                    if (b != 0u && !counts_init) {                                                  \
                        for (uint32_t k = 0u; k <= UI_MAX_DRAW_BAND; k++) counts[k] = 0u;           \
                        counts[0u] = base_n;                                                        \
                        counts_init = true;                                                         \
                    }                                                                               \
                    if (counts_init) counts[b]++;                                                   \
                    if (base_mask) ui_band_mask_set(base_mask, b);                                  \
                    if (b > base_max) base_max = b;                                                 \
                    if (b < prev_b) sorted = false;                                                 \
                    prev_b = b;                                                                     \
                }                                                                                   \
                dst[base_n++] = *it;                                                                \
                scan_end = i + 1uLL;                                                                \
            }                                                                                       \
            if (sort_base && !sorted && counts_init) {                                              \
                uint32_t off[UI_MAX_DRAW_BAND + 1u];                                                \
                uint32_t acc = 0u;                                                                  \
                for (uint32_t k = 0u; k <= base_max; k++) {                                         \
                    off[k] = acc;                                                                   \
                    acc += counts[k];                                                               \
                }                                                                                   \
                for (uint64_t i = 0uLL; i < scan_end; i++) {                                        \
                    const elem_t *it = &src[i];                                                     \
                    if ((is_ov_expr) || !(clip_ok_expr)) continue;                                  \
                    dst[off[(band_expr)]++] = *it;                                                  \
                }                                                                                   \
            }                                                                                       \
        }                                                                                           \
        uint32_t ov_cap = dst_cap - base_n;                                                         \
        if (ov_cap > 0u) {                                                                          \
            uint32_t counts[UI_MAX_DRAW_BAND + 1u];                                                 \
            bool counts_init = false;                                                               \
            bool sorted = true;                                                                     \
            uint32_t prev_b = 0u;                                                                   \
            uint64_t scan_end = 0uLL;                                                               \
            for (uint64_t i = 0uLL; i < src_count && ov_n < ov_cap; i++) {                          \
                const elem_t *it = &src[i];                                                         \
                if (!(is_ov_expr) || !(clip_ok_expr)) continue;                                     \
                uint32_t b = (band_expr);                                                           \
                if (b != 0u && !counts_init) {                                                      \
                    for (uint32_t k = 0u; k <= UI_MAX_DRAW_BAND; k++) counts[k] = 0u;               \
                    counts[0u] = ov_n;                                                              \
                    counts_init = true;                                                             \
                }                                                                                   \
                if (counts_init) counts[b]++;                                                       \
                if (ov_mask) ui_band_mask_set(ov_mask, b);                                          \
                if (b > ov_max) ov_max = b;                                                         \
                if (b < prev_b) sorted = false;                                                     \
                prev_b = b;                                                                         \
                dst[base_n + ov_n++] = *it;                                                         \
                scan_end = i + 1uLL;                                                                \
            }                                                                                       \
            if (!sorted && counts_init) {                                                           \
                uint32_t off[UI_MAX_DRAW_BAND + 1u];                                                \
                uint32_t acc = base_n;                                                              \
                for (uint32_t k = 0u; k <= ov_max; k++) {                                           \
                    off[k] = acc;                                                                   \
                    acc += counts[k];                                                               \
                }                                                                                   \
                for (uint64_t i = 0uLL; i < scan_end; i++) {                                        \
                    const elem_t *it = &src[i];                                                     \
                    if (!(is_ov_expr) || !(clip_ok_expr)) continue;                                 \
                    dst[off[(band_expr)]++] = *it;                                                  \
                }                                                                                   \
            }                                                                                       \
        }                                                                                           \
    }                                                                                               \
    if (out_base) *out_base = base_n;                                                               \
    if (out_base_max_band) *out_base_max_band = base_max;                                           \
    if (out_ov) *out_ov = ov_n;                                                                     \
    if (out_ov_max_band) *out_ov_max_band = ov_max;                                                 \
}                                                                                                   \
static inline void fn_name(                                                                         \
    const elem_t *src, uint64_t src_count, uint32_t fb_cn,                                          \
    elem_t *dst, uint32_t dst_cap,                                                                  \
    uint32_t *out_base, uint32_t *out_base_max_band, uint32_t *base_mask,                           \
    uint32_t *out_ov, uint32_t *out_ov_max_band, uint32_t *ov_mask                                  \
) {                                                                                                 \
    impl_name(src, src_count, fb_cn, dst, dst_cap, true,                                            \
        out_base, out_base_max_band, base_mask, out_ov, out_ov_max_band, ov_mask);                  \
}

UI_DEFINE_PARTITION_BANDED(ui_partition_quads_impl, ui_partition_quads_banded, QuadInst,
    (it->flags & UI_FLAG_OVERLAY) != 0u, inst_clip_ok(it->flags, fb_cn), ui_draw_band(it->flags))
UI_DEFINE_PARTITION_BANDED(ui_partition_images_impl, ui_partition_images_banded, ImageInst,
    (it->flags & UI_FLAG_OVERLAY) != 0u, inst_clip_ok(it->flags, fb_cn), ui_draw_band(it->flags))
UI_DEFINE_PARTITION_BANDED(ui_partition_tris_impl, ui_partition_tris_banded, TriInst,
    (it->meta[1] & UI_FLAG_OVERLAY) != 0u, clip_ok(it->meta[0], fb_cn), ui_tri_band(it))
UI_DEFINE_PARTITION_BANDED(ui_partition_strokes_impl, ui_partition_strokes_banded, StrokeInst,
    (it->meta[2] & UI_STROKE_OVERLAY) != 0u, clip_ok(it->meta[0], fb_cn), ui_stroke_band(it))

#undef UI_DEFINE_PARTITION_BANDED

// Legacy overlay-only wrappers (preserve base input order while backends migrate to `*_banded`).
static inline void ui_partition_quads(
    const QuadInst *src, uint64_t src_count, uint32_t fb_cn,
    QuadInst *dst, uint32_t dst_cap,
    uint32_t *out_base, uint32_t *out_ov, uint32_t *out_max_band
) {
    ui_partition_quads_impl(src, src_count, fb_cn, dst, dst_cap, false,
        out_base, NULL, NULL, out_ov, out_max_band, NULL);
}

static inline void ui_partition_images(
    const ImageInst *src, uint64_t src_count, uint32_t fb_cn,
    ImageInst *dst, uint32_t dst_cap,
    uint32_t *out_base, uint32_t *out_ov, uint32_t *out_max_band
) {
    ui_partition_images_impl(src, src_count, fb_cn, dst, dst_cap, false,
        out_base, NULL, NULL, out_ov, out_max_band, NULL);
}

static inline uint32_t ui_quad_band_end(const QuadInst *quads, uint32_t start, uint32_t end, uint32_t band) {
    uint32_t i = start;
    while (i < end && ui_draw_band(quads[i].flags) == band) i++;
    return i;
}

static inline uint32_t ui_image_band_end(const ImageInst *imgs, uint32_t start, uint32_t end, uint32_t band) {
    uint32_t i = start;
    while (i < end && ui_draw_band(imgs[i].flags) == band) i++;
    return i;
}

static inline uint32_t ui_tri_band_end(const TriInst *tris, uint32_t start, uint32_t end, uint32_t band) {
    uint32_t i = start;
    while (i < end && ui_tri_band(&tris[i]) == band) i++;
    return i;
}

static inline uint32_t ui_stroke_band_end(const StrokeInst *strokes, uint32_t start, uint32_t end, uint32_t band) {
    uint32_t i = start;
    while (i < end && ui_stroke_band(&strokes[i]) == band) i++;
    return i;
}

static inline float ui_clip_corner_eff(float r, float dx, float dy) {
    if (!(r > 0.01f && r < 1e9f) || dx >= r || dy >= r) return 0.0f;
    float rx = r - dx;
    float ry = r - dy;
    if (rx * rx + ry * ry <= r * r) return 0.0f;
    float d = dx > dy ? dx : dy;
    return r > d ? (r - d) : 0.0f;
}

// Intersects a rounded ClipRect with an axis-aligned rectangle (x, y, w, h).
// Matches ui.engine.clip_rounded_to: an all-zero parent.rect means unclipped, and any disjoint,
// non-positive, or non-finite intersection collapses to {-1, -1, 0, 0} (matching
// ui.engine.empty_clip, never {0, 0, 0, 0} which shaders treat as unclipped). Inherited radii are
// computed against the clamped intersection and are intentionally NOT shrunk to its (w, h) so
// clip_coverage and rect_holds evaluate the exact parent corner arc (e.g. a 16 pt text line inside
// a 24 pt rounded card) and never expand past the parent arc.
static inline ClipRect ui_clip_intersect_aabb(ClipRect parent, float x, float y, float w, float h) {
    ClipRect out;
    out.rect = (blood_f32x4){ -1.0f, -1.0f, 0.0f, 0.0f };
    out.radii = (blood_f32x4){ 0.0f, 0.0f, 0.0f, 0.0f };
    if (!isfinite(x) || !isfinite(y) || !isfinite(w) || !isfinite(h) || !(w > 0.0f && h > 0.0f)) {
        return out;
    }
    float px0 = parent.rect[0], py0 = parent.rect[1];
    float pw = parent.rect[2], ph = parent.rect[3];
    bool no_parent = (px0 == 0.0f && py0 == 0.0f && pw == 0.0f && ph == 0.0f);
    float ix0 = x, iy0 = y, iw = w, ih = h;
    if (!no_parent) {
        if (!isfinite(px0) || !isfinite(py0) || !isfinite(pw) || !isfinite(ph) || !(pw > 0.0f && ph > 0.0f)) {
            return out;
        }
        ix0 = px0 > x ? px0 : x;
        iy0 = py0 > y ? py0 : y;
        double pr = (double)px0 + (double)pw;
        double pb = (double)py0 + (double)ph;
        double ar = (double)x + (double)w;
        double ab = (double)y + (double)h;
        double ix1 = pr < ar ? pr : ar;
        double iy1 = pb < ab ? pb : ab;
        iw = (float)(ix1 - (double)ix0);
        ih = (float)(iy1 - (double)iy0);
        if (!isfinite(iw) || !isfinite(ih) || !(iw > 0.0f && ih > 0.0f)) return out;
    }
    out.rect = (blood_f32x4){ ix0, iy0, iw, ih };
    if (no_parent || !(iw < 1e9f && ih < 1e9f)) return out;
    float r0 = (parent.radii[0] > 0.01f && parent.radii[0] < 1e9f) ? parent.radii[0] : 0.0f;
    float r1 = (parent.radii[1] > 0.01f && parent.radii[1] < 1e9f) ? parent.radii[1] : 0.0f;
    float r2 = (parent.radii[2] > 0.01f && parent.radii[2] < 1e9f) ? parent.radii[2] : 0.0f;
    float r3 = (parent.radii[3] > 0.01f && parent.radii[3] < 1e9f) ? parent.radii[3] : 0.0f;
    float m0 = r0 > r1 ? r0 : r1;
    float m1 = r2 > r3 ? r2 : r3;
    if (!((m0 > m1 ? m0 : m1) > 0.01f)) return out;
    double px1 = (double)px0 + (double)pw;
    double py1 = (double)py0 + (double)ph;
    double bx1 = (double)ix0 + (double)iw;
    double by1 = (double)iy0 + (double)ih;
    float dl = ix0 > px0 ? (float)((double)ix0 - (double)px0) : 0.0f;
    float dt = iy0 > py0 ? (float)((double)iy0 - (double)py0) : 0.0f;
    float dr = px1 > bx1 ? (float)(px1 - bx1) : 0.0f;
    float db = py1 > by1 ? (float)(py1 - by1) : 0.0f;
    float tl = ui_clip_corner_eff(r0, dl, dt);
    float tr = ui_clip_corner_eff(r1, dr, dt);
    float br = ui_clip_corner_eff(r2, dr, db);
    float bl = ui_clip_corner_eff(r3, dl, db);
    out.radii = (blood_f32x4){ tl, tr, br, bl };
    return out;
}

// Whether strokes[0..sn] upload as they are: base strokes before overlay strokes, no overlay
// stroke cut off past cap, and every clip index in 0..fb_cn. When so, *base_n is the base count.
static inline bool strokes_direct(
    const StrokeInst *strokes, uint32_t sn, uint64_t stroke_count, uint32_t cap, uint32_t fb_cn,
    uint32_t *base_n
) {
    bool seen_ov = false;
    uint32_t base = 0;
    for (uint32_t i = 0; i < sn; i++) {
        uint32_t cix = strokes[i].meta[0];
        if (cix != UI_NO_CLIP && cix >= fb_cn) return false;
        if ((strokes[i].meta[2] & UI_STROKE_OVERLAY) != 0u) {
            seen_ov = true;
        } else if (seen_ov) {
            return false;
        } else {
            base++;
        }
    }
    if (seen_ov && stroke_count > cap) return false;
    *base_n = base;
    return true;
}

#endif
