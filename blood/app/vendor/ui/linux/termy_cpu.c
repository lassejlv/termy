// Termy: the renderer on the CPU, as Rune has one. It draws a window until its GPU is there, and for
// good on a machine without one, where it costs a fraction of a software Vulkan driver. Every
// function that shades a pixel is the one of the same name in shaders.wgsl.inc: change both.
#define _POSIX_C_SOURCE 200809L
#include "termy_render.h"
#include <math.h>
#include <stdlib.h>
#include <string.h>
#if defined(__SSE2__)
#include <emmintrin.h>
#endif

typedef struct { float x, y; } V2;
typedef struct { float r, g, b, a; } Ink;

#define INKS   512u
#define TABLES 64u
// The text gamma's exponents, in steps too small to move a byte.
#define EXPONENTS 200u
#define EXPONENT_STEP (0.19f / (float)(EXPONENTS - 1u))
struct UiCpu {
    struct { uint64_t raw; Ink ink; bool set; } inks[INKS];
    // A text colour at each coverage, as bytes; 0 until a glyph needs it.
    struct { uint64_t raw; uint32_t exponent; bool set; uint32_t at[256]; } tables[TABLES];
    // A coverage to each exponent, 0 until a glyph needs it.
    float    gamma[EXPONENTS][256];
    float    unit[256];
    UiFrame  f;
    uint32_t *px;
    uint32_t stride;
};

// --- Numbers -------------------------------------------------------------------------------------

static inline float rnd(float x) {
#if defined(__SSE2__)
    return fabsf(x) < 1e9f ? (float)_mm_cvtss_si32(_mm_set_ss(x)) : x;
#else
    return rintf(x);
#endif
}
static inline float flr(float x) {
    if (!(fabsf(x) < 1e9f)) return x;
    float t = (float)(int32_t)x;
    return t > x ? t - 1.0f : t;
}
static inline float minf(float a, float b) { return a < b ? a : b; }
static inline float maxf(float a, float b) { return a > b ? a : b; }
static inline float clampf(float x, float lo, float hi) { return minf(maxf(x, lo), hi); }
static inline float unit01(float x) { return clampf(x, 0.0f, 1.0f); }
static inline float mixf(float a, float b, float t) { return a + (b - a) * t; }
static inline float len2(float x, float y) { return sqrtf(x * x + y * y); }
static inline int32_t to_i32(float x) { return !(x > -1e9f) ? -1000000000 : x > 1e9f ? 1000000000 : (int32_t)x; }

static inline float half_f(uint16_t h) {
    // Nearly every one is positive and in the normal range.
    if ((uint32_t)h - 0x0400u < 0x7800u) {
        uint32_t n = ((uint32_t)h << 13) + (112u << 23);
        float x;
        memcpy(&x, &n, 4u);
        return x;
    }
    uint32_t o = (uint32_t)(h & 0x7FFFu) << 13, exp = o & 0x0F800000u;
    o += 112u << 23;
    float f;
    if (exp == 0x0F800000u) o += 112u << 23;
    if (exp == 0u) {
        o += 1u << 23;
        memcpy(&f, &o, 4u);
        f -= 6.103515625e-05f;
    } else memcpy(&f, &o, 4u);
    return (h & 0x8000u) ? -f : f;
}
static inline void half4(const blood_f16x4 *v, float out[4]) {
    uint16_t h[4];
    memcpy(h, v, 8u);
    for (int i = 0; i < 4; i++) out[i] = half_f(h[i]);
}
static inline V2 half2(const blood_f16x2 *v) {
    uint16_t h[2];
    memcpy(h, v, 4u);
    return (V2){ half_f(h[0]), half_f(h[1]) };
}

// --- Colours -------------------------------------------------------------------------------------

static const uint32_t UNIT_UNDER[8] = { 0x81043800u, 0xffffffbfu, 0u, 0xfffc0002u, 0x10u, 0x08000000u, 0x00800000u, 0xaaaa0000u };
static const uint32_t UNIT_OVER[8] = { 0xc000u, 0x40u, 0x40u, 0x8000u, 0x20u, 0x10000001u, 0u, 0u };

UiCpu *ui_cpu_create(void) {
    UiCpu *c = calloc(1, sizeof(UiCpu));
    if (!c) return NULL;
    for (uint32_t v = 0; v < 256u; v++) {
        float r = (float)v / 255.0f;
        if ((UNIT_UNDER[v >> 5] >> (v & 31u)) & 1u) r *= 0.9999999f;
        else if ((UNIT_OVER[v >> 5] >> (v & 31u)) & 1u) r *= 1.0000001f;
        c->unit[v] = r;
    }
    return c;
}

void ui_cpu_destroy(UiCpu *c) { free(c); }

static inline float srgb_encode(float x) {
    float v = unit01(x);
    return v <= 0.0031308f ? v * 12.92f : 1.055f * powf(v, 1.0f / 2.4f) - 0.055f;
}

static inline uint64_t raw4(const blood_f16x4 *v) {
    uint64_t raw;
    memcpy(&raw, v, 8u);
    return raw;
}

static Ink ink(UiCpu *c, const blood_f16x4 *v) {
    uint64_t raw = raw4(v);
    uint32_t at = (uint32_t)((raw * 0x9E3779B97F4A7C15uLL) >> 55);
    if (c->inks[at].set && c->inks[at].raw == raw) return c->inks[at].ink;
    float f[4];
    half4(v, f);
    Ink k = { 0 };
    if (f[3] > 0.0f) {
        float steps = f[3] * 510.0f, a = fabsf(steps - rnd(steps)) < steps * 0.0005f ? rnd(steps) / 510.0f : f[3];
        float *out[3] = { &k.r, &k.g, &k.b };
        for (int i = 0; i < 3; i++) *out[i] = c->unit[(uint32_t)rnd(srgb_encode(f[i] / f[3]) * 255.0f) & 255u] * a;
        k.a = a;
    }
    c->inks[at].raw = raw;
    c->inks[at].ink = k;
    c->inks[at].set = true;
    return k;
}

static inline Ink scaled(Ink k, float s) { return (Ink){ k.r * s, k.g * s, k.b * s, k.a * s }; }
static inline uint32_t byte_of(float x) { return (uint32_t)rnd(unit01(x) * 255.0f); }
static inline uint32_t bytes_of(Ink k) { return byte_of(k.a) << 24 | byte_of(k.r) << 16 | byte_of(k.g) << 8 | byte_of(k.b); }

// Source over destination, both premultiplied bytes, each channel to the nearest.
static inline uint32_t over_bytes(uint32_t s, uint32_t d) {
    uint32_t ia = 255u - (s >> 24);
    uint32_t rb = (d & 0x00FF00FFu) * ia + 0x00800080u, ag = ((d >> 8) & 0x00FF00FFu) * ia + 0x00800080u;
    rb = ((rb + ((rb >> 8) & 0x00FF00FFu)) >> 8) & 0x00FF00FFu;
    ag = (ag + ((ag >> 8) & 0x00FF00FFu)) & 0xFF00FF00u;
    return s + (rb | ag);
}
static inline uint32_t over_ink(Ink s, uint32_t d) {
    float ia = (1.0f - s.a) / 255.0f;
    return bytes_of((Ink){ s.r + (float)((d >> 16) & 255u) * ia, s.g + (float)((d >> 8) & 255u) * ia,
                           s.b + (float)(d & 255u) * ia, s.a + (float)(d >> 24) * ia });
}

static inline Ink dithered(int32_t x, int32_t y, Ink k) {
    float n = 0.06711056f * ((float)x + 0.5f) + 0.00583715f * ((float)y + 0.5f);
    n = 52.9829189f * (n - flr(n));
    float d = ((n - flr(n)) - 0.5f) / 255.0f * k.a;
    return (Ink){ maxf(k.r + d, 0.0f), maxf(k.g + d, 0.0f), maxf(k.b + d, 0.0f), k.a };
}

// --- Boxes and clips -----------------------------------------------------------------------------

typedef struct { float x, y, w, h; } Box;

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
static inline float line_width(float w, float scale) {
    return w > 0.0f ? maxf(flr(w * scale + 1.0f / 64.0f), 1.0f) / scale : w;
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

static const UiRect EVERYWHERE = { -1000000000, -1000000000, 1000000000, 1000000000 };
static const UiRect NOWHERE = { 0, 0, 0, 0 };

typedef struct {
    UiRect px;
    bool   round;
    Box    b;
    float  r[4], most;
} Clip;

static Clip clip_at(const UiFrame *f, uint32_t slot) {
    Clip c = { .px = EVERYWHERE };
    const ClipRect *cr = &f->clips[slot];
    if (cr->rect[0] == 0.0f && cr->rect[1] == 0.0f && cr->rect[2] == 0.0f && cr->rect[3] == 0.0f) return c;
    c.b = on_pixels(&cr->rect, f->scale);
    if (!(c.b.w > 0.0f && c.b.h > 0.0f && c.b.w < 1e9f && c.b.h < 1e9f)) { c.px = NOWHERE; return c; }
    c.px = box_pixels(c.b.x, c.b.y, c.b.x + c.b.w, c.b.y + c.b.h, f->scale);
    for (int i = 0; i < 4; i++) {
        float r = cr->radii[i];
        c.r[i] = r > 0.01f && r < 1e9f ? r : 0.0f;
        c.most = maxf(c.most, c.r[i]);
    }
    c.round = c.most > 0.01f;
    return c;
}
// An instance's own clip, for one that names no slot.
static Clip clip_own(const blood_f32x4 *r, float scale) {
    Clip c = { .px = EVERYWHERE };
    float x = (*r)[0], y = (*r)[1], w = (*r)[2], h = (*r)[3];
    if (x == 0.0f && y == 0.0f && w == 0.0f && h == 0.0f) return c;
    c.px = w > 0.0f && h > 0.0f ? box_pixels(x, y, x + w, y + h, scale) : NOWHERE;
    return c;
}
static Clip clip_flags(const UiFrame *f, uint32_t flags, const blood_f32x4 *own) {
    if ((flags & UI_FLAG_CLIP_INDEX) == 0u) return clip_own(own, f->scale);
    uint32_t slot = flags >> 16u;
    return slot < f->clip_count ? clip_at(f, slot) : (Clip){ .px = NOWHERE };
}

// clip_coverage for a pixel inside the clip's box.
static float clip_coverage(const Clip *c, float x, float y, float aa) {
    float x0 = c->b.x, y0 = c->b.y, x1 = x0 + c->b.w, y1 = y0 + c->b.h;
    float qx = maxf(x0 - x, x - x1), qy = maxf(y0 - y, y - y1);
    float d = len2(maxf(qx, 0.0f), maxf(qy, 0.0f)) + minf(maxf(qx, qy), 0.0f);
    float tl = c->r[0], tr = c->r[1], br = c->r[2], bl = c->r[3];
    if (tl > 0.0f && x < x0 + tl && y < y0 + tl) d = maxf(d, len2(x - (x0 + tl), y - (y0 + tl)) - tl);
    if (tr > 0.0f && x > x1 - tr && y < y0 + tr) d = maxf(d, len2(x - (x1 - tr), y - (y0 + tr)) - tr);
    if (br > 0.0f && x > x1 - br && y > y1 - br) d = maxf(d, len2(x - (x1 - br), y - (y1 - br)) - br);
    if (bl > 0.0f && x < x0 + bl && y > y1 - bl) d = maxf(d, len2(x - (x0 + bl), y - (y1 - bl)) - bl);
    return unit01(0.5f - d / (2.0f * aa));
}
// Row 'y' of a box: the pixels the corners and a soft edge of 'inset' points stay clear of.
static void row_core(Box b, float most, float inset, float y, float scale, int32_t *x0, int32_t *x1) {
    if (y < b.y + inset || y > b.y + b.h - inset) { *x0 = *x1 = 0; return; }
    bool corner = most > 0.01f && (y < b.y + most + inset || y > b.y + b.h - most - inset);
    float in = inset + (corner ? most : 0.0f);
    centres(b.x + in, b.x + b.w - in, scale, x0, x1);
}

// --- Quads ---------------------------------------------------------------------------------------

typedef struct {
    const QuadInst *q;
    Box    rect;
    float  hw, hh, aa, scale;
    float  r4[4], max_rad, border, sh[4], b4[4];
    Ink    fill, edge;
    bool   squircle, shadow, rim;
} Quad;

static Quad quad_of(UiCpu *c, const QuadInst *q, float scale) {
    Quad k = { .q = q, .scale = scale, .aa = 0.5f / maxf(scale, 1.0f), .rect = on_pixels(&q->rect, scale) };
    k.hw = k.rect.w * 0.5f;
    k.hh = k.rect.h * 0.5f;
    half4(&q->radii, k.r4);
    half4(&q->shadow, k.sh);
    half4(&q->border, k.b4);
    k.max_rad = maxf(maxf(k.r4[0], k.r4[1]), maxf(k.r4[2], k.r4[3]));
    k.border = line_width(k.b4[0], scale);
    k.fill = ink(c, &q->fill);
    k.edge = ink(c, &q->second_ink);
    k.squircle = (q->flags & 1u) != 0u;
    k.shadow = q->kind == 0u && k.sh[0] > 0.01f && k.sh[3] > 0.001f;
    k.rim = k.border > 0.01f && k.edge.a > 0.001f;
    return k;
}

static float sdf_rrect(float px, float py, float hw, float hh, float r, bool squircle) {
    float min_half = minf(hw, hh), rad = minf(r, min_half);
    float qx = fabsf(px) - (hw - rad), qy = fabsf(py) - (hh - rad);
    float ox = maxf(qx, 0.0f), oy = maxf(qy, 0.0f), outer;
    if (squircle && rad > 1.5f && rad < min_half * 0.95f && ox > 0.0f && oy > 0.0f) {
        float t = unit01((rad / maxf(min_half, 1e-4f) - 0.55f) / 0.4f);
        float p = mixf(2.7f, 2.0f, t * t * (3.0f - 2.0f * t));
        outer = powf(powf(ox / rad, p) + powf(oy / rad, p), 1.0f / p) * rad;
    } else outer = len2(ox, oy);
    return outer + minf(maxf(qx, qy), 0.0f) - rad;
}

static float erf2(float x) {
    float a = fabsf(x), r = 1.0f + (0.278393f + (0.230389f + 0.078108f * (a * a)) * a) * a;
    r *= r;
    float s = x > 0.0f ? 1.0f : x < 0.0f ? -1.0f : 0.0f;
    return s - s / (r * r);
}
static float shadow_row(float x, float y, float sigma, const float r[4], float hw, float hh) {
    float left = y > 0.0f ? r[3] : r[0], right = y > 0.0f ? r[2] : r[1], k = sqrtf(0.5f) / sigma;
    float dl = minf(hh - left - fabsf(y), 0.0f), dr = minf(hh - right - fabsf(y), 0.0f);
    float cl = hw - left + sqrtf(maxf(0.0f, left * left - dl * dl)), cr = hw - right + sqrtf(maxf(0.0f, right * right - dr * dr));
    return (0.5f + 0.5f * erf2((x + cl) * k)) - (0.5f + 0.5f * erf2((x - cr) * k));
}
static float box_shadow(float px, float py, float hw, float hh, float sigma, const float r[4]) {
    float start = clampf(-3.0f * sigma, py - hh, py + hh), end = clampf(3.0f * sigma, py - hh, py + hh);
    float step = (end - start) / 4.0f, y = start + step * 0.5f, v = 0.0f;
    for (int i = 0; i < 4; i++, y += step) {
        float g = expf(-(y * y) / (2.0f * sigma * sigma)) / (sqrtf(2.0f * 3.14159265f) * sigma);
        v += shadow_row(px, py - y, sigma, r, hw, hh) * g * step;
    }
    return v;
}

// Glass (kind 2 a surface, kind 3 a pill).
static bool shade_glass(const Quad *k, float ptx, float pty, float px, float py, float d, float cov, float clip, Ink *out) {
    (void)ptx;
    if (cov <= 0.0005f) return false;
    const float *rim = k->b4, *lit = k->sh;
    Ink ri = k->edge;
    bool pill = k->q->kind == 3u;
    float kk = maxf(k->max_rad * 1.25f, 12.0f);
    float kx = minf(kk, maxf(k->hw * 0.85f, 2.0f)), ky = minf(kk, maxf(k->hh * 0.85f, 2.0f));
    float rx = expf(-maxf(k->hw - px, 0.0f) / kx) - expf(-maxf(k->hw + px, 0.0f) / kx);
    float ry = expf(-maxf(k->hh - py, 0.0f) / ky) - expf(-maxf(k->hh + py, 0.0f) / ky);
    float n = sqrtf(rx * rx + ry * ry + 0.015f), nx = rx / n, ny = ry / n;
    float top = unit01(-ny), bot = unit01(ny), dl = len2(0.65f, 0.76f);
    float tl = powf(unit01((nx * -0.65f + ny * -0.76f) / dl), 2.1f), br = powf(unit01((nx * 0.65f + ny * 0.76f) / dl), 2.4f);
    float hr = 1.0f, hg = 1.0f, hb = 1.0f;
    if (ri.a > 0.0005f) {
        float m = maxf(ri.a, 0.0005f), r = unit01(ri.r / m), g = unit01(ri.g / m), b = unit01(ri.b / m), most = maxf(maxf(r, g), maxf(b, 0.001f));
        hr = r / most; hg = g / most; hb = b / most;
    }
    Ink col = scaled(k->fill, cov);
    if (lit[2] > 0.0005f) {
        float s = expf(-unit01((pty - k->rect.y) / maxf(k->rect.h, 1.0f)) * 5.2f) * lit[2] * cov;
        col = (Ink){ col.r + hr * s, col.g + hg * s, col.b + hb * s, unit01(col.a + s * 0.4f) };
    }
    if (rim[2] > 0.0005f) {
        float fresnel = expf(-maxf(-d, 0.0f) / (maxf(rim[1], 1.0f) * 0.36f)) * cov;
        float w = pill ? 0.45f + 0.65f * top : 0.72f + 0.28f * top + 0.14f * bot + lit[1] * (0.25f * tl + 0.18f * br);
        float g = fresnel * rim[2] * w, a = clampf(g * 0.82f, 0.0f, 0.88f);
        col = (Ink){ hr * g + col.r * (1.0f - a), hg * g + col.g * (1.0f - a), hb * g + col.b * (1.0f - a), a + col.a * (1.0f - a) };
    }
    float ring = unit01(cov - unit01(0.5f - (d + maxf(rim[0], 0.5f)) / (2.0f * k->aa)));
    if (ring > 0.0005f && ri.a > 0.0005f) {
        float w = pill ? 0.30f + 0.85f * top : 0.45f + 0.55f * top + 0.25f * bot + lit[0] * (0.35f * tl + 0.22f * br);
        Ink bc = scaled(ri, ring * w);
        if ((k->q->flags & 16u) == 0u && rim[3] > 0.0005f) {
            float prism = rim[3] * ring * (0.35f + 0.65f * (tl + br)) * 0.35f;
            bc.r += unit01(-nx) * prism;
            bc.g += unit01(fabsf(ny)) * 0.5f * prism;
            bc.b += unit01(nx) * prism;
        }
        float ia = 1.0f - unit01(bc.a);
        col = (Ink){ bc.r + col.r * ia, bc.g + col.g * ia, bc.b + col.b * ia, bc.a + col.a * ia };
    }
    *out = scaled(col, clip);
    return out->a > 0.0005f;
}

// quad_fs for one pixel. False where it draws nothing.
static bool shade_quad(const Quad *k, int32_t x, int32_t y, float clip, Ink *out) {
    float ptx = ((float)x + 0.5f) / k->scale, pty = ((float)y + 0.5f) / k->scale;
    float px = ptx - (k->rect.x + k->hw), py = pty - (k->rect.y + k->hh), aa = k->aa;
    float rad = maxf(px > 0.0f ? (py > 0.0f ? k->r4[2] : k->r4[1]) : (py > 0.0f ? k->r4[3] : k->r4[0]), 0.0f);
    float d = sdf_rrect(px, py, k->hw, k->hh, rad, k->squircle);
    float cov = k->max_rad <= 0.01f ? (fabsf(px) <= k->hw && fabsf(py) <= k->hh ? 1.0f : 0.0f) : unit01(0.5f - d / (2.0f * aa));
    switch (k->q->kind) {
        case 1u: out->a = cov * clip; return out->a > 0.0005f;
        case 2u: case 3u:
            if (!shade_glass(k, ptx, pty, px, py, d, cov, clip, out)) return false;
            *out = dithered(x, y, *out);
            return true;
        case 4u: {
            float ux = px / maxf(k->hw, 1e-4f), uy = py / maxf(k->hh, 1e-4f), d2 = ux * ux + uy * uy;
            if (d2 >= 1.0f) return false;
            float sigma = k->sh[0] > 0.01f ? k->sh[0] : 0.45f, kk = 0.5f / (sigma * sigma), e = expf(-kk);
            *out = scaled(k->fill, unit01((expf(-kk * d2) - e) / maxf(1.0f - e, 1e-5f)) * (1.0f - d2) * clip);
            if (out->a <= 0.0005f) return false;
            *out = dithered(x, y, *out);
            return true;
        }
        case 5u: {
            if (cov <= 0.0005f) return false;
            float t = k->sh[0] > 0.5f ? unit01((pty - k->rect.y) / maxf(k->rect.h, 1.0f)) : unit01((ptx - k->rect.x) / maxf(k->rect.w, 1.0f));
            float ra = 0.0f;
            if (k->border > 0.01f && k->sh[1] > 0.001f) ra = unit01(k->sh[1] * unit01(cov - unit01(0.5f - (d + k->border) / (2.0f * aa))));
            float s = maxf(cov - ra, 0.0f);
            Ink a = k->fill, b = k->edge;
            *out = scaled((Ink){ ra + mixf(a.r, b.r, t) * s, ra + mixf(a.g, b.g, t) * s, ra + mixf(a.b, b.b, t) * s, ra + mixf(a.a, b.a, t) * s }, clip);
            if (out->a <= 0.0005f) return false;
            *out = dithered(x, y, *out);
            return true;
        }
        default: break;
    }
    float under = 0.0f, s = k->scale;
    if (k->shadow) {
        float most = minf(k->hw, k->hh), r[4];
        for (int i = 0; i < 4; i++) r[i] = minf(maxf(k->r4[i], 0.0f), most) * s;
        under = box_shadow(px * s, (py - k->sh[1]) * s, k->hw * s, k->hh * s, maxf(k->sh[0] * 0.5f * s, 0.01f), r) * k->sh[3];
    }
    Ink over = scaled(k->fill, cov), e = k->edge;
    if (k->rim) {
        float ring = maxf(cov - unit01(0.5f - (d + k->border) / (2.0f * aa)), 0.0f);
        float fu = k->max_rad > 0.01f && e.a > 0.999f ? unit01(0.5f - (d + k->border * 0.5f) / (2.0f * aa)) : cov;
        float w = fu * (1.0f - e.a * ring);
        over = (Ink){ e.r * ring + k->fill.r * w, e.g * ring + k->fill.g * w, e.b * ring + k->fill.b * w, e.a * ring + k->fill.a * w };
    } else if (under == 0.0f && k->fill.a < 1.0f) {
        over = scaled(over, clip);
        over = (Ink){ rnd(unit01(over.r) * 255.0f) / 255.0f, rnd(unit01(over.g) * 255.0f) / 255.0f, rnd(unit01(over.b) * 255.0f) / 255.0f, rnd(unit01(over.a) * 255.0f) / 255.0f };
        *out = over;
        return over.a > 0.0f;
    }
    *out = scaled((Ink){ over.r, over.g, over.b, over.a + under * (1.0f - over.a) }, clip);
    return out->a > 0.0005f;
}

static inline void fill_row(uint32_t *row, int32_t x0, int32_t x1, uint32_t s) {
    if (s >> 24 == 255u) { for (int32_t x = x0; x < x1; x++) row[x] = s; }
    else for (int32_t x = x0; x < x1; x++) row[x] = over_bytes(s, row[x]);
}

static void draw_quad(UiCpu *c, const QuadInst *q, UiRect r) {
    const UiFrame *f = &c->f;
    Quad k = quad_of(c, q, f->scale);
    Clip clip = clip_flags(f, q->flags, &q->clip);
    // The middle of the box is one colour: nothing, bytes, or a fill that blends as it is.
    enum { EACH, NOTHING, BYTES, INK } mid = EACH;
    if (q->kind == 0u) {
        if (k.fill.a >= 1.0f || (!k.shadow && !k.rim)) mid = k.fill.a > 0.0f ? BYTES : NOTHING;
        else if (!k.shadow) mid = k.fill.a > 0.0f ? INK : NOTHING;
    }
    uint32_t solid = bytes_of(k.fill);
    if (mid == BYTES && k.max_rad <= 0.01f && !k.shadow && !k.rim && !clip.round) {
        r = ui_rect_and(r, box_pixels(k.rect.x, k.rect.y, k.rect.x + k.rect.w, k.rect.y + k.rect.h, f->scale));
        if (solid >> 24) for (int32_t y = r.y0; y < r.y1; y++) fill_row(c->px + (size_t)y * c->stride, r.x0, r.x1, solid);
        return;
    }
    float soft = 1.0f / f->scale;
    for (int32_t y = r.y0; y < r.y1; y++) {
        uint32_t *row = c->px + (size_t)y * c->stride;
        float pty = ((float)y + 0.5f) / f->scale;
        int32_t m0 = r.x1, m1 = r.x1, c0 = r.x0, c1 = r.x1;
        if (clip.round) row_core(clip.b, clip.most, soft, pty, f->scale, &c0, &c1);
        if (mid != EACH) {
            row_core(k.rect, k.max_rad, soft + (k.rim ? k.border : 0.0f), pty, f->scale, &m0, &m1);
            m0 = m0 > c0 ? m0 : c0;
            m1 = m1 < c1 ? m1 : c1;
            if (m0 < r.x0) m0 = r.x0;
            if (m1 > r.x1) m1 = r.x1;
            if (m0 >= m1) m0 = m1 = r.x1;
        }
        for (int32_t x = r.x0; x < r.x1; x++) {
            if (x == m0 && m0 < m1) {
                if (mid == BYTES) fill_row(row, m0, m1, solid);
                else if (mid == INK) for (; x < m1; x++) row[x] = over_ink(k.fill, row[x]);
                x = m1 - 1;
                continue;
            }
            float cov = clip.round && (x < c0 || x >= c1) ? clip_coverage(&clip, ((float)x + 0.5f) / f->scale, pty, k.aa) : 1.0f;
            Ink s;
            if (cov <= 0.0005f || !shade_quad(&k, x, y, cov, &s)) continue;
            if (q->kind == 1u) s.r = s.g = s.b = 0.0f;
            uint32_t d = over_ink(q->kind == 1u ? (Ink){ 0.0f, 0.0f, 0.0f, s.a } : s, row[x]);
            // A hole takes the alpha away too.
            if (q->kind == 1u) d = (d & 0x00FFFFFFu) | byte_of((float)(row[x] >> 24) / 255.0f * (1.0f - s.a)) << 24;
            row[x] = d;
        }
    }
}

// What an instance's flags let through: the box of the clip they name, or its own.
static inline UiRect flags_bounds(const UiFrame *f, const UiRect *clips, uint32_t flags, const blood_f32x4 *own) {
    if ((flags & UI_FLAG_CLIP_INDEX) == 0u) return clip_own(own, f->scale).px;
    return flags >> 16u < f->clip_count ? clips[flags >> 16u] : NOWHERE;
}

static UiRect quad_bounds(const UiFrame *f, const UiRect *clips, const QuadInst *q) {
    float sh[4] = { 0 };
    if (raw4(&q->shadow) != 0u) half4(&q->shadow, sh);
    float pad = q->kind == 0u && sh[0] > 0.01f && sh[3] > 0.001f ? sh[0] * 2.4f + fabsf(sh[1]) + 2.0f : 1.5f;
    Box b = on_pixels(&q->rect, f->scale);
    UiRect r = box_pixels(b.x - pad, b.y - pad, b.x + b.w + pad, b.y + b.h + pad, f->scale);
    // A sharp box ends at its edge.
    if (q->kind == 0u && pad == 1.5f && raw4(&q->radii) == 0u) r = box_pixels(b.x, b.y, b.x + b.w, b.y + b.h, f->scale);
    return ui_rect_and(r, flags_bounds(f, clips, q->flags, &q->clip));
}

// --- Glyphs --------------------------------------------------------------------------------------

typedef struct {
    V2      size, bitmap;
    float   px0, py0, fx, fy, stretch;
    int32_t first_x, first_y;
    bool    color;
} Glyph;

static Glyph glyph_of(const GlyphInst *g) {
    Glyph k = { .size = half2(&g->size), .color = (g->clip_ix >> 30u) == 3u };
    V2 uv = half2(&g->uv_pos), uvs = half2(&g->uv_size);
    float dim = k.color ? (float)UI_COLOR_ATLAS_DIM : (float)UI_ATLAS_DIM;
    k.px0 = flr(g->pos[0]);
    k.py0 = flr(g->pos[1]);
    k.fx = g->pos[0] - k.px0;
    k.fy = g->pos[1] - k.py0;
    k.bitmap = (V2){ rnd(uvs.x * dim), rnd(uvs.y * dim) };
    k.stretch = k.size.x / maxf(k.bitmap.x, 1.0f);
    k.first_x = to_i32(rnd(uv.x * dim));
    k.first_y = to_i32(rnd(uv.y * dim));
    return k;
}

static UiRect glyph_bounds(const UiFrame *f, const UiRect *clips, const GlyphInst *g) {
    V2 size = half2(&g->size);
    uint16_t uv_w;
    memcpy(&uv_w, &g->uv_size, 2u);
    float bitmap = maxf(rnd(half_f(uv_w) * ((g->clip_ix >> 30u) == 3u ? (float)UI_COLOR_ATLAS_DIM : (float)UI_ATLAS_DIM)), 1.0f);
    UiRect r;
    if (size.x > 1.001f * bitmap) {
        float spill = 0.5f * size.x / bitmap + 1.0f;
        r = box_pixels(g->pos[0] - spill, g->pos[1], g->pos[0] + size.x + spill, g->pos[1] + size.y, 1.0f);
    } else {
        float px = g->pos[0], py = g->pos[1];
        int32_t x = to_i32(flr(px)), y = to_i32(flr(py));
        r = (UiRect){ x, y, x + (int32_t)size.x + (px > (float)x), y + (int32_t)size.y + (py > (float)y) };
    }
    uint32_t slot = g->clip_ix & 0xFFFFu;
    return slot < f->clip_count ? ui_rect_and(r, clips[slot]) : r;
}

static inline uint32_t coverage_at(const UiFrame *f, const Glyph *k, int32_t x, int32_t y) {
    if (x < 0 || y < 0 || x >= to_i32(k->bitmap.x) || y >= to_i32(k->bitmap.y)) return 0u;
    x += k->first_x;
    y += k->first_y;
    if (x < 0 || y < 0 || x >= (int32_t)UI_ATLAS_DIM || y >= (int32_t)UI_ATLAS_DIM) return 0u;
    return f->atlas[(size_t)y * UI_ATLAS_DIM + (size_t)x];
}

// The texel of a colour glyph, straight alpha.
static inline Ink color_at(const UiFrame *f, const Glyph *k, int32_t x, int32_t y) {
    if (x < 0 || y < 0 || x >= to_i32(k->bitmap.x) || y >= to_i32(k->bitmap.y) || !f->color_atlas) return (Ink){ 0 };
    x += k->first_x;
    y += k->first_y;
    if (x < 0 || y < 0 || x >= (int32_t)UI_COLOR_ATLAS_DIM || y >= (int32_t)UI_COLOR_ATLAS_DIM) return (Ink){ 0 };
    const uint8_t *p = f->color_atlas + ((size_t)y * UI_COLOR_ATLAS_DIM + (size_t)x) * 4u;
    return (Ink){ (float)p[0] / 255.0f, (float)p[1] / 255.0f, (float)p[2] / 255.0f, (float)p[3] / 255.0f };
}

// Rune's text gamma on Linux: coverage to a power that falls from 1.02 for black text to 0.83 for
// white. Which of the steps between them a colour takes.
static uint32_t text_exponent(Ink c) {
    float luma = unit01((c.r * 0.2126f + c.g * 0.7152f + c.b * 0.0722f) / maxf(c.a, 1e-6f));
    return (uint32_t)rnd(luma * (float)(EXPONENTS - 1u));
}
static inline float exponent_of(uint32_t step) { return 1.02f - (float)step * EXPONENT_STEP; }
static inline float gamma_at(UiCpu *c, uint32_t step, uint32_t cov) {
    float *g = &c->gamma[step][cov];
    if (*g == 0.0f && cov) *g = powf((float)cov / 255.0f, exponent_of(step));
    return *g;
}

static Ink glyph_texel(UiCpu *c, const Glyph *k, Ink color, uint32_t exponent, int32_t x, int32_t y) {
    const UiFrame *f = &c->f;
    if (k->color) {
        Ink t = color_at(f, k, x, y);
        return scaled((Ink){ t.r * t.a, t.g * t.a, t.b * t.a, t.a }, color.a);
    }
    uint32_t cov = coverage_at(f, k, x, y);
    return cov ? scaled(color, gamma_at(c, exponent, cov)) : (Ink){ 0 };
}

static void draw_glyph(UiCpu *c, const GlyphInst *g, UiRect r) {
    const UiFrame *f = &c->f;
    Glyph k = glyph_of(g);
    Ink color = ink(c, &g->color);
    if (color.a <= 0.0f) return;
    uint32_t slot = g->clip_ix & 0xFFFFu, feather = (g->clip_ix >> 16u) & 0x3FFFu;
    Clip clip = { .px = EVERYWHERE };
    if (slot < f->clip_count) clip = clip_at(f, slot); else feather = 0u;
    bool plain = k.stretch <= 1.001f && k.fx == 0.0f && k.fy == 0.0f && !k.color && !clip.round && feather == 0u;
    uint64_t raw = raw4(&g->color);
    uint32_t t = (uint32_t)((raw * 0x9E3779B97F4A7C15uLL) >> 58);
    if (!c->tables[t].set || c->tables[t].raw != raw) {
        c->tables[t].set = true;
        c->tables[t].raw = raw;
        c->tables[t].exponent = text_exponent(color);
        memset(c->tables[t].at, 0, sizeof(c->tables[t].at));
    }
    uint32_t exponent = c->tables[t].exponent;
    if (plain) {
        // Text at rest: a texel a pixel.
        uint32_t *at = c->tables[t].at;
        int32_t dx = k.first_x - to_i32(k.px0), dy = k.first_y - to_i32(k.py0);
        r = ui_rect_and(r, (UiRect){ -dx, -dy, (int32_t)UI_ATLAS_DIM - dx, (int32_t)UI_ATLAS_DIM - dy });
        for (int32_t y = r.y0; y < r.y1; y++) {
            uint32_t *row = c->px + (size_t)y * c->stride;
            const uint8_t *cov = f->atlas + (ptrdiff_t)(y + dy) * (ptrdiff_t)UI_ATLAS_DIM + dx;
            for (int32_t x = r.x0; x < r.x1; x++) {
                uint32_t v = cov[x];
                if (v == 0u) continue;
                uint32_t s = at[v];
                if (s == 0u) s = at[v] = bytes_of(scaled(color, gamma_at(c, exponent, v)));
                row[x] = s >> 24 == 255u ? s : over_bytes(s, row[x]);
            }
        }
        return;
    }
    float aa = 0.5f / maxf(f->scale, 1.0f);
    for (int32_t y = r.y0; y < r.y1; y++) {
        uint32_t *row = c->px + (size_t)y * c->stride;
        float pty = ((float)y + 0.5f) / f->scale, fade = 1.0f;
        if (feather != 0u) {
            const ClipRect *cr = &f->clips[slot];
            fade = unit01(minf(pty - cr->rect[1], cr->rect[1] + cr->rect[3] - pty) * (64.0f / (float)feather));
        }
        for (int32_t x = r.x0; x < r.x1; x++) {
            float cov = clip.round ? clip_coverage(&clip, ((float)x + 0.5f) / f->scale, pty, aa) : 1.0f;
            if (cov <= 0.0005f) continue;
            cov *= fade;
            if (k.stretch > 1.001f) {
                float at = ((float)x + 0.5f - g->pos[0]) / k.stretch - 0.5f, l = flr(at);
                int32_t ty = to_i32(flr((float)y + 0.5f - g->pos[1]));
                Ink a = glyph_texel(c, &k, color, exponent, to_i32(l), ty), b = glyph_texel(c, &k, color, exponent, to_i32(l) + 1, ty);
                float m = at - l;
                Ink s = scaled((Ink){ mixf(a.r, b.r, m), mixf(a.g, b.g, m), mixf(a.b, b.b, m), mixf(a.a, b.a, m) }, cov);
                if (s.a > 0.0005f) row[x] = over_ink(s, row[x]);
                continue;
            }
            int32_t tx = x - to_i32(k.px0), ty = y - to_i32(k.py0);
            if (k.color) {
                Ink s = color_at(f, &k, tx, ty);
                float a = s.a * color.a * cov;
                if (a > 0.002f) row[x] = over_ink((Ink){ s.r * a, s.g * a, s.b * a, a }, row[x]);
                continue;
            }
            float v = (float)coverage_at(f, &k, tx, ty);
            if (k.fx > 0.0f || k.fy > 0.0f) {
                float up = mixf((float)coverage_at(f, &k, tx, ty - 1), (float)coverage_at(f, &k, tx - 1, ty - 1), k.fx);
                v = mixf(mixf(v, (float)coverage_at(f, &k, tx - 1, ty), k.fx), up, k.fy);
            }
            v /= 255.0f;
            if (v > 0.002f) row[x] = over_bytes(bytes_of(scaled(color, powf(v, exponent_of(exponent)) * cov)), row[x]);
        }
    }
}

// --- Images --------------------------------------------------------------------------------------

static UiRect image_bounds(const UiFrame *f, const UiRect *clips, const ImageInst *m) {
    UiRect r = box_pixels(m->rect[0], m->rect[1], m->rect[0] + m->rect[2], m->rect[1] + m->rect[3], f->scale);
    return ui_rect_and(r, flags_bounds(f, clips, m->flags, &m->clip));
}

static inline Ink image_texel(const UiPixels *p, int32_t x, int32_t y) {
    x = x < 0 ? 0 : x >= (int32_t)p->w ? (int32_t)p->w - 1 : x;
    y = y < 0 ? 0 : y >= (int32_t)p->h ? (int32_t)p->h - 1 : y;
    const uint8_t *t = p->rgba + ((size_t)y * p->w + (size_t)x) * 4u;
    float a = (float)t[3] / 255.0f, k = a / 255.0f;
    return (Ink){ (float)t[0] * k, (float)t[1] * k, (float)t[2] * k, a };
}

static void draw_image(UiCpu *c, const ImageInst *m, UiRect r) {
    const UiFrame *f = &c->f;
    uint32_t slot = ui_image_index(m->image);
    if (slot >= f->pixel_count || !f->pixels[slot].rgba) return;
    const UiPixels *p = &f->pixels[slot];
    Clip clip = clip_flags(f, m->flags, &m->clip);
    Ink tint = ink(c, &m->tint);
    float aa = 0.5f / maxf(f->scale, 1.0f);
    for (int32_t y = r.y0; y < r.y1; y++) {
        uint32_t *row = c->px + (size_t)y * c->stride;
        float pty = ((float)y + 0.5f) / f->scale;
        float v = mixf(m->uv[1], m->uv[3], (pty - m->rect[1]) / m->rect[3]) * (float)p->h - 0.5f, fv = v - flr(v);
        int32_t ty = to_i32(flr(v));
        for (int32_t x = r.x0; x < r.x1; x++) {
            float ptx = ((float)x + 0.5f) / f->scale, cov = clip.round ? clip_coverage(&clip, ptx, pty, aa) : 1.0f;
            if (cov <= 0.0005f) continue;
            float u = mixf(m->uv[0], m->uv[2], (ptx - m->rect[0]) / m->rect[2]) * (float)p->w - 0.5f, fu = u - flr(u);
            int32_t tx = to_i32(flr(u));
            Ink a = image_texel(p, tx, ty), b = image_texel(p, tx + 1, ty), d = image_texel(p, tx, ty + 1), e = image_texel(p, tx + 1, ty + 1);
            Ink s = {
                mixf(mixf(a.r, b.r, fu), mixf(d.r, e.r, fu), fv) * tint.r * cov, mixf(mixf(a.g, b.g, fu), mixf(d.g, e.g, fu), fv) * tint.g * cov,
                mixf(mixf(a.b, b.b, fu), mixf(d.b, e.b, fu), fv) * tint.b * cov, mixf(mixf(a.a, b.a, fu), mixf(d.a, e.a, fu), fv) * tint.a * cov,
            };
            if (s.a > 0.0005f) row[x] = over_ink(s, row[x]);
        }
    }
}

#include "termy_cpu_shapes.c"

// --- Frames --------------------------------------------------------------------------------------

UiRect ui_clip_bounds(const UiFrame *f, uint32_t slot) { return clip_at(f, slot).px; }

UiRect ui_bounds(const UiFrame *f, const UiRect *clips, uint32_t kind, uint32_t i) {
    switch (kind) {
        case UI_DRAW_QUADS:   return quad_bounds(f, clips, &f->quads[i]);
        case UI_DRAW_TRIS:    return tri_bounds(f, clips, &f->tris[i]);
        case UI_DRAW_IMAGES:  return image_bounds(f, clips, &f->images[i]);
        case UI_DRAW_STROKES: return stroke_bounds(f, clips, &f->strokes[i]);
        default:              return glyph_bounds(f, clips, &f->glyphs[i]);
    }
}

void ui_cpu_paint(UiCpu *c, const UiFrame *f, uint32_t *px, uint32_t stride, const UiRect *rects, uint32_t count) {
    c->f = *f;
    c->px = px;
    c->stride = stride;
    // The backing the window keeps behind its content, as the GPU clears to: sRGB 22, 22, 24.
    uint32_t backing = f->transparent ? 0u : 0xFF161618u;
    UiRect window = { 0, 0, (int32_t)f->px_w, (int32_t)f->px_h }, all = NOWHERE;
    for (uint32_t i = 0u; i < count; i++) {
        UiRect r = ui_rect_and(rects[i], window);
        all = i == 0u ? r : ui_rect_or(all, r);
        for (int32_t y = r.y0; y < r.y1; y++) for (int32_t x = r.x0; x < r.x1; x++) px[(size_t)y * stride + (size_t)x] = backing;
    }
    const UiRect *at = f->bounds;
    for (uint32_t k = 0u; k < f->draw_count; k++) {
        const UiDraw *w = &f->draws[k];
        for (uint32_t i = w->first; i < w->first + w->count; i++) {
            UiRect b = ui_rect_and(*at++, all);
            if (ui_rect_empty(b)) continue;
            for (uint32_t j = 0u; j < count; j++) {
                UiRect r = ui_rect_and(b, rects[j]);
                if (ui_rect_empty(r)) continue;
                switch (w->kind) {
                    case UI_DRAW_QUADS:   draw_quad(c, &f->quads[i], r); break;
                    case UI_DRAW_TRIS:    draw_tri(c, &f->tris[i], r); break;
                    case UI_DRAW_IMAGES:  draw_image(c, &f->images[i], r); break;
                    case UI_DRAW_STROKES: draw_stroke(c, &f->strokes[i], r); break;
                    default:              draw_glyph(c, &f->glyphs[i], r); break;
                }
            }
        }
    }
}
