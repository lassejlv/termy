// Termy: what wgpu_linux.c shares with the two files beside it. A frame is sorted and shaped once
// into a UiFrame. termy_damage.c finds what changed since the last one, from what termy_bounds.c says
// each instance can touch, and the GPU redraws only that.
#pragma once
#include "ui_linux.h"
#include "../ui_clips.h"

typedef enum {
    UI_DRAW_QUADS, UI_DRAW_TRIS, UI_DRAW_IMAGES, UI_DRAW_STROKES, UI_DRAW_GLYPHS,
    // What the blocks have of a kind in band 'first' of a layer (UI_BLOCK_OVERLAY in 'count' - 1): a
    // draw of their instances once it is known which blocks are drawn.
    UI_DRAW_BLOCK_QUADS, UI_DRAW_BLOCK_TRIS, UI_DRAW_BLOCK_STROKES, UI_DRAW_BLOCK_GLYPHS
} UiDrawKind;
// Instances first..first+count of one kind.
typedef struct { uint32_t kind, first, count; } UiDraw;
// Both layers, every band, every kind.
#define UI_MAX_DRAWS (2u * (UI_MAX_DRAW_BAND + 1u) * 9u)

// Device pixels, x1 and y1 past the end.
typedef struct { int32_t x0, y0, x1, y1; } UiRect;

typedef struct UiBlocks UiBlocks;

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
    const UiBlocks   *blocks;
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

// The window in tiles, and a hash of what is painted on each.
#define UI_TILE_W 64
#define UI_TILE_H 16
static inline uint64_t ui_mix(uint64_t h, uint64_t v) {
    h = (h ^ v) * 0x9E3779B97F4A7C15uLL;
    return h ^ (h >> 32);
}
uint64_t ui_hash_clip(const ClipRect *c);
// Of an instance of 'f', whose clips hash to 'clip_hash': the clip counts by what it is, not its slot.
uint64_t ui_hash_instance(const UiFrame *f, const uint64_t *clip_hash, uint32_t kind, uint32_t i);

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

// One block of a frame (ui.engine.BlockInst): where it lies, and its content the first time.
typedef struct {
    uint64_t serial;
    float    x, y;
    uint32_t clip, band, bands, flags;
    uint32_t quad_at, quad_n, tri_at, tri_n, stroke_at, stroke_n, run_at, run_n, text_at, text_n;
} BlockInst;
_Static_assert(sizeof(BlockInst) == 72, "BlockInst: size");
#define UI_BLOCK_OVERLAY 1u
#define UI_BLOCK_FRESH   2u

// The rows of terminals, kept from frame to frame (termy_blocks.c). 'list' replaces the blocks before;
// false when one of them could not be kept, and then the caller sends every content again.
bool ui_blocks_take(
    UiBlocks **slot, const BlockInst *list, uint64_t count, const QuadInst *quads, uint64_t quad_n, const TriInst *tris, uint64_t tri_n,
    const StrokeInst *strokes, uint64_t stroke_n, const TextRun *runs, uint64_t run_n, const uint8_t *text, uint64_t text_n);
void ui_blocks_free(UiBlocks *b);
// The same for the window's next frames, and as Blood calls it (ui.WindowHost.blocks).
uint64_t blood_linux_blocks(
    uint64_t host, const BlockInst *list, uint64_t count, const QuadInst *quads, uint64_t quad_n, const TriInst *tris, uint64_t tri_n,
    const StrokeInst *strokes, uint64_t stroke_n, const TextRun *runs, uint64_t run_n, const uint8_t *text, uint64_t text_n);
bool ui_gpu_blocks(
    UiGpu *g, const BlockInst *list, uint64_t count, const QuadInst *quads, uint64_t quad_n, const TriInst *tris, uint64_t tri_n,
    const StrokeInst *strokes, uint64_t stroke_n, const TextRun *runs, uint64_t run_n, const uint8_t *text, uint64_t text_n);
// Shapes what is new, or everything after the scale or the glyph atlas changed.
bool ui_blocks_shape(UiBlocks *b, UiText *text, float scale);
// Adds the bands the blocks of a layer draw in, and answers the last.
uint32_t ui_blocks_bands(const UiBlocks *b, bool overlay, uint32_t mask[UI_BAND_MASK_WORDS]);
// Whether any block has instances of a kind.
bool ui_blocks_have(const UiBlocks *b, UiDrawKind kind);
void ui_blocks_mark(const UiBlocks *b, bool overlay, const uint64_t *clip_hash, uint32_t clip_n, uint64_t *tiles, uint32_t cols, uint32_t rows);
// Says which blocks reach one of the rectangles: only those are written by what follows.
void ui_blocks_touch(UiBlocks *b, const UiRect *rects, uint32_t count);
// Write a band's instances from out[n] on, and answer where they end.
uint32_t ui_blocks_quads(const UiBlocks *b, bool overlay, uint32_t band, const ClipRect *clips, uint32_t frame_clips, QuadInst *out, uint32_t n, uint32_t cap);
uint32_t ui_blocks_tris(const UiBlocks *b, bool overlay, uint32_t band, uint32_t frame_clips, TriInst *out, uint32_t n, uint32_t cap);
uint32_t ui_blocks_strokes(const UiBlocks *b, bool overlay, uint32_t band, uint32_t frame_clips, StrokeInst *out, uint32_t n, uint32_t cap);
// Text brings the clip of each run, after the 'clip_n' there are.
uint32_t ui_blocks_glyphs(UiBlocks *b, bool overlay, uint32_t band, ClipRect *clips, uint32_t frame_clips, uint32_t *clip_n, uint32_t clip_cap, GlyphInst *out, uint32_t n, uint32_t cap);
