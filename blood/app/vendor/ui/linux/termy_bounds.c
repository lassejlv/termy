// Termy: the pixels each instance can touch, for termy_damage.c. Each function follows the vertex shader
// of its kind in shaders.wgsl.inc and what the fragment shader lets through: a change to how far one
// reaches (quad_vs' pad, a stroke's feather) belongs in both, or its edge is not redrawn.
#define _POSIX_C_SOURCE 200809L
#include "termy_render.h"
#include <math.h>
#include <string.h>
#if defined(__SSE2__)
#include <emmintrin.h>
#endif

typedef struct { float x, y, w, h; } Box;

static const UiRect EVERYWHERE = { -1000000000, -1000000000, 1000000000, 1000000000 };
static const UiRect NOWHERE = { 0, 0, 0, 0 };

static inline float minf(float a, float b) { return a < b ? a : b; }
static inline float maxf(float a, float b) { return a > b ? a : b; }
static inline float flr(float x) {
    if (!(fabsf(x) < 1e9f)) return x;
    float t = (float)(int32_t)x;
    return t > x ? t - 1.0f : t;
}
static inline float rnd(float x) {
#if defined(__SSE2__)
    return fabsf(x) < 1e9f ? (float)_mm_cvtss_si32(_mm_set_ss(x)) : x;
#else
    return rintf(x);
#endif
}
static inline int32_t to_i32(float x) { return !(x > -1e9f) ? -1000000000 : x > 1e9f ? 1000000000 : (int32_t)x; }

static inline float half_f(uint16_t h) {
    // Nearly every one is positive and in the normal range.
    if ((uint32_t)h - 0x0400u < 0x7800u) {
        uint32_t n = ((uint32_t)h << 13) + (112u << 23);
        float x;
        memcpy(&x, &n, 4u);
        return x;
    }
    _Float16 v;
    memcpy(&v, &h, 2u);
    return (float)v;
}
static inline uint64_t raw4(const blood_f16x4 *v) {
    uint64_t r;
    memcpy(&r, v, 8u);
    return r;
}

// on_pixels in the shader: whole device pixels, and at least one.
static inline void snap(float at, float size, float scale, float *out, float *out_size) {
    float lo = rnd(at * scale * 64.0f) / 64.0f, hi = rnd((at + size) * scale * 64.0f) / 64.0f;
    if (!(hi - lo >= 0.5f)) { *out = at; *out_size = size; return; }
    float a = flr(lo + 0.5f), b = maxf(flr(hi + 0.5f), a + 1.0f);
    *out = a / scale;
    *out_size = (b - a) / scale;
}
static inline Box on_pixels(const blood_f32x4 *r, float scale) {
    Box b;
    snap((*r)[0], (*r)[2], scale, &b.x, &b.w);
    snap((*r)[1], (*r)[3], scale, &b.y, &b.h);
    return b;
}

// The pixels whose centres lie in lo..hi, both ends in it.
static inline void centres(float lo, float hi, float scale, int32_t *a, int32_t *b) {
    *a = to_i32(-flr(-(lo * scale - 0.5f)));
    *b = to_i32(flr(hi * scale - 0.5f)) + 1;
}
static inline UiRect box_pixels(float x0, float y0, float x1, float y1, float scale) {
    UiRect r;
    centres(x0, x1, scale, &r.x0, &r.x1);
    centres(y0, y1, scale, &r.y0, &r.y1);
    return r;
}

UiRect ui_clip_bounds(const UiFrame *f, uint32_t slot) {
    const ClipRect *cr = &f->clips[slot];
    if (cr->rect[0] == 0.0f && cr->rect[1] == 0.0f && cr->rect[2] == 0.0f && cr->rect[3] == 0.0f) return EVERYWHERE;
    Box b = on_pixels(&cr->rect, f->scale);
    if (!(b.w > 0.0f && b.h > 0.0f && b.w < 1e9f && b.h < 1e9f)) return NOWHERE;
    return box_pixels(b.x, b.y, b.x + b.w, b.y + b.h, f->scale);
}

// What an instance's flags let through: the box of the clip they name, or its own.
static inline UiRect flags_bounds(const UiFrame *f, const UiRect *clips, uint32_t flags, const blood_f32x4 *own) {
    if ((flags & UI_FLAG_CLIP_INDEX) != 0u) return flags >> 16u < f->clip_count ? clips[flags >> 16u] : NOWHERE;
    float x = (*own)[0], y = (*own)[1], w = (*own)[2], h = (*own)[3];
    if (x == 0.0f && y == 0.0f && w == 0.0f && h == 0.0f) return EVERYWHERE;
    return w > 0.0f && h > 0.0f ? box_pixels(x, y, x + w, y + h, f->scale) : NOWHERE;
}

static UiRect quad_bounds(const UiFrame *f, const UiRect *clips, const QuadInst *q) {
    float blur = 0.0f, dy = 0.0f, alpha = 0.0f;
    if (raw4(&q->shadow) != 0u) {
        uint16_t h[4];
        memcpy(h, &q->shadow, 8u);
        blur = half_f(h[0]); dy = half_f(h[1]); alpha = half_f(h[3]);
    }
    float pad = q->kind == 0u && blur > 0.01f && alpha > 0.001f ? blur * 2.4f + fabsf(dy) + 2.0f : 1.5f;
    Box b = on_pixels(&q->rect, f->scale);
    // A sharp box ends at its edge.
    if (q->kind == 0u && pad == 1.5f && raw4(&q->radii) == 0u) pad = 0.0f;
    UiRect r = box_pixels(b.x - pad, b.y - pad, b.x + b.w + pad, b.y + b.h + pad, f->scale);
    return ui_rect_and(r, flags_bounds(f, clips, q->flags, &q->clip));
}

static UiRect glyph_bounds(const UiFrame *f, const UiRect *clips, const GlyphInst *g) {
    uint16_t size[2], uv_w;
    memcpy(size, &g->size, 4u);
    memcpy(&uv_w, &g->uv_size, 2u);
    float w = half_f(size[0]), h = half_f(size[1]);
    float bitmap = maxf(rnd(half_f(uv_w) * ((g->clip_ix >> 30u) == 3u ? (float)UI_COLOR_ATLAS_DIM : (float)UI_ATLAS_DIM)), 1.0f);
    UiRect r;
    if (w > 1.001f * bitmap) {
        float spill = 0.5f * w / bitmap + 1.0f;
        r = box_pixels(g->pos[0] - spill, g->pos[1], g->pos[0] + w + spill, g->pos[1] + h, 1.0f);
    } else {
        float px = g->pos[0], py = g->pos[1];
        int32_t x = to_i32(flr(px)), y = to_i32(flr(py));
        r = (UiRect){ x, y, x + (int32_t)w + (px > (float)x), y + (int32_t)h + (py > (float)y) };
    }
    uint32_t slot = g->clip_ix & 0xFFFFu;
    return slot < f->clip_count ? ui_rect_and(r, clips[slot]) : r;
}

static UiRect image_bounds(const UiFrame *f, const UiRect *clips, const ImageInst *m) {
    // The GPU rounds a corner to a 256th of a pixel, which can take in one more row of centres.
    float slack = 1.0f / (128.0f * f->scale);
    UiRect r = box_pixels(m->rect[0] - slack, m->rect[1] - slack, m->rect[0] + m->rect[2] + slack, m->rect[1] + m->rect[3] + slack, f->scale);
    return ui_rect_and(r, flags_bounds(f, clips, m->flags, &m->clip));
}

static UiRect stroke_bounds(const UiFrame *f, const UiRect *clips, const StrokeInst *s) {
    float pad = s->end_w[2] + 2.0f, x0, y0, x1, y1;
    if (s->meta[3] == 2u) {
        float r = s->end_w[0] + pad;
        x0 = s->ctrl[0] - r; y0 = s->ctrl[1] - r; x1 = s->ctrl[0] + r; y1 = s->ctrl[1] + r;
    } else {
        x0 = minf(s->ctrl[0], minf(s->ctrl[2], s->end_w[0])) - pad; y0 = minf(s->ctrl[1], minf(s->ctrl[3], s->end_w[1])) - pad;
        x1 = maxf(s->ctrl[0], maxf(s->ctrl[2], s->end_w[0])) + pad; y1 = maxf(s->ctrl[1], maxf(s->ctrl[3], s->end_w[1])) + pad;
    }
    UiRect r = box_pixels(x0, y0, x1, y1, f->scale);
    return s->meta[0] < f->clip_count ? ui_rect_and(r, clips[s->meta[0]]) : r;
}

static UiRect tri_bounds(const UiFrame *f, const UiRect *clips, const TriInst *t) {
    float x0 = minf(t->a[0], minf(t->b[0], t->c[0])) - 1.5f, y0 = minf(t->a[1], minf(t->b[1], t->c[1])) - 1.5f;
    float x1 = maxf(t->a[0], maxf(t->b[0], t->c[0])) + 1.5f, y1 = maxf(t->a[1], maxf(t->b[1], t->c[1])) + 1.5f;
    UiRect r = box_pixels(x0, y0, x1, y1, f->scale);
    uint32_t slot = t->meta[0] & 0xFFFFu;
    return t->meta[0] != UI_NO_CLIP && slot < f->clip_count ? ui_rect_and(r, clips[slot]) : r;
}

UiRect ui_bounds(const UiFrame *f, const UiRect *clips, uint32_t kind, uint32_t i) {
    switch (kind) {
        case UI_DRAW_QUADS:   return quad_bounds(f, clips, &f->quads[i]);
        case UI_DRAW_TRIS:    return tri_bounds(f, clips, &f->tris[i]);
        case UI_DRAW_IMAGES:  return image_bounds(f, clips, &f->images[i]);
        case UI_DRAW_STROKES: return stroke_bounds(f, clips, &f->strokes[i]);
        default:              return glyph_bounds(f, clips, &f->glyphs[i]);
    }
}
