// Termy: the blocks a window keeps from frame to frame (gpu/block.blood): the rows of its terminals.
// A block is shaped once, at its own origin, and drawn wherever a frame puts it. Its share of what
// changed is one hash a tile column, so a block that lies where it lay costs a few additions.
#define _POSIX_C_SOURCE 200809L
#include "termy_render.h"
#include <math.h>
#include <stdlib.h>
#include <string.h>

enum { ENDS = 4, UI_STROKE_ARC = 2 };  // quads, tris, strokes, glyphs

typedef struct {
    BlockInst at;
    // The content, in the block's own points, in one allocation behind 'quads'.
    QuadInst   *quads;
    TriInst    *tris;
    StrokeInst *strokes;
    TextRun    *runs;
    uint8_t    *text;
    // Where each of its bands ends, per kind: ends[band * ENDS + kind].
    uint32_t   *ends;
    // Shaped for 'scale' and 'epoch' with its corner at 'ax', 'ay' points: 0 when it lies on a whole
    // pixel, 'x' and 'y', and otherwise where it lies, since between pixels every place rounds its own
    // way. Glyphs are in pixels and clips in points from there.
    GlyphInst  *glyphs;
    ClipRect   *clips;
    uint32_t    clip_n;
    bool        shaped;
    float       scale, ax, ay;
    uint64_t    epoch;
    // The whole pixel it lies on now, the rows it reaches from there, and a hash for each tile
    // column from 'col' on, for that 'hash_x'.
    int32_t     x, y, y0, y1, hash_x;
    uint32_t    col, cols;
    uint64_t   *hash;
    // The slot its clips got in the frame in hand, UI_NO_CLIP before it got one.
    uint32_t    clip_at;
    bool        touched;
} Block;

struct UiBlocks {
    Block     *list, *old;
    uint32_t   n, old_n, cap;
    // Room to shape a block in.
    GlyphInst *glyphs;
    ClipRect  *clips;
    uint32_t   glyph_cap, clip_cap;
};

static void drop(Block *b) {
    free(b->quads);
    free(b->glyphs);
    free(b->hash);
    *b = (Block){ 0 };
}

static size_t up(size_t n) { return (n + 15u) & ~(size_t)15u; }

// Copies content into one allocation.
static bool hold(Block *b, const BlockInst *at, const QuadInst *quads, const TriInst *tris, const StrokeInst *strokes, const TextRun *runs, const uint8_t *text) {
    size_t q = up(at->quad_n * sizeof(QuadInst)), t = up(at->tri_n * sizeof(TriInst)), s = up(at->stroke_n * sizeof(StrokeInst));
    size_t r = up(at->run_n * sizeof(TextRun)), e = up((size_t)at->bands * ENDS * sizeof(uint32_t));
    uint8_t *m = aligned_alloc(16u, q + t + s + r + e + up((size_t)at->text_n + 1u));
    if (!m) return false;
    *b = (Block){ .at = *at, .quads = (QuadInst *)(void *)m, .tris = (TriInst *)(void *)(m + q), .strokes = (StrokeInst *)(void *)(m + q + t),
        .runs = (TextRun *)(void *)(m + q + t + s), .ends = (uint32_t *)(void *)(m + q + t + s + r), .text = m + q + t + s + r + e };
    if (at->quad_n) memcpy(b->quads, quads, at->quad_n * sizeof(QuadInst));
    if (at->tri_n) memcpy(b->tris, tris, at->tri_n * sizeof(TriInst));
    if (at->stroke_n) memcpy(b->strokes, strokes, at->stroke_n * sizeof(StrokeInst));
    if (at->run_n) memcpy(b->runs, runs, at->run_n * sizeof(TextRun));
    if (at->text_n) memcpy(b->text, text, at->text_n);
    uint32_t qi = 0u, ti = 0u, si = 0u;
    for (uint32_t band = 0u; band < at->bands; band++) {
        uint32_t *end = b->ends + band * ENDS;
        end[0] = qi = ui_quad_band_end(b->quads, qi, at->quad_n, band);
        end[1] = ti = ui_tri_band_end(b->tris, ti, at->tri_n, band);
        end[2] = si = ui_stroke_band_end(b->strokes, si, at->stroke_n, band);
        end[3] = 0u;
    }
    return true;
}

static bool within(uint32_t at, uint32_t n, uint64_t len) { return (uint64_t)at + n <= len; }

bool ui_blocks_take(
    UiBlocks **slot, const BlockInst *list, uint64_t count, const QuadInst *quads, uint64_t quad_n, const TriInst *tris, uint64_t tri_n,
    const StrokeInst *strokes, uint64_t stroke_n, const TextRun *runs, uint64_t run_n, const uint8_t *text, uint64_t text_n
) {
    if (!*slot) {
        if (count == 0u) return true;
        *slot = calloc(1u, sizeof(UiBlocks));
        if (!*slot) return false;
    }
    UiBlocks *b = *slot;
    if (count > UI_CLIP_CAP) return false;
    if (count > b->cap) {
        uint32_t cap = (uint32_t)count + (uint32_t)count / 2u + 16u;
        Block *grown = realloc(b->list, cap * sizeof(Block)), *other = NULL;
        if (grown) { b->list = grown; other = realloc(b->old, cap * sizeof(Block)); }
        if (!other) return false;
        b->old = other;
        b->cap = cap;
    }
    Block *had = b->list;
    b->list = b->old;
    b->old = had;
    b->old_n = b->n;
    b->n = 0u;
    // Rows that scrolled lie a constant distance from where they lay.
    uint32_t shift = 0u;
    bool all = true;
    for (uint32_t i = 0u; i < (uint32_t)count; i++) {
        const BlockInst *at = &list[i];
        Block *to = &b->list[b->n];
        uint32_t j = i + shift;
        if (j >= b->old_n || had[j].at.serial != at->serial) {
            for (j = 0u; j < b->old_n && had[j].at.serial != at->serial; j++) {}
            if (j < b->old_n) shift = j - i;
        }
        if (j < b->old_n) {
            *to = had[j];
            had[j] = (Block){ 0 };
        } else {
            // New, or the same row twice in a frame.
            BlockInst from = *at;
            const Block *twin = NULL;
            for (uint32_t k = 0u; k < b->n && !twin; k++) if (b->list[k].at.serial == at->serial) twin = &b->list[k];
            bool ok;
            if (twin) {
                from.quad_n = twin->at.quad_n; from.tri_n = twin->at.tri_n; from.stroke_n = twin->at.stroke_n;
                from.run_n = twin->at.run_n; from.text_n = twin->at.text_n; from.bands = twin->at.bands;
                ok = hold(to, &from, twin->quads, twin->tris, twin->strokes, twin->runs, twin->text);
            } else {
                ok = (at->flags & UI_BLOCK_FRESH) != 0u && at->bands > 0u && at->bands <= UI_MAX_DRAW_BAND + 1u
                    && within(at->quad_at, at->quad_n, quad_n) && within(at->tri_at, at->tri_n, tri_n) && within(at->stroke_at, at->stroke_n, stroke_n)
                    && within(at->run_at, at->run_n, run_n) && within(at->text_at, at->text_n, text_n)
                    && hold(to, at, quads + at->quad_at, tris + at->tri_at, strokes + at->stroke_at, runs + at->run_at, text + at->text_at);
            }
            if (!ok) { all = false; continue; }
        }
        // Where it lies is the frame's, how much it holds its own.
        to->at.x = at->x; to->at.y = at->y; to->at.clip = at->clip; to->at.band = at->band;
        to->at.flags = at->flags;
        b->n++;
    }
    for (uint32_t i = 0u; i < b->old_n; i++) drop(&had[i]);
    b->old_n = 0u;
    return all;
}

void ui_blocks_free(UiBlocks *b) {
    if (!b) return;
    for (uint32_t i = 0u; i < b->n; i++) drop(&b->list[i]);
    free(b->list);
    free(b->old);
    free(b->glyphs);
    free(b->clips);
    free(b);
}

static bool make_room(UiBlocks *b, uint32_t glyphs, uint32_t clips) {
    if (glyphs > b->glyph_cap) {
        free(b->glyphs);
        b->glyphs = malloc(glyphs * sizeof(GlyphInst));
        b->glyph_cap = b->glyphs ? glyphs : 0u;
    }
    if (clips > b->clip_cap) {
        free(b->clips);
        b->clips = malloc(clips * sizeof(ClipRect));
        b->clip_cap = b->clips ? clips : 0u;
    }
    return b->glyph_cap >= glyphs && b->clip_cap >= clips;
}

static bool shape(UiBlocks *all, Block *b, UiText *text, float scale, float ax, float ay) {
    free(b->glyphs);
    b->glyphs = NULL;
    b->clip_n = 0u;
    b->shaped = true;
    b->scale = scale;
    b->ax = ax;
    b->ay = ay;
    b->epoch = ui_text_epoch(text);
    b->cols = 0u;
    if (b->at.run_n == 0u) return true;
    // A character can take several glyphs.
    if (!make_room(all, b->at.text_n * 4u + 64u, b->at.run_n)) return false;
    const TextRun *runs = b->runs;
    TextRun *moved = NULL;
    if (ax != 0.0f || ay != 0.0f) {
        moved = aligned_alloc(16u, b->at.run_n * sizeof(TextRun));
        if (!moved) return false;
        for (uint32_t i = 0u; i < b->at.run_n; i++) {
            moved[i] = runs[i];
            moved[i].rect[0] += ax;
            moved[i].rect[1] += ay;
            // Where a stretch starts from.
            moved[i].clip[3] += ax;
        }
        runs = moved;
    }
    uint32_t n = 0u;
    for (uint32_t band = 0u; band < b->at.bands; band++) {
        n += ui_text_shape_band(text, runs, b->at.run_n, b->text, b->at.text_n, false, all->glyphs, n, all->glyph_cap,
            all->clips, &b->clip_n, all->clip_cap, 0u, (int32_t)band);
        b->ends[band * ENDS + 3u] = n;
    }
    free(moved);
    if (n == 0u) return true;
    size_t bytes = n * sizeof(GlyphInst);
    uint8_t *m = aligned_alloc(16u, up(bytes) + b->clip_n * sizeof(ClipRect));
    if (!m) return false;
    b->glyphs = (GlyphInst *)(void *)m;
    b->clips = (ClipRect *)(void *)(m + up(bytes));
    memcpy(b->glyphs, all->glyphs, bytes);
    memcpy(b->clips, all->clips, b->clip_n * sizeof(ClipRect));
    return true;
}

static void shift_quad(QuadInst *q, float x, float y) { q->rect[0] += x; q->rect[1] += y; }
static void shift_tri(TriInst *t, float x, float y) { t->a[0] += x; t->a[1] += y; t->b[0] += x; t->b[1] += y; t->c[0] += x; t->c[1] += y; }
static void shift_stroke(StrokeInst *s, float x, float y) {
    s->ctrl[0] += x;
    s->ctrl[1] += y;
    // An arc keeps its angles and its radius.
    if (s->meta[3] == UI_STROKE_ARC) return;
    s->ctrl[2] += x;
    s->ctrl[3] += y;
    s->end_w[0] += x;
    s->end_w[1] += y;
}

static bool whole(float px) { return fabsf(px - rintf(px)) < 1.0f / 256.0f; }
static bool on_pixel(const QuadInst *q, float scale) {
    return whole(q->rect[0] * scale) && whole(q->rect[1] * scale) && whole((q->rect[0] + q->rect[2]) * scale) && whole((q->rect[1] + q->rect[3]) * scale);
}

static int32_t column(int32_t px) { return px >= 0 ? px / UI_TILE_W : -((UI_TILE_W - 1 - px) / UI_TILE_W); }

// Hashes what the block draws, a tile column at a time, where it lies across the window.
static bool hash(Block *b) {
    uint32_t n[ENDS] = { b->at.quad_n, b->at.tri_n, b->at.stroke_n, b->glyphs ? b->ends[(b->at.bands - 1u) * ENDS + 3u] : 0u };
    static const UiDrawKind kinds[ENDS] = { UI_DRAW_QUADS, UI_DRAW_TRIS, UI_DRAW_STROKES, UI_DRAW_GLYPHS };
    uint32_t total = n[0] + n[1] + n[2] + n[3];
    b->hash_x = b->x;
    b->y0 = b->y1 = 0;
    b->cols = 0u;
    free(b->hash);
    b->hash = NULL;
    if (total == 0u) return true;
    UiRect *bounds = malloc(total * sizeof(UiRect) + b->clip_n * (sizeof(UiRect) + sizeof(uint64_t)));
    if (!bounds) return false;
    UiRect *clips = bounds + total;
    uint64_t *clip_hash = (uint64_t *)(void *)(clips + b->clip_n);
    UiFrame f = { .glyphs = b->glyphs, .clips = b->clips, .clip_count = b->clip_n, .scale = b->scale };
    for (uint32_t i = 0u; i < b->clip_n; i++) {
        clips[i] = ui_clip_bounds(&f, i);
        clip_hash[i] = ui_hash_clip(&b->clips[i]);
    }
    UiRect box = { INT32_MAX, INT32_MAX, INT32_MIN, INT32_MIN };
    for (int pass = 0; pass < 2; pass++) {
        if (pass == 1) {
            if (ui_rect_empty(box)) break;
            int32_t first = column(b->x + box.x0), last = column(b->x + box.x1 - 1);
            b->hash = calloc((size_t)(last - first + 1), sizeof(uint64_t));
            if (!b->hash) { free(bounds); return false; }
            b->col = (uint32_t)first;
            b->cols = (uint32_t)(last - first + 1);
            b->y0 = box.y0;
            b->y1 = box.y1;
        }
        UiRect *at = bounds;
        for (uint32_t k = 0u; k < ENDS; k++) {
            for (uint32_t i = 0u; i < n[k]; i++, at++) {
                QuadInst q;
                TriInst t;
                StrokeInst s;
                uint32_t ix = 0u;
                switch (k) {
                    case 0u: q = b->quads[i]; shift_quad(&q, b->ax, b->ay); f.quads = &q; break;
                    case 1u: t = b->tris[i]; shift_tri(&t, b->ax, b->ay); f.tris = &t; break;
                    case 2u: s = b->strokes[i]; shift_stroke(&s, b->ax, b->ay); f.strokes = &s; break;
                    default: ix = i; break;
                }
                if (pass == 0) {
                    *at = ui_bounds(&f, clips, kinds[k], ix);
                    // A box between pixels can round the other way where the block lies.
                    if (k == 0u && !on_pixel(&q, b->scale) && !ui_rect_empty(*at)) { at->x0--; at->y0--; at->x1++; at->y1++; }
                    if (!ui_rect_empty(*at)) box = ui_rect_or(box, *at);
                    continue;
                }
                if (ui_rect_empty(*at)) continue;
                uint64_t h = ui_hash_instance(&f, clip_hash, kinds[k], ix);
                for (int32_t c = column(b->x + at->x0); c <= column(b->x + at->x1 - 1); c++) {
                    uint64_t *to = &b->hash[c - (int32_t)b->col];
                    *to = ui_mix(*to, h);
                }
            }
        }
    }
    free(bounds);
    return true;
}

bool ui_blocks_shape(UiBlocks *b, UiText *text, float scale) {
    if (!b) return true;
    bool ok = true;
    for (uint32_t i = 0u; i < b->n; i++) {
        Block *k = &b->list[i];
        k->clip_at = UI_NO_CLIP;
        float x = k->at.x * scale, y = k->at.y * scale;
        if (!isfinite(x) || !isfinite(y) || fabsf(x) > 1e6f || fabsf(y) > 1e6f) x = y = -1e6f;
        k->x = (int32_t)lrintf(x);
        k->y = (int32_t)lrintf(y);
        float ax = 0.0f, ay = 0.0f;
        // A row lies on whole pixels but for the rounding of points.
        if (fabsf(x - (float)k->x) > 1.0f / 256.0f || fabsf(y - (float)k->y) > 1.0f / 256.0f) { ax = k->at.x; ay = k->at.y; k->x = k->y = 0; }
        bool fresh = !k->shaped || k->scale != scale || k->ax != ax || k->ay != ay || k->epoch != ui_text_epoch(text);
        if (fresh) ok &= shape(b, k, text, scale, ax, ay);
        if (fresh || k->hash_x != k->x) ok &= hash(k);
    }
    return ok;
}

uint32_t ui_blocks_bands(const UiBlocks *b, bool overlay, uint32_t mask[UI_BAND_MASK_WORDS]) {
    uint32_t most = 0u;
    for (uint32_t i = 0u; b && i < b->n; i++) {
        const BlockInst *at = &b->list[i].at;
        if (((at->flags & UI_BLOCK_OVERLAY) != 0u) != overlay) continue;
        for (uint32_t k = 0u; k < at->bands && at->band + k <= UI_MAX_DRAW_BAND; k++) {
            ui_band_mask_set(mask, at->band + k);
            most = at->band + k > most ? at->band + k : most;
        }
    }
    return most;
}

bool ui_blocks_have(const UiBlocks *b, UiDrawKind kind) {
    for (uint32_t i = 0u; b && i < b->n; i++) if ((kind == UI_DRAW_TRIS ? b->list[i].at.tri_n : b->list[i].at.stroke_n) != 0u) return true;
    return false;
}

void ui_blocks_mark(const UiBlocks *b, bool overlay, const uint64_t *clip_hash, uint32_t clip_n, uint64_t *tiles, uint32_t cols, uint32_t rows) {
    for (uint32_t i = 0u; b && i < b->n; i++) {
        const Block *k = &b->list[i];
        if (k->cols == 0u || ((k->at.flags & UI_BLOCK_OVERLAY) != 0u) != overlay) continue;
        int32_t y0 = k->y + k->y0, y1 = k->y + k->y1;
        if (y1 <= 0 || y0 >= (int32_t)(rows * UI_TILE_H)) continue;
        uint32_t r0 = y0 > 0 ? (uint32_t)y0 / UI_TILE_H : 0u, r1 = ((uint32_t)y1 - 1u) / UI_TILE_H;
        if (r1 >= rows) r1 = rows - 1u;
        int32_t first = (int32_t)k->col;
        uint32_t c0 = first < 0 ? (uint32_t)-first : 0u, c1 = k->cols;
        if (first + (int32_t)c1 > (int32_t)cols) c1 = (int32_t)cols > first ? (uint32_t)((int32_t)cols - first) : 0u;
        uint64_t place = ui_mix(k->at.clip < clip_n ? clip_hash[k->at.clip] : 1u, (uint64_t)(uint32_t)k->x << 32u | (uint32_t)k->y);
        for (uint32_t r = r0; r <= r1; r++) {
            uint64_t *row = tiles + (size_t)r * cols + first;
            for (uint32_t c = c0; c < c1; c++) if (k->hash[c]) row[c] = ui_mix(row[c], k->hash[c] + place);
        }
    }
}

void ui_blocks_touch(UiBlocks *b, const UiRect *rects, uint32_t count) {
    for (uint32_t i = 0u; b && i < b->n; i++) {
        Block *k = &b->list[i];
        int32_t x = (int32_t)k->col * UI_TILE_W;
        UiRect box = { x, k->y + k->y0, x + (int32_t)(k->cols * UI_TILE_W), k->y + k->y1 };
        k->touched = false;
        for (uint32_t j = 0u; j < count && !k->touched && k->cols != 0u; j++) k->touched = !ui_rect_empty(ui_rect_and(box, rects[j]));
    }
}

// The clip of everything the block draws, all zero when nothing clips it.
static ClipRect outer(const Block *k, const ClipRect *clips, uint32_t frame_clips) {
    return k->at.clip < frame_clips ? clips[k->at.clip] : (ClipRect){ 0 };
}

uint32_t ui_blocks_quads(const UiBlocks *b, bool overlay, uint32_t band, const ClipRect *clips, uint32_t frame_clips, QuadInst *out, uint32_t n, uint32_t cap) {
    for (uint32_t i = 0u; b && i < b->n; i++) {
        const Block *k = &b->list[i];
        if (!k->touched || ((k->at.flags & UI_BLOCK_OVERLAY) != 0u) != overlay || band < k->at.band || band - k->at.band >= k->at.bands) continue;
        const uint32_t *end = k->ends + (band - k->at.band) * ENDS;
        ClipRect clip = outer(k, clips, frame_clips);
        bool round = clip.radii[0] > 0.0f || clip.radii[1] > 0.0f || clip.radii[2] > 0.0f || clip.radii[3] > 0.0f;
        for (uint32_t j = band == k->at.band ? 0u : end[-ENDS]; j < end[0] && n < cap; j++) {
            QuadInst *q = &out[n++];
            *q = k->quads[j];
            shift_quad(q, k->at.x, k->at.y);
            q->clip = clip.rect;
            if (round) q->flags |= UI_FLAG_CLIP_INDEX | k->at.clip << 16u;
        }
    }
    return n;
}

uint32_t ui_blocks_tris(const UiBlocks *b, bool overlay, uint32_t band, uint32_t frame_clips, TriInst *out, uint32_t n, uint32_t cap) {
    for (uint32_t i = 0u; b && i < b->n; i++) {
        const Block *k = &b->list[i];
        if (!k->touched || ((k->at.flags & UI_BLOCK_OVERLAY) != 0u) != overlay || band < k->at.band || band - k->at.band >= k->at.bands) continue;
        const uint32_t *end = k->ends + (band - k->at.band) * ENDS;
        for (uint32_t j = band == k->at.band ? 0u : end[1 - ENDS]; j < end[1] && n < cap; j++) {
            out[n] = k->tris[j];
            shift_tri(&out[n], k->at.x, k->at.y);
            out[n++].meta[0] = k->at.clip < frame_clips ? k->at.clip : UI_NO_CLIP;
        }
    }
    return n;
}

uint32_t ui_blocks_strokes(const UiBlocks *b, bool overlay, uint32_t band, uint32_t frame_clips, StrokeInst *out, uint32_t n, uint32_t cap) {
    for (uint32_t i = 0u; b && i < b->n; i++) {
        const Block *k = &b->list[i];
        if (!k->touched || ((k->at.flags & UI_BLOCK_OVERLAY) != 0u) != overlay || band < k->at.band || band - k->at.band >= k->at.bands) continue;
        const uint32_t *end = k->ends + (band - k->at.band) * ENDS;
        for (uint32_t j = band == k->at.band ? 0u : end[2 - ENDS]; j < end[2] && n < cap; j++) {
            out[n] = k->strokes[j];
            shift_stroke(&out[n], k->at.x, k->at.y);
            out[n++].meta[0] = k->at.clip < frame_clips ? k->at.clip : UI_NO_CLIP;
        }
    }
    return n;
}

uint32_t ui_blocks_glyphs(UiBlocks *b, bool overlay, uint32_t band, ClipRect *clips, uint32_t frame_clips, uint32_t *clip_n, uint32_t clip_cap, GlyphInst *out, uint32_t n, uint32_t cap) {
    for (uint32_t i = 0u; b && i < b->n; i++) {
        Block *k = &b->list[i];
        if (!k->glyphs || !k->touched || ((k->at.flags & UI_BLOCK_OVERLAY) != 0u) != overlay || band < k->at.band || band - k->at.band >= k->at.bands) continue;
        const uint32_t *end = k->ends + (band - k->at.band) * ENDS;
        uint32_t from = band == k->at.band ? 0u : end[3 - ENDS], count = end[3] - from;
        if (count == 0u) continue;
        if (count > cap - n) count = cap - n;
        if (k->clip_at == UI_NO_CLIP) {
            // A run without a slot for its clip is not drawn.
            if (k->clip_n > clip_cap - *clip_n) continue;
            ClipRect clip = outer(k, clips, frame_clips);
            k->clip_at = *clip_n;
            for (uint32_t j = 0u; j < k->clip_n; j++) {
                const ClipRect *c = &k->clips[j];
                float x = k->ax != 0.0f || k->ay != 0.0f ? c->rect[0] : c->rect[0] + k->at.x;
                float y = k->ax != 0.0f || k->ay != 0.0f ? c->rect[1] : c->rect[1] + k->at.y;
                ClipRect cut = ui_clip_intersect_aabb(clip, x, y, c->rect[2], c->rect[3]);
                // Half a point or less of a run is none (ui_text_shape_band).
                if (!(cut.rect[2] > 0.5f && cut.rect[3] > 0.5f)) cut = (ClipRect){ .rect = { -1.0f, -1.0f, 0.0f, 0.0f } };
                clips[(*clip_n)++] = cut;
            }
        }
        float x = (float)k->x, y = (float)k->y;
        for (uint32_t j = 0u; j < count; j++) {
            GlyphInst g = k->glyphs[from + j];
            g.pos[0] += x;
            g.pos[1] += y;
            // The slot is in the low half, and a frame has no more clips than fit there.
            g.clip_ix += k->clip_at;
            out[n + j] = g;
        }
        n += count;
    }
    return n;
}
