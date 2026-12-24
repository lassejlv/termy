// Termy: what wgpu_linux.c shares with the two files beside it. A frame is sorted and shaped once
// into a UiFrame. termy_damage.c finds what changed since the last one, and either the GPU or
// termy_cpu.c redraws only that. termy_shm.c sends the CPU's pixels to the display.
#pragma once
#include "ui_linux.h"
#include "../ui_clips.h"

typedef enum { UI_DRAW_QUADS, UI_DRAW_TRIS, UI_DRAW_IMAGES, UI_DRAW_STROKES, UI_DRAW_GLYPHS } UiDrawKind;
// Instances first..first+count of one kind.
typedef struct { uint32_t kind, first, count; } UiDraw;
// Both layers, every band, every kind.
#define UI_MAX_DRAWS (2u * (UI_MAX_DRAW_BAND + 1u) * 5u)

// An uploaded image's pixels while the CPU draws, straight-alpha sRGB. 'serial' names one upload.
typedef struct {
    const uint8_t *rgba;
    uint32_t       w, h;
    uint64_t       serial;
} UiPixels;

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
    // By ui_image_index; rgba is NULL once the GPU holds the image.
    const UiPixels   *pixels;
    uint32_t          pixel_count;
    const uint8_t    *atlas, *color_atlas;
    float             scale;
    uint32_t          px_w, px_h;
    bool              transparent;
} UiFrame;

// The place of an image in 'pixels', past its end for an id that names none.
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

// The pixels a clip lets through (termy_cpu.c).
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

// Draws the frame on the CPU, the same pictures as shaders.wgsl.inc (termy_cpu.c). Colours met before
// are kept in 'c'.
typedef struct UiCpu UiCpu;
UiCpu *ui_cpu_create(void);
void   ui_cpu_destroy(UiCpu *c);
// Draws the rectangles, which do not overlap, afresh: BGRA, premultiplied, 'stride' pixels a row.
void   ui_cpu_paint(UiCpu *c, const UiFrame *f, uint32_t *px, uint32_t stride, const UiRect *rects, uint32_t count);

// The window's pixels in memory the display server reads (termy_shm.c).
typedef struct UiShm UiShm;
// NULL where the display takes no 32-bit BGRA pixels from memory.
UiShm    *ui_shm_create(const UiSurface *surf);
// Pixels of w by h to draw into, holding the last frame sent unless '*fresh' says they hold nothing.
uint32_t *ui_shm_begin(UiShm *m, uint32_t w, uint32_t h, bool alpha, bool *fresh);
// Sends what was drawn.
bool      ui_shm_end(UiShm *m, const UiRect *rects, uint32_t count);
void      ui_shm_destroy(UiShm *m);
