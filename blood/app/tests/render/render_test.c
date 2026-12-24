// What a frame redraws (vendor/ui/linux/termy_damage.c, termy_bounds.c, wgpu_linux.c), on the GPU
// without a display: over random frames, drawing only what changed gives the picture that drawing
// everything gives, to the byte. run.sh builds and runs it. A software Vulkan driver will do.
#include "wgpu_linux.c"

#define W 240
#define H 180
#define N 40u
#define RUNS 24u
#define FRAMES 1200u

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

// One frame's worth of everything the window draws.
typedef struct {
    QuadInst   quads[N];
    TextRun    runs[RUNS];
    ImageInst  images[4];
    StrokeInst strokes[8];
    TriInst    tris[8];
    ClipRect   clips[8];
} Scene;
static Scene now, whole_now;

static const char *const WORDS[] = { "Termy", "=> fi", "0123456789", "\u2500\u2502\u250c\u2510", "\u4f60\u597d", "\U0001F600 e\u0301", "W", "gjpqy|" };
static char     text[256];
static uint32_t word_at[8], word_len[8], text_len;

// Some of everything is on the overlay layer, or in a draw band of its own.
static uint32_t layer(void) { return (below(4u) ? 0u : UI_FLAG_OVERLAY) | (below(6u) ? 0u : below(4u) << UI_FLAG_DRAW_BAND_SHIFT); }

static void new_quad(QuadInst *q) {
    float r = below(2u) ? 0.0f : real(0, 30);
    *q = (QuadInst){ .rect = box(), .kind = below(3u) ? 0u : below(6u), .fill = colour(), .second_ink = colour() };
    q->flags = (below(2u) ? UI_FLAG_CLIP_INDEX | below(8u) << 16u : 0u) | (below(2u) ? 1u : 0u) | layer();
    if (!(q->flags & UI_FLAG_CLIP_INDEX) && below(4u) == 0u) q->clip = box();
    q->radii = (blood_f16x4){ (_Float16)r, (_Float16)(below(3u) ? r : 0.0f), (_Float16)r, (_Float16)r };
    if (below(2u)) q->border = (blood_f16x4){ (_Float16)real(0, 4), 6, 0.4f16, 0.3f16 };
    if (below(3u) == 0u) q->shadow = (blood_f16x4){ (_Float16)real(0, 16), (_Float16)real(-4, 8), 0.3f16, (_Float16)real(0, 1) };
}
static void new_run(TextRun *t) {
    uint32_t w = below(8u);
    *t = (TextRun){ .rect = { place(-20, 200), place(-10, 160), place(20, 120), place(10, 40) }, .byte_off = word_at[w], .byte_len = word_len[w],
        .size_milli = (uint16_t)(16u * (8u + below(20u))), .face = (uint8_t)below(4u), .align = (uint8_t)(below(3u) | (below(4u) ? 0u : UI_RUN_OVERLAY)),
        .rgba = { (uint8_t)rnd32(), (uint8_t)rnd32(), (uint8_t)rnd32(), below(3u) ? 255u : (uint8_t)rnd32() }, .loose = 1.0f };
    if (below(3u) == 0u) t->clip = box();
    if (below(4u) == 0u) t->shift = (blood_f32x2){ real(-3, 3), real(-3, 3) };
}
static void new_image(ImageInst *m) {
    *m = (ImageInst){ .rect = box(), .uv = { 0, 0, 1, 1 }, .tint = colour(), .image = 1u + below(3u), .flags = (below(2u) ? UI_FLAG_CLIP_INDEX | below(8u) << 16u : 0u) | layer() };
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

static uint8_t picture[32 * 24 * 4];
static void new_picture(UiGpu *a, UiGpu *b, uint32_t id) {
    for (size_t i = 0; i < sizeof(picture); i++) picture[i] = (uint8_t)rnd32();
    uint32_t w = id == 1u ? 32u : 24u;
    (void)ui_gpu_upload_image(a, id, picture, sizeof(picture), w, 768u / w);
    (void)ui_gpu_upload_image(b, id, picture, sizeof(picture), w, 768u / w);
}

static int failed;
static void check(bool ok, const char *what, uint32_t at) {
    if (ok) return;
    printf("render: %s (%u)\n", what, at);
    failed = 1;
}

static uint64_t draw_scene(UiGpu *g, Scene *s) {
    return ui_gpu_render_scene(g, s->tris, 8u, s->quads, N, s->runs, RUNS, (const uint8_t *)text, text_len, s->strokes, 8u, s->images, 4u, s->clips, 8u, 0.0f);
}

static uint32_t kept[W * H * 4u], whole[W * H * 4u];
static uint32_t read_into(UiGpu *g, uint32_t *px) { return (uint32_t)(ui_gpu_read_pixels(g, (uint8_t *)px, sizeof(kept)) / 4u); }

// The damage of one quad, whose size is known.
static void check_small(UiGpu *g) {
    ClipRect more[2] = { { .rect = { 0, 0, 9, 9 } }, { .rect = { 10, 10, 50, 50 } } };
    QuadInst quads[2] = { { .rect = { 5, 5, 30, 30 }, .flags = UI_FLAG_CLIP_INDEX, .fill = { 0.2158605f16, 0, 0, 1 } } };
    ui_damage_forget(&g->damage);
    (void)ui_gpu_render_scene(g, NULL, 0u, quads, 1u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, more + 1, 1u, 0.0f);
    (void)read_into(g, kept);
    // sRGB 128 on the backing, inside the clip and the box only.
    check(kept[10 * W + 10] == 0xFF800000u && kept[34 * W + 34] == 0xFF800000u, "a red box", kept[10 * W + 10]);
    check(kept[9 * W + 10] == 0xFF161618u && kept[35 * W + 34] == 0xFF161618u, "the backing around it", kept[9 * W + 10]);

    // A clip more, before the others: every slot moves and the picture stays.
    quads[0].flags |= 1u << 16u;
    uint32_t drawn_frames = g->frame_ix;
    (void)ui_gpu_render_scene(g, NULL, 0u, quads, 1u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, more, 2u, 0.0f);
    check(g->frame_ix == drawn_frames, "a clip's new slot changed something", 0u);

    // Half white over the red box, by Rune's rounding: 127 of alpha, not 128.
    quads[1] = (QuadInst){ .rect = { 10, 10, 4, 4 }, .fill = { 0.5f16, 0.5f16, 0.5f16, 0.5f16 } };
    (void)ui_gpu_render_scene(g, NULL, 0u, quads, 2u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, more, 2u, 0.0f);
    check(g->kept, "one small box, drawn in part", 0u);
    (void)read_into(g, kept);
    check(kept[11 * W + 11] == 0xFFBF7F7Fu, "half white over red", kept[11 * W + 11]);
}

int main(void) {
    for (uint32_t i = 0u; i < 8u; i++) {
        word_at[i] = text_len;
        word_len[i] = (uint32_t)strlen(WORDS[i]);
        memcpy(text + text_len, WORDS[i], word_len[i]);
        text_len += word_len[i];
    }
    for (uint32_t i = 0; i < 8u; i++) { new_clip(&now.clips[i]); new_stroke(&now.strokes[i]); new_tri(&now.tris[i]); }
    for (uint32_t i = 0; i < N; i++) new_quad(&now.quads[i]);
    for (uint32_t i = 0; i < RUNS; i++) new_run(&now.runs[i]);
    for (uint32_t i = 0; i < 4u; i++) new_image(&now.images[i]);

    // 'a' draws what changed, 'b' everything.
    UiGpu *a = ui_gpu_create(NULL, W, H, 1.0f), *b = ui_gpu_create(NULL, W, H, 1.0f);
    if (!a || !b) {
        printf("render: no GPU to draw on; blood/app/setup.sh installs a software Vulkan driver\n");
        return 1;
    }
    check_small(a);
    new_picture(a, b, 1u);
    new_picture(a, b, 2u);
    uint32_t partial = 0u, still = 0u;
    for (uint32_t frame = 0; frame < FRAMES; frame++) {
        uint32_t changes = frame % 7u == 0u ? 0u : 1u + below(3u);
        for (uint32_t i = 0; i < changes; i++) {
            switch (below(12u)) {
                case 0u: case 1u: case 2u: new_quad(&now.quads[below(N)]); break;
                case 3u: new_image(&now.images[below(4u)]); break;
                case 4u: new_stroke(&now.strokes[below(8u)]); break;
                case 5u: new_tri(&now.tris[below(8u)]); break;
                case 6u: if (below(8u) == 0u) new_clip(&now.clips[below(8u)]); else if (below(8u) == 0u) new_picture(a, b, 1u + below(2u)); break;
                case 7u: { uint32_t x = below(N), y = below(N); QuadInst q = now.quads[x]; now.quads[x] = now.quads[y]; now.quads[y] = q; break; }
                default: new_run(&now.runs[below(RUNS)]); break;
            }
        }
        float scale = (float[]){ 1.0f, 1.5f, 2.0f }[frame * 3u / FRAMES];
        bool clear = frame / 100u % 2u == 1u;
        ui_gpu_resize(a, W, H, scale);
        ui_gpu_resize(b, W, H, scale);
        ui_gpu_set_transparent(a, clear);
        ui_gpu_set_transparent(b, clear);
        ui_damage_forget(&b->damage);
        b->kept = false;
        uint32_t before = a->frame_ix;
        whole_now = now;
        if (!draw_scene(a, &now) || !draw_scene(b, &whole_now)) { printf("render: frame %u was not drawn\n", frame); return 1; }
        partial += a->kept && a->frame_ix != before;
        still += a->frame_ix == before;
        uint32_t n = read_into(a, kept);
        if (n == 0u || read_into(b, whole) != n) { printf("render: frame %u could not be read\n", frame); return 1; }
        if (memcmp(kept, whole, (size_t)n * 4u) != 0) {
            uint32_t i = 0u, w = a->px_w;
            while (kept[i] == whole[i]) i++;
            printf("render: frame %u at scale %.1f: pixel %u,%u is %08x, drawn whole %08x\n", frame, (double)scale, i % w, i / w, kept[i], whole[i]);
            return 1;
        }
    }
    check(partial > FRAMES / 3u, "few frames were drawn in part", partial);
    check(still >= FRAMES / 7u - 20u, "frames like the last one were drawn again", still);

    ui_gpu_destroy(a);
    ui_gpu_destroy(b);
    if (!failed) printf("render: %u random frames, %u drawn in part and %u not at all, each as if drawn whole\n", FRAMES, partial, still);
    return failed;
}
