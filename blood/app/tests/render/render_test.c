// The CPU renderer and what it leaves alone (vendor/ui/linux/termy_damage.c, termy_cpu.c), without a
// display: over thousands of random frames, drawing only what changed gives the picture that drawing
// everything gives, to the byte. run.sh builds and runs it.
#define _POSIX_C_SOURCE 200809L
#include "termy_render.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define W 240
#define H 180
#define N 40u
#define FRAMES 1200u

uint32_t ui_image_index(uint32_t id) { return id - 1u; }

static uint32_t seed = 1u;
static uint32_t rnd32(void) { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; return seed; }
static uint32_t below(uint32_t n) { return rnd32() % n; }
static float real(float lo, float hi) { return lo + (hi - lo) * (float)(rnd32() & 0xFFFFFFu) / 16777216.0f; }
// Whole points half of the time, as most of a window's boxes are.
static float place(float lo, float hi) { float v = real(lo, hi); return below(2u) ? (float)(int)v : v; }

static blood_f16x4 colour(void) {
    float a = below(3u) == 0u ? real(0.0f, 1.0f) : 1.0f;
    return (blood_f16x4){ (_Float16)(real(0, 1) * a), (_Float16)(real(0, 1) * a), (_Float16)(real(0, 1) * a), (_Float16)a };
}
static blood_f32x4 box(void) { return (blood_f32x4){ place(-20, 200), place(-20, 150), place(0, 120), place(0, 90) }; }

static QuadInst    quads[N];
static GlyphInst   glyphs[N * 4u];
static ImageInst   images[4];
static StrokeInst  strokes[8];
static TriInst     tris[8];
static ClipRect    clips[8];
static uint8_t     atlas[UI_ATLAS_DIM * UI_ATLAS_DIM], colours[UI_COLOR_ATLAS_DIM * UI_COLOR_ATLAS_DIM * 4u], picture[32 * 24 * 4];
static UiPixels    pixels[2] = { { picture, 32, 24, 1 }, { picture, 24, 32, 2 } };

static void new_quad(QuadInst *q) {
    float r = below(2u) ? 0.0f : real(0, 30);
    *q = (QuadInst){ .rect = box(), .kind = below(3u) ? 0u : below(6u), .fill = colour(), .second_ink = colour() };
    q->flags = (below(2u) ? UI_FLAG_CLIP_INDEX | below(8u) << 16u : 0u) | (below(2u) ? 1u : 0u);
    if (!(q->flags & UI_FLAG_CLIP_INDEX) && below(4u) == 0u) q->clip = box();
    q->radii = (blood_f16x4){ (_Float16)r, (_Float16)(below(3u) ? r : 0.0f), (_Float16)r, (_Float16)r };
    if (below(2u)) q->border = (blood_f16x4){ (_Float16)real(0, 4), 6, 0.4f16, 0.3f16 };
    if (below(3u) == 0u) q->shadow = (blood_f16x4){ (_Float16)real(0, 16), (_Float16)real(-4, 8), 0.3f16, (_Float16)real(0, 1) };
}
static void new_glyph(GlyphInst *g) {
    float w = (float)(1u + below(20u)), h = (float)(1u + below(24u)), wide = below(8u) ? 1.0f : 2.0f;
    bool color = below(6u) == 0u;
    float dim = color ? (float)UI_COLOR_ATLAS_DIM : (float)UI_ATLAS_DIM;
    *g = (GlyphInst){
        .pos = { below(5u) ? (float)(int)real(-10, W) : real(-10, W), below(5u) ? (float)(int)real(-10, H) : real(-10, H) }, .color = colour(),
        .size = { (_Float16)(w * wide), (_Float16)h }, .uv_pos = { (_Float16)((float)below(256u) / dim), (_Float16)((float)below(256u) / dim) },
        .uv_size = { (_Float16)(w / dim), (_Float16)(h / dim) }, .clip_ix = below(8u) | (color ? 3u << 30u : 0u) | (below(8u) ? 0u : 64u << 16u),
    };
}
static void new_image(ImageInst *m) {
    *m = (ImageInst){ .rect = box(), .uv = { 0, 0, 1, 1 }, .tint = colour(), .image = 1u + below(3u), .flags = below(2u) ? UI_FLAG_CLIP_INDEX | below(8u) << 16u : 0u };
}
static void new_stroke(StrokeInst *s) {
    *s = (StrokeInst){ .ctrl = { real(0, 200), real(0, 150), real(0, 200), real(0, 150) }, .end_w = { real(0, 200), real(0, 150), real(0.2f, 5), 100 },
        .arc = { 0, 1, below(3u) ? 0 : 4, below(3u) ? 0 : 9 }, .ink = colour(), .meta = { below(2u) ? below(8u) : UI_NO_CLIP, 128, below(2u) | (below(2u) ? 16u : 0u), 0 } };
    if (below(3u) == 0u) { s->ctrl[2] = real(-3, 3); s->ctrl[3] = real(-7, 7); s->end_w[0] = real(1, 40); s->meta[3] = 2u; }
}
static void new_tri(TriInst *t) {
    *t = (TriInst){ .a = { real(0, 200), real(0, 150) }, .b = { real(0, 200), real(0, 150) }, .c = { real(0, 200), real(0, 150) },
        .ink_a = colour(), .ink_b = colour(), .ink_c = colour(), .meta = { below(2u) ? below(8u) : UI_NO_CLIP, below(8u) << 3u, 0, 0 } };
}
static void new_clip(ClipRect *c) {
    float r = below(2u) ? 0.0f : real(0, 20);
    *c = (ClipRect){ .rect = box(), .radii = { r, r, below(2u) ? r : 0.0f, r } };
    if (below(4u) == 0u) *c = (ClipRect){ 0 };
}

static uint32_t kept[W * H], whole[W * H];
static int failed;
static void check(bool ok, const char *what, uint32_t at) {
    if (ok) return;
    printf("render: %s (%u)\n", what, at);
    failed = 1;
}

int main(void) {
    for (size_t i = 0; i < sizeof(atlas); i++) atlas[i] = below(3u) ? (uint8_t)rnd32() : (uint8_t)(below(2u) * 255u);
    for (size_t i = 0; i < sizeof(colours); i++) colours[i] = (uint8_t)rnd32();
    for (size_t i = 0; i < sizeof(picture); i++) picture[i] = (uint8_t)rnd32();
    for (uint32_t i = 0; i < 8u; i++) { new_clip(&clips[i]); new_stroke(&strokes[i]); new_tri(&tris[i]); }
    for (uint32_t i = 0; i < N; i++) new_quad(&quads[i]);
    for (uint32_t i = 0; i < 4u * N; i++) new_glyph(&glyphs[i]);
    for (uint32_t i = 0; i < 4u; i++) new_image(&images[i]);
    UiCpu *cpu = ui_cpu_create();
    UiDamage damage = { 0 };
    UiRect all = { 0, 0, W, H }, rects[UI_MAX_RECTS];
    uint32_t partial = 0u;
    for (uint32_t frame = 0; frame < FRAMES; frame++) {
        uint32_t changes = frame % 7u == 0u ? 0u : 1u + below(3u);
        for (uint32_t i = 0; i < changes; i++) {
            switch (below(12u)) {
                case 0u: case 1u: case 2u: new_quad(&quads[below(N)]); break;
                case 3u: new_image(&images[below(4u)]); break;
                case 4u: new_stroke(&strokes[below(8u)]); break;
                case 5u: new_tri(&tris[below(8u)]); break;
                case 6u: if (below(8u) == 0u) new_clip(&clips[below(8u)]); break;
                case 7u: { uint32_t a = below(N), b = below(N); QuadInst q = quads[a]; quads[a] = quads[b]; quads[b] = q; break; }
                default: new_glyph(&glyphs[below(4u * N)]); break;
            }
        }
        float scale = (float[]){ 1.0f, 1.5f, 2.0f }[frame * 3u / FRAMES];
        if (frame % (FRAMES / 3u) == 0u) ui_damage_forget(&damage);
        // Two layers of quads around everything else.
        uint32_t under = 10u + frame / 100u % 20u;
        UiDraw draws[] = { { UI_DRAW_QUADS, 0u, under }, { UI_DRAW_TRIS, 0u, 8u }, { UI_DRAW_IMAGES, 0u, 4u }, { UI_DRAW_STROKES, 0u, 8u },
                           { UI_DRAW_GLYPHS, 0u, 2u * N }, { UI_DRAW_QUADS, under, N - under }, { UI_DRAW_GLYPHS, 2u * N, 2u * N } };
        UiFrame f = { .quads = quads, .tris = tris, .images = images, .strokes = strokes, .glyphs = glyphs, .clips = clips, .clip_count = 8u,
                      .draws = draws, .draw_count = sizeof(draws) / sizeof(draws[0]), .pixels = pixels, .pixel_count = 2u, .atlas = atlas, .color_atlas = colours,
                      .scale = scale, .px_w = W, .px_h = H, .transparent = frame / 500u % 2u == 1u };
        if (frame % 500u == 0u) ui_damage_forget(&damage);
        uint32_t count = ui_damage_step(&damage, &f, rects);
        if (changes == 0u && frame % 500u != 0u && frame % 100u != 0u) check(count == 0u, "a frame like the last one changed something", frame);
        for (uint32_t i = 0; i < count; i++) for (uint32_t j = i + 1u; j < count; j++) check(ui_rect_empty(ui_rect_and(rects[i], rects[j])), "rectangles overlap", frame);
        partial += count && !(count == 1u && rects[0].x1 - rects[0].x0 == W && rects[0].y1 - rects[0].y0 == H);
        if (count) ui_cpu_paint(cpu, &f, kept, W, rects, count);
        ui_cpu_paint(cpu, &f, whole, W, &all, 1u);
        if (memcmp(kept, whole, sizeof(kept)) != 0) {
            uint32_t i = 0u;
            while (kept[i] == whole[i]) i++;
            printf("render: frame %u: pixel %u,%u is %08x, drawn whole %08x\n", frame, i % W, i / W, kept[i], whole[i]);
            return 1;
        }
    }
    check(partial > FRAMES / 2u, "few frames were drawn in part", partial);

    // A clip more, before the others: every slot moves and the picture stays.
    ClipRect more[2] = { { .rect = { 0, 0, 9, 9 } }, { .rect = { 10, 10, 50, 50 } } };
    QuadInst one = { .rect = { 5, 5, 30, 30 }, .flags = UI_FLAG_CLIP_INDEX, .fill = { 0.2158605f16, 0, 0, 1 } };
    UiDraw draw = { UI_DRAW_QUADS, 0u, 1u };
    UiFrame f = { .quads = &one, .clips = more + 1, .clip_count = 1u, .draws = &draw, .draw_count = 1u, .atlas = atlas, .scale = 1.0f, .px_w = W, .px_h = H };
    ui_damage_forget(&damage);
    (void)ui_damage_step(&damage, &f, rects);
    ui_cpu_paint(cpu, &f, kept, W, &all, 1u);
    // sRGB 128 on the backing, inside the clip and the box only.
    check(kept[10 * W + 10] == 0xFF800000u && kept[34 * W + 34] == 0xFF800000u, "a red box", kept[10 * W + 10]);
    check(kept[9 * W + 10] == 0xFF161618u && kept[35 * W + 34] == 0xFF161618u, "the backing around it", kept[9 * W + 10]);
    f.clips = more;
    f.clip_count = 2u;
    one.flags |= 1u << 16u;
    check(ui_damage_step(&damage, &f, rects) == 0u, "a clip's new slot changed something", 0u);

    // Half white over the red box, by Rune's rounding: 127 of alpha, not 128.
    QuadInst two[2] = { one, { .rect = { 10, 10, 4, 4 }, .fill = { 0.5f16, 0.5f16, 0.5f16, 0.5f16 } } };
    f.quads = two;
    draw.count = 2u;
    uint32_t count = ui_damage_step(&damage, &f, rects);
    check(count == 1u && rects[0].x1 <= 64 && rects[0].y1 <= 16, "one small box, one small rectangle", count);
    ui_cpu_paint(cpu, &f, kept, W, rects, count);
    check(kept[11 * W + 11] == 0xFFBF7F7Fu, "half white over red", kept[11 * W + 11]);

    ui_damage_free(&damage);
    ui_cpu_destroy(cpu);
    if (!failed) printf("render: %u of %u random frames drawn in part, all as if drawn whole\n", partial, FRAMES);
    return failed;
}
