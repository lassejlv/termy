// Termy: what wgpu_linux.c shares with the two files beside it. A frame is sorted and shaped once
// into a UiFrame. termy_damage.c finds what changed since the last one, from what termy_bounds.c says
// each instance can touch, and the GPU redraws only that.
#pragma once
#include "ui_linux.h"
#include "../ui_clips.h"

typedef enum { UI_DRAW_QUADS, UI_DRAW_TRIS, UI_DRAW_IMAGES, UI_DRAW_STROKES, UI_DRAW_GLYPHS } UiDrawKind;
// Instances first..first+count of one kind.
typedef struct { uint32_t kind, first, count; } UiDraw;
// Both layers, every band, every kind.
#define UI_MAX_DRAWS (2u * (UI_MAX_DRAW_BAND + 1u) * 5u)

// Device pixels, x1 and y1 past the end.
typedef struct { int32_t x0, y0, x1, y1; } UiRect;

// A frame ready to draw: instances with their clips, and the order they are painted in.
typedef struct {
    const QuadInst   *quads;
    const TriInst    *tris;
    const ImageInst  *images;
    const StrokeInst *strokes;
    const GlyphInst  *glyphs;
    const ClipRect   *clips;
    uint32_t          clip_count;
    const UiDraw     *draws;
    uint32_t          draw_count;
    // The pixels each instance can touch, in painting order (ui_damage_step).
    const UiRect     *bounds;
    // By ui_image_index: names one upload.
    const uint64_t   *image_serials;
    uint32_t          image_count;
    float             scale;
    uint32_t          px_w, px_h;
} UiFrame;

// The place of an image in 'image_serials', past its end for an id that names none.
uint32_t ui_image_index(uint32_t id);

#define UI_MAX_RECTS 12u

static inline UiRect ui_rect_and(UiRect a, UiRect b) {
    return (UiRect){ a.x0 > b.x0 ? a.x0 : b.x0, a.y0 > b.y0 ? a.y0 : b.y0,
                     a.x1 < b.x1 ? a.x1 : b.x1, a.y1 < b.y1 ? a.y1 : b.y1 };
}
static inline UiRect ui_rect_or(UiRect a, UiRect b) {
    return (UiRect){ a.x0 < b.x0 ? a.x0 : b.x0, a.y0 < b.y0 ? a.y0 : b.y0,
                     a.x1 > b.x1 ? a.x1 : b.x1, a.y1 > b.y1 ? a.y1 : b.y1 };
}
static inline bool ui_rect_empty(UiRect r) { return r.x0 >= r.x1 || r.y0 >= r.y1; }

// The pixels a clip lets through (termy_bounds.c).
UiRect ui_clip_bounds(const UiFrame *f, uint32_t slot);
// Every pixel an instance can touch, given what each clip lets through.
UiRect ui_bounds(const UiFrame *f, const UiRect *clips, uint32_t kind, uint32_t i);

// What the last frame looked like, as one hash a tile (termy_damage.c).
typedef struct {
    uint64_t *now, *last;
    uint32_t  cols, rows;
    uint32_t  px_w, px_h;
    bool      known;
    // The frame in hand: each instance's bounds, and each clip's box and hash.
    UiRect   *bounds, *clips;
    uint64_t *clip_hash;
    uint32_t  bounds_cap, clips_cap;
} UiDamage;
// Fills in f->bounds, and answers the rectangles where 'f' differs from the frame before it: none
// when nothing does, the whole window after ui_damage_forget and when its size changed. UI_NO_MEMORY
// when there is none to compare with.
#define UI_NO_MEMORY 0xFFFFFFFFu
uint32_t ui_damage_step(UiDamage *d, UiFrame *f, UiRect out[UI_MAX_RECTS]);
void     ui_damage_forget(UiDamage *d);
void     ui_damage_free(UiDamage *d);
