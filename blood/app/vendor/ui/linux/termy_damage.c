// Termy: which parts of the window a frame changed. The window is cut into tiles, and each tile keeps
// a hash of the instances that reach it, in the order they are painted. A tile whose hash is the last
// frame's looks as it did. So a blinking cursor redraws one tile, whatever else is on screen, and an
// instance that only moved up or down the lists changes nothing.
#define _POSIX_C_SOURCE 200809L
#include "termy_render.h"
#include <stdlib.h>
#include <string.h>

// 'len' is a multiple of 16. The products of a long instance are worked out side by side.
static inline uint64_t hash_words(uint64_t h, const void *p, size_t len) {
    const uint8_t *b = p;
    for (size_t i = 0; i < len; i += 16u) {
        uint64_t w[2];
        memcpy(w, b + i, 16u);
        unsigned __int128 m = (unsigned __int128)(w[0] ^ (0xA0761D6478BD642FuLL + i)) * (w[1] ^ 0xE7037ED1A0B428DBuLL);
        h += ((uint64_t)m ^ (uint64_t)(m >> 64)) * (2u * i + 1u);
    }
    return ui_mix(h, len);
}

// The clip an instance names, by what it is and not by its slot: slots move when a clip is added.
static inline uint64_t hash_clip(const uint64_t *hashes, const UiFrame *f, uint64_t h, uint32_t slot) {
    return ui_mix(h, slot < f->clip_count ? hashes[slot] : 1u);
}

uint64_t ui_hash_clip(const ClipRect *c) { return hash_words(0u, c, sizeof(*c)); }

uint64_t ui_hash_instance(const UiFrame *f, const uint64_t *d, uint32_t kind, uint32_t i) {
    uint64_t h = 0x243F6A8885A308D3uLL + kind;
    switch (kind) {
        case UI_DRAW_QUADS: {
            QuadInst q = f->quads[i];
            uint32_t flags = q.flags;
            if ((flags & UI_FLAG_CLIP_INDEX) != 0u) { h = hash_clip(d, f, h, flags >> 16u); q.flags = flags & 0xFFFFu; }
            return hash_words(h, &q, sizeof(q));
        }
        case UI_DRAW_IMAGES: {
            ImageInst m = f->images[i];
            uint32_t flags = m.flags;
            if ((flags & UI_FLAG_CLIP_INDEX) != 0u) { h = hash_clip(d, f, h, flags >> 16u); m.flags = flags & 0xFFFFu; }
            uint32_t slot = ui_image_index(m.image);
            h = ui_mix(h, slot < f->image_count ? f->image_serials[slot] : 0u);
            return hash_words(h, &m, sizeof(m));
        }
        case UI_DRAW_TRIS: {
            TriInst t = f->tris[i];
            h = hash_clip(d, f, h, t.meta[0]);
            t.meta[0] = 0u;
            return hash_words(h, &t, sizeof(t));
        }
        case UI_DRAW_STROKES: {
            StrokeInst s = f->strokes[i];
            h = hash_clip(d, f, h, s.meta[0]);
            s.meta[0] = 0u;
            return hash_words(h, &s, sizeof(s));
        }
        default: {
            GlyphInst g = f->glyphs[i];
            h = hash_clip(d, f, h, g.clip_ix & 0xFFFFu);
            g.clip_ix &= 0xFFFF0000u;
            return hash_words(h, &g, sizeof(g));
        }
    }
}

// Joins the tiles that changed into rectangles: runs along a row, then equal runs down the window.
static uint32_t gather(const UiDamage *d, UiRect out[UI_MAX_RECTS]) {
    uint32_t n = 0u;
    bool one = false;
    for (uint32_t y = 0u; y < d->rows; y++) {
        const uint64_t *now = d->now + (size_t)y * d->cols, *last = d->last + (size_t)y * d->cols;
        if (memcmp(now, last, (size_t)d->cols * sizeof(uint64_t)) == 0) continue;
        for (uint32_t x = 0u; x < d->cols; x++) {
            if (now[x] == last[x]) continue;
            uint32_t end = x + 1u;
            // A gap of one tile costs less than another rectangle.
            while (end < d->cols && (now[end] != last[end] || (end + 1u < d->cols && now[end + 1u] != last[end + 1u]))) end++;
            UiRect r = { (int32_t)x * UI_TILE_W, (int32_t)y * UI_TILE_H, (int32_t)end * UI_TILE_W, (int32_t)(y + 1u) * UI_TILE_H };
            x = end;
            uint32_t i = 0u;
            while (i < n && !(out[i].y1 == r.y0 && out[i].x0 == r.x0 && out[i].x1 == r.x1)) i++;
            if (one) out[0] = ui_rect_or(out[0], r);
            else if (i < n) out[i].y1 = r.y1;
            else if (n < UI_MAX_RECTS) out[n++] = r;
            else {
                // Rectangles never overlap, so past the last one there is a single one.
                for (i = 0u; i < n; i++) r = ui_rect_or(r, out[i]);
                out[0] = r;
                n = 1u;
                one = true;
            }
        }
    }
    UiRect all = { 0, 0, (int32_t)d->px_w, (int32_t)d->px_h };
    for (uint32_t i = 0u; i < n; i++) out[i] = ui_rect_and(out[i], all);
    return n;
}

// Room for the frame's bounds and clips, grown and never shrunk.
static bool make_room(UiDamage *d, const UiFrame *f) {
    uint32_t n = 0u;
    for (uint32_t k = 0u; k < f->draw_count; k++) if (f->draws[k].kind < UI_DRAW_BLOCK_QUADS) n += f->draws[k].count;
    if (n > d->bounds_cap || !d->bounds) {
        uint32_t cap = n + n / 4u + 64u;
        free(d->bounds);
        d->bounds = malloc((size_t)cap * sizeof(UiRect));
        d->bounds_cap = d->bounds ? cap : 0u;
    }
    if (f->clip_count > d->clips_cap || !d->clips) {
        uint32_t cap = f->clip_count + f->clip_count / 4u + 64u;
        free(d->clips);
        free(d->clip_hash);
        d->clips = malloc((size_t)cap * sizeof(UiRect));
        d->clip_hash = malloc((size_t)cap * sizeof(uint64_t));
        d->clips_cap = d->clips && d->clip_hash ? cap : 0u;
    }
    return d->bounds_cap >= n && d->clips_cap >= f->clip_count && d->bounds && d->clips && d->clip_hash;
}

uint32_t ui_damage_step(UiDamage *d, UiFrame *f, UiRect out[UI_MAX_RECTS]) {
    UiRect all = { 0, 0, (int32_t)f->px_w, (int32_t)f->px_h };
    if (!make_room(d, f)) return UI_NO_MEMORY;
    if (d->px_w != f->px_w || d->px_h != f->px_h || !d->now) {
        free(d->now);
        free(d->last);
        d->known = false;
        d->cols = (f->px_w + UI_TILE_W - 1u) / UI_TILE_W;
        d->rows = (f->px_h + UI_TILE_H - 1u) / UI_TILE_H;
        d->px_w = f->px_w;
        d->px_h = f->px_h;
        d->now = malloc((size_t)d->cols * d->rows * sizeof(uint64_t));
        d->last = malloc((size_t)d->cols * d->rows * sizeof(uint64_t));
        if (!d->now || !d->last) {
            free(d->now);
            free(d->last);
            d->now = d->last = NULL;
            return UI_NO_MEMORY;
        }
    }
    uint64_t *last = d->last;
    d->last = d->now;
    d->now = last;
    memset(d->now, 0, (size_t)d->cols * d->rows * sizeof(uint64_t));
    for (uint32_t i = 0u; i < f->clip_count; i++) {
        d->clips[i] = ui_clip_bounds(f, i);
        d->clip_hash[i] = ui_hash_clip(&f->clips[i]);
    }
    UiRect *at = d->bounds;
    f->bounds = d->bounds;
    bool marked[2] = { false, false };
    for (uint32_t k = 0u; k < f->draw_count; k++) {
        const UiDraw *w = &f->draws[k];
        if (w->kind >= UI_DRAW_BLOCK_QUADS) {
            // A block's hash holds all its bands, in their order, and nothing else of a frame lies
            // between them where it covers one.
            uint32_t layer = w->count - 1u;
            if (!marked[layer]) ui_blocks_mark(f->blocks, layer != 0u, d->clip_hash, f->clip_count, d->now, d->cols, d->rows);
            marked[layer] = true;
            continue;
        }
        for (uint32_t i = w->first; i < w->first + w->count; i++) {
            UiRect b = ui_rect_and(ui_bounds(f, d->clips, w->kind, i), all);
            *at++ = b;
            if (ui_rect_empty(b)) continue;
            uint64_t h = ui_hash_instance(f, d->clip_hash, w->kind, i);
            uint32_t x0 = (uint32_t)b.x0 / UI_TILE_W, x1 = ((uint32_t)b.x1 - 1u) / UI_TILE_W;
            uint32_t y0 = (uint32_t)b.y0 / UI_TILE_H, y1 = ((uint32_t)b.y1 - 1u) / UI_TILE_H;
            for (uint32_t y = y0; y <= y1; y++) {
                uint64_t *row = d->now + (size_t)y * d->cols;
                for (uint32_t x = x0; x <= x1; x++) row[x] = ui_mix(row[x], h);
            }
        }
    }
    if (!d->known) {
        d->known = true;
        out[0] = all;
        return 1u;
    }
    return gather(d, out);
}

void ui_damage_forget(UiDamage *d) { d->known = false; }

void ui_damage_free(UiDamage *d) {
    free(d->now);
    free(d->last);
    free(d->bounds);
    free(d->clips);
    free(d->clip_hash);
    *d = (UiDamage){ 0 };
}
