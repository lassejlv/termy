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
    // A moving emoji's edge takes in what lies beside it in the atlas, which differs from 'a' to 'c'.
    if (w == 5u) { t->loose = 0.0f; t->shift = (blood_f32x2){ 0 }; }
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
static void new_picture(UiGpu *a, UiGpu *b, UiGpu *c, uint32_t id) {
    for (size_t i = 0; i < sizeof(picture); i++) picture[i] = (uint8_t)rnd32();
    uint32_t w = id == 1u ? 32u : 24u;
    (void)ui_gpu_upload_image(a, id, picture, sizeof(picture), w, 768u / w);
    (void)ui_gpu_upload_image(b, id, picture, sizeof(picture), w, 768u / w);
    (void)ui_gpu_upload_image(c, id, picture, sizeof(picture), w, 768u / w);
}

static int failed;
static void check(bool ok, const char *what, uint32_t at) {
    if (ok) return;
    printf("render: %s (%u)\n", what, at);
    failed = 1;
}

// Rows of terminals: some content each, in bands of its own, and a frame's list of where some lie.
#define ROWS 12u
#define PLACES 10u
typedef struct { QuadInst quads[5]; TriInst tris[2]; StrokeInst strokes[2]; TextRun runs[4]; uint32_t bands; uint64_t serial; } Row;
static Row rows[ROWS];
typedef struct { uint32_t row; float x, y; uint32_t clip, band; bool overlay; } Place;
static Place places[PLACES];
static uint64_t serials;

static uint32_t next_band(uint32_t band, uint32_t bands) { return band + 1u < bands && below(2u) ? band + 1u : band; }
static float half(float lo, float hi) { return (float)(int)(real(lo, hi) * 2.0f) * 0.5f; }
static void new_row(Row *r) {
    r->serial = ++serials;
    r->bands = 1u + below(3u);
    uint32_t band = 0u;
    for (uint32_t i = 0; i < 5u; i++) {
        band = next_band(band, r->bands);
        r->quads[i] = (QuadInst){ .rect = { place(0, 150), place(0, 10), place(1, 60), place(1, 20) }, .flags = band << UI_FLAG_DRAW_BAND_SHIFT, .fill = colour() };
        if (below(3u) == 0u) r->quads[i].radii = (blood_f16x4){ 4, 4, 4, 4 };
    }
    band = 0u;
    for (uint32_t i = 0; i < 2u; i++) {
        band = next_band(band, r->bands);
        r->tris[i] = (TriInst){ .a = { real(0, 99), real(0, 20) }, .b = { real(0, 99), real(0, 20) }, .c = { real(0, 99), real(0, 20) },
            .ink_a = colour(), .ink_b = colour(), .ink_c = colour(), .meta = { UI_NO_CLIP, band << UI_TRI_BAND_SHIFT, 0, 0 } };
    }
    band = 0u;
    for (uint32_t i = 0; i < 2u; i++) {
        band = next_band(band, r->bands);
        r->strokes[i] = (StrokeInst){ .ctrl = { real(0, 99), real(0, 20), real(0, 99), real(0, 20) }, .end_w = { real(0, 99), real(0, 20), real(0.2f, 3), 100 },
            .arc = { 0, 1, 0, 0 }, .ink = colour(), .meta = { UI_NO_CLIP, 128, 1u | band << UI_STROKE_BAND_SHIFT, 0 } };
        if (below(3u) == 0u) { r->strokes[i].ctrl[2] = real(-3, 3); r->strokes[i].ctrl[3] = real(-7, 7); r->strokes[i].end_w[0] = real(1, 9); r->strokes[i].meta[3] = 2u; }
    }
    band = 0u;
    for (uint32_t i = 0; i < 4u; i++) {
        uint32_t w = below(8u), none = UI_NO_CLIP;
        band = next_band(band, r->bands);
        bool cells = below(2u) != 0u;
        r->runs[i] = (TextRun){ .rect = { half(0, 150), half(0, 4), half(20, 90), half(14, 24) }, .byte_off = word_at[w], .byte_len = word_len[w],
            .size_milli = (uint16_t)(16u * (8u + below(8u))), .face = (uint8_t)below(4u), .align = UI_RUN_CLIP_INDEX | UI_RUN_BANDED,
            .rgba = { (uint8_t)rnd32(), (uint8_t)rnd32(), (uint8_t)rnd32(), 255u }, .fade_y = cells ? -8.0f : 0.0f };
        float stretch = below(5u) ? 0.0f : 2.0f;
        memcpy(&r->runs[i].clip, &none, 4u);
        memcpy((uint8_t *)&r->runs[i].clip + 4, &band, 4u);
        memcpy((uint8_t *)&r->runs[i].clip + 8, &stretch, 4u);
    }
}
static void new_place(Place *p) {
    *p = (Place){ .row = below(ROWS), .x = below(3u) ? (float)(int)real(0, 150) : half(0, 150), .y = below(3u) ? (float)(int)real(-9, 170) : half(-9, 170),
        .clip = below(3u) ? UI_NO_CLIP : below(8u), .band = below(3u) ? 0u : below(4u), .overlay = below(4u) == 0u };
}

// Hands over the list, with the content of the rows 'g' has not got ('again': of all).
static uint64_t held[PLACES + ROWS];
static bool send_rows(UiGpu *g, uint32_t shown, bool again) {
    static QuadInst q[PLACES * 5u]; static TriInst t[PLACES * 2u]; static StrokeInst s[PLACES * 2u]; static TextRun r[PLACES * 4u];
    BlockInst list[PLACES];
    uint32_t n = 0u;
    if (again) { ui_blocks_free(g->blocks); g->blocks = NULL; }
    for (uint32_t i = 0u; i < shown; i++) {
        const Row *row = &rows[places[i].row];
        bool has = false;
        for (uint32_t k = 0u; k < PLACES && !again; k++) has |= held[k] == row->serial;
        list[i] = (BlockInst){ .serial = row->serial, .x = places[i].x, .y = places[i].y, .clip = places[i].clip, .band = places[i].band,
            .bands = row->bands, .flags = places[i].overlay ? UI_BLOCK_OVERLAY : 0u };
        if (has) continue;
        list[i].flags |= UI_BLOCK_FRESH;
        list[i].quad_at = n * 5u; list[i].quad_n = 5u; list[i].tri_at = n * 2u; list[i].tri_n = 2u; list[i].stroke_at = n * 2u; list[i].stroke_n = 2u;
        list[i].run_at = n * 4u; list[i].run_n = 4u; list[i].text_n = text_len;
        memcpy(q + n * 5u, row->quads, sizeof(row->quads)); memcpy(t + n * 2u, row->tris, sizeof(row->tris));
        memcpy(s + n * 2u, row->strokes, sizeof(row->strokes)); memcpy(r + n * 4u, row->runs, sizeof(row->runs));
        n++;
    }
    if (!again) for (uint32_t i = 0u; i < PLACES; i++) held[i] = i < shown ? list[i].serial : 0u;
    return ui_gpu_blocks(g, list, shown, q, n * 5u, t, n * 2u, s, n * 2u, r, n * 4u, (const uint8_t *)text, text_len);
}

// The frame with its rows written among its own instances, as the macOS host gets it.
typedef struct { QuadInst quads[N + PLACES * 5u]; TextRun runs[RUNS + PLACES * 4u]; StrokeInst strokes[8u + PLACES * 2u]; TriInst tris[8u + PLACES * 2u]; } Flat;
static Flat flat;
static uint64_t draw_flat(UiGpu *g, const Scene *from, uint32_t shown) {
    memcpy(flat.quads, from->quads, sizeof(from->quads)); memcpy(flat.runs, from->runs, sizeof(from->runs));
    memcpy(flat.strokes, from->strokes, sizeof(from->strokes)); memcpy(flat.tris, from->tris, sizeof(from->tris));
    for (uint32_t i = 0u; i < shown; i++) {
        const Place *p = &places[i];
        const Row *row = &rows[p->row];
        for (uint32_t k = 0u; k < 5u; k++) {
            QuadInst v = row->quads[k];
            v.rect[0] += p->x; v.rect[1] += p->y;
            v.flags += p->band << UI_FLAG_DRAW_BAND_SHIFT;
            v.flags |= p->overlay ? UI_FLAG_OVERLAY : 0u;
            // A clip with round corners is named, another written out, as the encoder does.
            const ClipRect *clip = p->clip != UI_NO_CLIP ? &from->clips[p->clip] : NULL;
            if (clip && clip->radii[0] > 0.0f) v.flags |= UI_FLAG_CLIP_INDEX | p->clip << 16u;
            else if (clip) v.clip = clip->rect;
            flat.quads[N + i * 5u + k] = v;
        }
        for (uint32_t k = 0u; k < 2u; k++) {
            TriInst v = row->tris[k];
            v.a += (blood_f32x2){ p->x, p->y }; v.b += (blood_f32x2){ p->x, p->y }; v.c += (blood_f32x2){ p->x, p->y };
            v.meta[0] = p->clip;
            v.meta[1] += p->band << UI_TRI_BAND_SHIFT;
            v.meta[1] |= p->overlay ? UI_FLAG_OVERLAY : 0u;
            flat.tris[8u + i * 2u + k] = v;
            StrokeInst s = row->strokes[k];
            s.ctrl[0] += p->x; s.ctrl[1] += p->y;
            if (s.meta[3] != 2u) { s.ctrl[2] += p->x; s.ctrl[3] += p->y; s.end_w[0] += p->x; s.end_w[1] += p->y; }
            s.meta[0] = p->clip;
            s.meta[2] += p->band << UI_STROKE_BAND_SHIFT;
            s.meta[2] |= p->overlay ? UI_STROKE_OVERLAY : 0u;
            flat.strokes[8u + i * 2u + k] = s;
        }
        for (uint32_t k = 0u; k < 4u; k++) {
            TextRun v = row->runs[k];
            uint32_t band = ui_run_band(&v) + p->band;
            float origin = p->x;
            v.rect[0] += p->x; v.rect[1] += p->y;
            memcpy(&v.clip, &p->clip, 4u);
            memcpy((uint8_t *)&v.clip + 4, &band, 4u);
            memcpy((uint8_t *)&v.clip + 12, &origin, 4u);
            v.align |= p->overlay ? UI_RUN_OVERLAY : 0u;
            flat.runs[RUNS + i * 4u + k] = v;
        }
    }
    static ImageInst images[4];
    static ClipRect clips[8];
    memcpy(images, from->images, sizeof(images));
    memcpy(clips, from->clips, sizeof(clips));
    return ui_gpu_render_scene(g, flat.tris, 8u + shown * 2u, flat.quads, N + shown * 5u, flat.runs, RUNS + shown * 4u, (const uint8_t *)text, text_len,
        flat.strokes, 8u + shown * 2u, images, 4u, clips, 8u, 0.0f);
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

    for (uint32_t i = 0; i < ROWS; i++) new_row(&rows[i]);
    for (uint32_t i = 0; i < PLACES; i++) new_place(&places[i]);

    // 'a' draws what changed, 'b' everything, 'c' everything without blocks.
    UiGpu *a = ui_gpu_create(NULL, W, H, 1.0f), *b = ui_gpu_create(NULL, W, H, 1.0f), *c = ui_gpu_create(NULL, W, H, 1.0f);
    if (!a || !b || !c) {
        printf("render: no GPU to draw on; blood/app/setup.sh installs a software Vulkan driver\n");
        return 1;
    }
    check_small(a);
    new_picture(a, b, c, 1u);
    new_picture(a, b, c, 2u);
    uint32_t partial = 0u, still = 0u;
    for (uint32_t frame = 0; frame < FRAMES; frame++) {
        uint32_t changes = frame % 7u == 0u ? 0u : 1u + below(3u);
        for (uint32_t i = 0; i < changes; i++) {
            switch (below(18u)) {
                case 0u: case 1u: case 2u: new_quad(&now.quads[below(N)]); break;
                case 3u: new_image(&now.images[below(4u)]); break;
                case 4u: new_stroke(&now.strokes[below(8u)]); break;
                case 5u: new_tri(&now.tris[below(8u)]); break;
                case 6u: if (below(8u) == 0u) new_clip(&now.clips[below(8u)]); else if (below(8u) == 0u) new_picture(a, b, c, 1u + below(2u)); break;
                case 7u: { uint32_t x = below(N), y = below(N); QuadInst q = now.quads[x]; now.quads[x] = now.quads[y]; now.quads[y] = q; break; }
                case 8u: case 9u: new_row(&rows[below(ROWS)]); break;
                case 10u: case 11u: new_place(&places[below(PLACES)]); break;
                // The rows scroll.
                case 12u: for (uint32_t k = 0u; k < PLACES; k++) places[k].y += 12.0f; break;
                case 13u: { Place first = places[0]; memmove(places, places + 1, sizeof(places) - sizeof(first)); places[PLACES - 1u] = first; break; }
                default: new_run(&now.runs[below(RUNS)]); break;
            }
        }
        float scale = (float[]){ 1.0f, 1.5f, 2.0f }[frame * 3u / FRAMES];
        bool clear = frame / 100u % 2u == 1u;
        ui_gpu_resize(a, W, H, scale);
        ui_gpu_resize(b, W, H, scale);
        ui_gpu_resize(c, W, H, scale);
        ui_gpu_set_transparent(a, clear);
        ui_gpu_set_transparent(b, clear);
        ui_gpu_set_transparent(c, clear);
        ui_damage_forget(&b->damage);
        b->kept = false;
        uint32_t before = a->frame_ix;
        whole_now = now;
        uint32_t shown = PLACES - frame / 150u % 3u;
        if (!send_rows(a, shown, false) || !send_rows(b, shown, true)) { printf("render: frame %u: the rows were not taken\n", frame); return 1; }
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
        if (frame % 3u != 0u) continue;
        ui_damage_forget(&c->damage);
        c->kept = false;
        if (!draw_flat(c, &now, shown) || read_into(c, kept) != n) { printf("render: frame %u was not drawn without rows\n", frame); return 1; }
        if (memcmp(kept, whole, (size_t)n * 4u) != 0) {
            uint32_t i = 0u, w = a->px_w;
            while (kept[i] == whole[i]) i++;
            printf("render: frame %u at scale %.1f: pixel %u,%u is %08x with rows, written out %08x\n", frame, (double)scale, i % w, i / w, whole[i], kept[i]);
            return 1;
        }
    }
    check(partial > FRAMES / 3u, "few frames were drawn in part", partial);
    check(still >= FRAMES / 7u - 20u, "frames like the last one were drawn again", still);

    ui_gpu_destroy(a);
    ui_gpu_destroy(b);
    ui_gpu_destroy(c);
    if (!failed) printf("render: %u random frames, %u drawn in part and %u not at all, each as if drawn whole\n", FRAMES, partial, still);
    return failed;
}
