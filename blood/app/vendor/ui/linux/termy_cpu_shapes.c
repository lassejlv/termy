// Termy: strokes and triangles of the CPU renderer, included by termy_cpu.c. As stroke_fs and tri_fs
// in shaders.wgsl.inc.

static inline V2 v2(float x, float y) { return (V2){ x, y }; }
static inline V2 sub2(V2 a, V2 b) { return v2(a.x - b.x, a.y - b.y); }
static inline float dot2(V2 a, V2 b) { return a.x * b.x + a.y * b.y; }

static V2 bezier_at(V2 p0, V2 p1, V2 p2, float t) {
    float m = 1.0f - t, a = m * m, b = 2.0f * m * t, c = t * t;
    return v2(a * p0.x + b * p1.x + c * p2.x, a * p0.y + b * p1.y + c * p2.y);
}

static float bezier_t(V2 p, V2 p0, V2 p1, V2 p2) {
    float t = 0.5f;
    for (int i = 0; i < 5; i++) {
        float m = 1.0f - t;
        V2 db = v2(2.0f * m * (p1.x - p0.x) + 2.0f * t * (p2.x - p1.x), 2.0f * m * (p1.y - p0.y) + 2.0f * t * (p2.y - p1.y));
        t = unit01(t - dot2(sub2(bezier_at(p0, p1, p2, t), p), db) / (dot2(db, db) + 1e-5f));
    }
    return t;
}

static float bezier_speed_int(float x, float d2, float eps) {
    float r = sqrtf(x * x + d2), lt = 0.0f;
    if (d2 > eps) lt = d2 * (x > 0.0f ? 1.0f : x < 0.0f ? -1.0f : 0.0f) * logf(maxf((fabsf(x) + r) / sqrtf(d2), 1.0f));
    return 0.5f * (x * r + lt);
}

static float bezier_arc_len(V2 a, V2 b, float t) {
    float c2 = dot2(a, a), a2 = dot2(b, b);
    if (a2 <= 1e-4f * c2) return t * len2(a.x + 0.5f * t * b.x, a.y + 0.5f * t * b.y);
    float sa = sqrtf(a2), u0 = dot2(a, b) / sa, u1 = u0 + sa * t;
    float d2 = maxf(c2 - u0 * u0, 0.0f), eps = 1e-10f * maxf(c2, a2);
    return maxf((bezier_speed_int(u1, d2, eps) - bezier_speed_int(u0, d2, eps)) / sa, 0.0f);
}

static float bezier_t_for_s(V2 a, V2 b, float total, float s) {
    if (s <= 0.0f || s >= 1.0f || total <= 1e-6f) return s;
    float goal = s * total, lo = 0.0f, hi = 1.0f, t = s;
    for (int i = 0; i < 6; i++) {
        float err = bezier_arc_len(a, b, t) - goal;
        if (fabsf(err) <= 1e-5f * total) return t;
        if (err < 0.0f) lo = t; else hi = t;
        float speed = len2(a.x + t * b.x, a.y + t * b.y), mid = 0.5f * (lo + hi), next = speed > 1e-5f ? t - err / speed : mid;
        t = next > lo && next < hi ? next : mid;
    }
    return t;
}

typedef struct {
    const StrokeInst *s;
    Ink   ink;
    V2    p0, p1, p2, ba, bb;
    float aa, scale, hw, weight, len, s0, s1, feather, period, a0, sweep, total;
    bool  arc, dashed, by_length;
} Stroke;

static Stroke stroke_of(UiCpu *c, const StrokeInst *s, float scale) {
    float arc[4];
    half4(&s->arc, arc);
    Stroke k = {
        .s = s, .ink = ink(c, &s->ink), .scale = scale, .aa = 1.0f / maxf(scale, 1.0f),
        .p0 = v2(s->ctrl[0], s->ctrl[1]), .p1 = v2(s->ctrl[2], s->ctrl[3]), .p2 = v2(s->end_w[0], s->end_w[1]),
        .len = s->end_w[3], .s0 = arc[0], .s1 = arc[1], .feather = arc[2], .period = arc[3],
        .a0 = s->ctrl[2], .sweep = s->ctrl[3] - s->ctrl[2], .arc = s->meta[3] == 2u,
    };
    k.hw = maxf(s->end_w[2], 0.5f * k.aa);
    k.weight = minf(2.0f * s->end_w[2] / k.aa, 1.0f);
    k.dashed = (s->meta[2] & 16u) != 0u && k.period > 0.01f;
    if (!k.arc && (k.s0 > 0.0f || k.s1 < 1.0f || k.feather > 0.01f || k.dashed)) {
        k.ba = sub2(k.p1, k.p0);
        k.bb = v2(k.p0.x - 2.0f * k.p1.x + k.p2.x, k.p0.y - 2.0f * k.p1.y + k.p2.y);
        if (dot2(k.bb, k.bb) > 1e-4f * dot2(k.ba, k.ba)) {
            k.total = bezier_arc_len(k.ba, k.bb, 1.0f);
            k.by_length = k.total > 1e-6f;
        }
    }
    return k;
}

static bool shade_stroke(const Stroke *k, int32_t x, int32_t y, float clip, Ink *out) {
    V2 p = v2(((float)x + 0.5f) / k->scale, ((float)y + 0.5f) / k->scale);
    float d, t, s0 = k->s0, s1 = k->s1, r = k->s->end_w[0];
    if (k->arc) {
        V2 v = sub2(p, k->p0);
        d = fabsf(len2(v.x, v.y) - r);
        float rel = fmodf((dot2(v, v) >= 1e-12f ? atan2f(v.y, v.x) : k->a0) - k->a0, 6.2831853f);
        if (k->sweep >= 0.0f) { if (rel < 0.0f) rel += 6.2831853f; }
        else if (rel > 0.0f) rel -= 6.2831853f;
        t = k->sweep == 0.0f ? 0.0f : rel / k->sweep;
    } else {
        t = bezier_t(p, k->p0, k->p1, k->p2);
        V2 at = bezier_at(k->p0, k->p1, k->p2, t);
        d = len2(p.x - at.x, p.y - at.y);
    }
    float t_raw = t;
    if (k->by_length) t = t_raw <= 0.0f ? 0.0f : t_raw >= 1.0f ? 1.0f : unit01(bezier_arc_len(k->ba, k->bb, t_raw) / k->total);
    if ((k->s->meta[2] & 1u) != 0u) {
        V2 e0, e1;
        if (k->arc) {
            float b0 = k->a0 + k->sweep * s0, b1 = k->a0 + k->sweep * s1;
            e0 = v2(k->p0.x + r * cosf(b0), k->p0.y + r * sinf(b0));
            e1 = v2(k->p0.x + r * cosf(b1), k->p0.y + r * sinf(b1));
        } else {
            e0 = bezier_at(k->p0, k->p1, k->p2, k->by_length ? bezier_t_for_s(k->ba, k->bb, k->total, s0) : s0);
            e1 = bezier_at(k->p0, k->p1, k->p2, k->by_length ? bezier_t_for_s(k->ba, k->bb, k->total, s1) : s1);
        }
        float d0 = len2(p.x - e0.x, p.y - e0.y), d1 = len2(p.x - e1.x, p.y - e1.y), cap = minf(d0, d1);
        if (t < s0 || t > s1) {
            if (cap > k->hw + k->aa) return false;
            d = cap;
            t = d0 <= d1 ? s0 : s1;
        } else d = minf(d, cap);
    } else {
        if (t < s0 || t > s1) return false;
        if (!k->arc) {
            V2 whole = sub2(k->p2, k->p0);
            if (s0 <= 0.0f && t_raw <= 0.0f) {
                V2 g = sub2(k->p1, k->p0);
                if (dot2(g, g) < 1e-8f) g = whole;
                if (dot2(sub2(p, k->p0), g) < 0.0f) return false;
            }
            if (s1 >= 1.0f && t_raw >= 1.0f) {
                V2 g = sub2(k->p2, k->p1);
                if (dot2(g, g) < 1e-8f) g = whole;
                if (dot2(sub2(p, k->p2), g) > 0.0f) return false;
            }
        }
    }
    float cov = unit01((k->hw + 0.5f * k->aa - d) / k->aa) * k->weight * clip;
    if (cov <= 0.002f) return false;
    float fade = 1.0f;
    if (k->feather > 0.01f) {
        fade = unit01((t - s0) * maxf(k->len * k->scale, 1e-3f) / k->feather);
        fade *= fade;
    }
    if (k->dashed) {
        float at = t * k->len / k->period;
        if (at - flr(at) > (float)k->s->meta[1] / 255.0f) return false;
    }
    *out = scaled(k->ink, cov * fade);
    if (out->a <= 0.0005f) return false;
    if (k->feather > 0.01f) *out = dithered(x, y, *out);
    return true;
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

static void draw_stroke(UiCpu *c, const StrokeInst *s, UiRect r) {
    const UiFrame *f = &c->f;
    Stroke k = stroke_of(c, s, f->scale);
    Clip clip = { .px = EVERYWHERE };
    if (s->meta[0] < f->clip_count) clip = clip_at(f, s->meta[0]);
    for (int32_t y = r.y0; y < r.y1; y++) {
        uint32_t *row = c->px + (size_t)y * c->stride;
        float pty = ((float)y + 0.5f) / f->scale;
        for (int32_t x = r.x0; x < r.x1; x++) {
            float cov = clip.round ? clip_coverage(&clip, ((float)x + 0.5f) / f->scale, pty, 0.5f / maxf(f->scale, 1.0f)) : 1.0f;
            Ink o;
            if (cov > 0.0005f && shade_stroke(&k, x, y, cov, &o)) row[x] = over_ink(o, row[x]);
        }
    }
}

static bool tri_owns(V2 p, V2 a, V2 b, V2 c) {
    bool swap = a.x > b.x || (a.x == b.x && a.y > b.y);
    V2 lo = swap ? b : a, e = sub2(swap ? a : b, lo);
    float side = e.x * (c.y - lo.y) - e.y * (c.x - lo.x), v = e.x * (p.y - lo.y) - e.y * (p.x - lo.x);
    return side > 0.0f ? v >= 0.0f : v < 0.0f;
}
static float tri_edge_cov(V2 p, V2 a, V2 b, V2 c, bool sharp) {
    if (sharp) return tri_owns(p, a, b, c) ? 1.0f : 0.0f;
    V2 e = sub2(b, a), at = sub2(p, a);
    float l = maxf(len2(e.x, e.y), 1e-6f);
    V2 n = v2(-e.y / l, e.x / l);
    float d = dot2(at, n) * (dot2(sub2(c, a), n) >= 0.0f ? 1.0f : -1.0f), t = dot2(at, e) / maxf(dot2(e, e), 1e-6f);
    if (t < 0.0f || t > 1.0f) return d >= 0.0f ? 1.0f : 0.0f;
    return unit01(d + 0.5f);
}

static UiRect tri_bounds(const UiFrame *f, const UiRect *clips, const TriInst *t) {
    float x0 = minf(t->a[0], minf(t->b[0], t->c[0])) - 1.5f, y0 = minf(t->a[1], minf(t->b[1], t->c[1])) - 1.5f;
    float x1 = maxf(t->a[0], maxf(t->b[0], t->c[0])) + 1.5f, y1 = maxf(t->a[1], maxf(t->b[1], t->c[1])) + 1.5f;
    UiRect r = box_pixels(x0, y0, x1, y1, f->scale);
    uint32_t slot = t->meta[0] & 0xFFFFu;
    return t->meta[0] != UI_NO_CLIP && slot < f->clip_count ? ui_rect_and(r, clips[slot]) : r;
}

static void draw_tri(UiCpu *cpu, const TriInst *t, UiRect r) {
    const UiFrame *f = &cpu->f;
    float s = f->scale;
    V2 a = v2(t->a[0] * s, t->a[1] * s), b = v2(t->b[0] * s, t->b[1] * s), c = v2(t->c[0] * s, t->c[1] * s);
    float area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
    if (fabsf(area) < 1e-5f) return;
    Ink ia = ink(cpu, &t->ink_a), ib = ink(cpu, &t->ink_b), ic = ink(cpu, &t->ink_c);
    Clip clip = { .px = EVERYWHERE };
    uint32_t slot = t->meta[0] & 0xFFFFu, flags = t->meta[1];
    if (t->meta[0] != UI_NO_CLIP && slot < f->clip_count) clip = clip_at(f, slot);
    for (int32_t y = r.y0; y < r.y1; y++) {
        uint32_t *row = cpu->px + (size_t)y * cpu->stride;
        for (int32_t x = r.x0; x < r.x1; x++) {
            V2 p = v2((float)x + 0.5f, (float)y + 0.5f);
            float cov = clip.round ? clip_coverage(&clip, p.x / s, p.y / s, 0.5f / maxf(s, 1.0f)) : 1.0f;
            if (cov <= 0.0005f) continue;
            cov *= tri_edge_cov(p, a, b, c, (flags & 8u) != 0u) * tri_edge_cov(p, b, c, a, (flags & 16u) != 0u) * tri_edge_cov(p, c, a, b, (flags & 32u) != 0u);
            if (cov <= 0.0005f) continue;
            float wa = ((c.x - b.x) * (p.y - b.y) - (c.y - b.y) * (p.x - b.x)) / area;
            float wc = ((b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x)) / area;
            float wb = maxf(1.0f - wa - wc, 0.0f);
            wa = maxf(wa, 0.0f);
            wc = maxf(wc, 0.0f);
            float k = cov / maxf(wa + wb + wc, 1e-6f);
            wa *= k; wb *= k; wc *= k;
            Ink o = { ia.r * wa + ib.r * wb + ic.r * wc, ia.g * wa + ib.g * wb + ic.g * wc, ia.b * wa + ib.b * wb + ic.b * wc, ia.a * wa + ib.a * wb + ic.a * wc };
            row[x] = over_ink(o, row[x]);
        }
    }
}
