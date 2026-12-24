// HarfBuzz + FreeType + Fontconfig text for ui on Linux (pkg/ui/linux/text_linux.c): TextRuns
// shaped into 32-byte GlyphInst against one R8 2048x2048 atlas in 4 subpixel bins, the same
// instances, clip rects and layout rules metal_mac.m makes with CoreText (single lines centred on
// their rect with an ellipsis when they overflow it, and runs taller than 2.2 lines wrapped at
// 1.0 times the face's line height with no paragraph spacing).
#define _POSIX_C_SOURCE 200809L
#include "ui_linux.h"
#include "../ui_ime.h"
#include "../ui_clips.h"
#if UI_LINUX_HAS_TEXT
UI_LINUX_DEP_LIB("harfbuzz");
UI_LINUX_DEP_LIB("fontconfig");
UI_LINUX_DEP_LIB("freetype");
#include <math.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <fontconfig/fontconfig.h>
#include <ft2build.h>
#include FT_FREETYPE_H
#include FT_TRUETYPE_TABLES_H
#include FT_COLOR_H
#include FT_MULTIPLE_MASTERS_H
#include FT_OUTLINE_H
#include <hb.h>
#include <hb-ft.h>
#include <hb-ot.h>
#include "text_data.h"

#define FONT_CACHE   96u
// The glyph map is open-addressed; GLYPH_BITS sizes it, a power of two.
#define GLYPH_BITS   14u
#define GLYPH_CAP    (1u << GLYPH_BITS)
#define SHAPE_CAP    4096u
#define MAX_LINES    64u
#define PATH_CAP     1024u
#define GLYPH_MAX_PX 256u
// Termy: fallback faces take the slots after the last registrable one, one per font file that had a
// character no other face had.
#define MORE_SLOT      UI_FACE_SLOTS
#define MORE_FALLBACKS 160u
// Termy: the families after the first of a face's list, and fonts registered from memory.
#define CHAIN_MAX      12u
// Termy: the families looked in after a face's own list (COMMON_FAMILIES), and "not looked for yet".
#define COMMON_MAX     11u
#define COMMON_MATH    7u
#define FC_ANSWERS     128u
#define NO_SLOT        0xFFFFu
#define MEM_FONTS      8u
#define FACE_ITALIC    4u
#define FALLBACK_MAP   4096u

// Where a face slot's glyphs come from: a font file and the face inside it.
typedef struct {
    char path[PATH_CAP];
    int  index;
    bool set;
    // Termy: the font's bytes when it has no file, a slant for a family without an italic, and
    // where a variable font's axes stand (Fontconfig's "wght=700,wdth=100").
    const uint8_t *data;
    uint64_t       data_len;
    bool           skew;
    char           axes[96];
} FaceFile;

// Termy: a font registered from memory, found by its family name ahead of the installed ones.
typedef struct {
    const uint8_t *data;
    uint64_t       len;
    int            index;
    char           family[128];
    bool           bold, italic;
} MemFont;
static MemFont  g_mem_fonts[MEM_FONTS];
static uint32_t g_mem_font_n;
static pthread_mutex_t g_mem_font_mu = PTHREAD_MUTEX_INITIALIZER;

// One face at one pixel size. key is (slot << 16) | (pixel size in quarter pixels).
typedef struct {
    uint32_t   key;
    FT_Face    ft;
    hb_font_t *hb;
    float      ascent_px;
    float      descent_px;
    float      line_px;
    float      cap_px;
    uint64_t   last_use;
    bool       used;
    // Termy: a colour bitmap face has one size; its strike is scaled by this to the size asked for.
    float      strike;
    uint32_t   ascii[128];
    // Termy: how its glyphs load, as Rune hints on Linux (load_flags_for), and its slant.
    int32_t    load;
    bool       skew;
    // Termy: pixels in one unit of a shaped position.
    float      unit;
} SizedFont;

typedef struct {
    uint64_t key;
    uint16_t x, y, w, h;
    int16_t  bx, by;
    bool     used;
    bool     color;
} GlyphEntry;

// Termy: which slot draws a character a face lacks.
typedef struct {
    uint64_t key;
    uint16_t slot;
    bool     used;
} FallbackEntry;

// Termy: a stretch of text drawn from one face.
typedef struct {
    uint32_t from, to;
    uint32_t slot;
} FaceItem;

// One shaped glyph: its id in its face (fallback slot fb, or the run's own face when 0), its advance and offsets in pixels.
typedef struct {
    uint32_t gid;
    uint32_t cluster;
    float    adv, dx, dy;
    uint16_t fb;
} Shaped;

struct UiText {
    FT_Library   ft;
    float        scale;
    FaceFile     faces[UI_FACE_SLOTS];
    // Termy: the host's own faces that were looked up (host_face).
    bool         host_asked[UI_FACE_USER];
    FaceFile     more[MORE_FALLBACKS];
    uint32_t     more_n;
    // Termy: per face slot, its family list, and the list's other families as slots of 'more', looked
    // up when a character first needs them: a query to Fontconfig takes a third of a millisecond.
    char        *spec[UI_FACE_SLOTS];
    uint16_t     chain[UI_FACE_SLOTS][CHAIN_MAX];
    bool         chain_ready[UI_FACE_SLOTS];
    // Termy: the weight and slant (weight | FACE_ITALIC) each slot was registered with, and per such
    // style the slots of the common families, NO_SLOT until a character needs one (common_slot).
    uint8_t      face_style[UI_FACE_SLOTS];
    uint16_t     common[8][COMMON_MAX];
    uint16_t     emoji_slot;
    FaceItem     items[SHAPE_CAP];
    // Termy: the emoji and math fonts the shaped line asked for by name, 0 for none (line_baseline).
    uint32_t     routed[2];
    FallbackEntry fallback_map[FALLBACK_MAP];
    // Termy: colour glyphs, straight-alpha sRGB, in their own atlas.
    uint8_t     *color_atlas;
    uint32_t     color_x, color_y, color_h;
    uint32_t     color_dirty_y0, color_dirty_y1;
    SizedFont    fonts[FONT_CACHE];
    uint64_t     clock;
    GlyphEntry   glyphs[GLYPH_CAP];
    uint8_t     *atlas;
    uint32_t     shelf_x, shelf_y, shelf_h;
    uint32_t     dirty_y0, dirty_y1;
    // Set when a glyph did not fit: the next frame starts the atlas over before it shapes.
    bool         atlas_full;
    // Termy: how often the atlases started over.
    uint64_t     epoch;
    hb_buffer_t *buf;
    Shaped       shaped[SHAPE_CAP];
};

static float srgb_to_lin(uint8_t c) {
    float s = (float)c / 255.0f;
    return s <= 0.04045f ? s / 12.92f : powf((s + 0.055f) / 1.055f, 2.4f);
}

// The Fontconfig weight of system weight w (0 regular, 1 medium, 2 semibold, 3 bold).
static int fc_weight(uint32_t w) {
    return w == 0 ? FC_WEIGHT_REGULAR : (w == 1 ? FC_WEIGHT_MEDIUM : (w == 2 ? FC_WEIGHT_SEMIBOLD : FC_WEIGHT_BOLD));
}

static bool name_matches(FcPattern *m, const char *object, const char *want) {
    FcChar8 *got = NULL;
    for (int i = 0; FcPatternGetString(m, object, i, &got) == FcResultMatch; i++) {
        if (got && strcasecmp((const char *)got, want) == 0) return true;
    }
    return false;
}

// The file Fontconfig answers for 'name' (a family, or a PostScript name when 'object' is
// FC_POSTSCRIPT_NAME) at 'weight'. 'named' is whether that face's own name is 'name': Fontconfig
// always answers something, and a substitute would otherwise pass for the family asked.
// Termy: upright or italic; a family without an italic is slanted, as Rune does.
static bool fc_ask(const char *object, const char *name, int weight, bool italic, FaceFile *out, bool *named) {
    FcPattern *pat = FcPatternCreate();
    if (!pat) return false;
    FcPatternAddString(pat, object, (const FcChar8 *)name);
    if (object[0] != 'p') {
        FcPatternAddInteger(pat, FC_WEIGHT, weight);
        FcPatternAddInteger(pat, FC_SLANT, italic ? FC_SLANT_ITALIC : FC_SLANT_ROMAN);
    }
    FcConfigSubstitute(NULL, pat, FcMatchPattern);
    FcDefaultSubstitute(pat);
    FcResult res = FcResultNoMatch;
    FcPattern *m = FcFontMatch(NULL, pat, &res);
    bool ok = false;
    if (m) {
        FcChar8 *file = NULL, *axes = NULL;
        int index = 0, slant = FC_SLANT_ROMAN;
        if (FcPatternGetString(m, FC_FILE, 0, &file) == FcResultMatch && file) {
            *named = name_matches(m, object, name);
            if (FcPatternGetInteger(m, FC_INDEX, 0, &index) != FcResultMatch) index = 0;
            *out = (FaceFile){ .index = index, .set = true };
            snprintf(out->path, sizeof(out->path), "%s", (const char *)file);
            if (FcPatternGetString(m, FC_FONT_VARIATIONS, 0, &axes) == FcResultMatch && axes) {
                snprintf(out->axes, sizeof(out->axes), "%s", (const char *)axes);
                out->index = index & 0xFFFF;
            }
            (void)FcPatternGetInteger(m, FC_SLANT, 0, &slant);
            // Where Fontconfig slants such a font itself (90-synthetic.conf) it says so with a matrix.
            FcMatrix *leans = NULL;
            out->skew = italic && (slant == FC_SLANT_ROMAN || (FcPatternGetMatrix(m, FC_MATRIX, 0, &leans) == FcResultMatch && leans && leans->xy != 0.0));
            ok = true;
        }
        FcPatternDestroy(m);
    }
    FcPatternDestroy(pat);
    return ok;
}

// Termy: starts Fontconfig, once. It reads its configuration for several milliseconds, so
// ui_text_warm does it on a thread, and whoever needs a font first waits here.
static bool g_fc_started;
static void fc_start(void) { g_fc_started = FcInit(); }
static bool fc_ready(void) {
    static pthread_once_t once = PTHREAD_ONCE_INIT;
    pthread_once(&once, fc_start);
    return g_fc_started;
}

// Termy: fc_ask, asked once a process: its answer holds until Fontconfig is started again, and every
// window and style asks for the same few families, at a fifth of a millisecond or more each.
// With 'exact', only a face of that very name counts.
static bool fc_find(const char *object, const char *name, int weight, bool italic, bool exact, FaceFile *out) {
    static struct { char object, name[64]; int weight; bool italic, named, ok; FaceFile found; } kept[FC_ANSWERS];
    static uint32_t kept_n;
    static pthread_mutex_t mu = PTHREAD_MUTEX_INITIALIZER;
    FaceFile fresh = { .set = false };
    bool named = false;
    if (!fc_ready()) return false;
    // A PostScript name is one face's: it says the weight itself (fc_ask).
    if (object[0] == 'p') weight = 0;
    if (strlen(name) >= sizeof(kept[0].name)) {
        if (!fc_ask(object, name, weight, italic, &fresh, &named) || (exact && !named)) return false;
        *out = fresh;
        return true;
    }
    pthread_mutex_lock(&mu);
    uint32_t i = 0;
    while (i < kept_n && !(kept[i].object == object[0] && kept[i].weight == weight && kept[i].italic == italic && strcmp(kept[i].name, name) == 0)) i++;
    bool ok = i < kept_n ? kept[i].ok : fc_ask(object, name, weight, italic, &fresh, &named);
    if (i < kept_n) {
        fresh = kept[i].found;
        named = kept[i].named;
    } else if (kept_n < FC_ANSWERS) {
        kept[i].object = object[0];
        kept[i].weight = weight;
        kept[i].italic = italic;
        kept[i].named = named;
        kept[i].ok = ok;
        kept[i].found = fresh;
        memcpy(kept[i].name, name, strlen(name) + 1u);
        kept_n++;
    }
    pthread_mutex_unlock(&mu);
    ok = ok && (named || !exact);
    if (ok) *out = fresh;
    return ok;
}

// Termy: opens the face 'ff' names, a variable font at the axes Fontconfig chose.
static FT_Face open_face(FT_Library ft, const FaceFile *ff) {
    FT_Face face = NULL;
    FT_Error err = ff->data
        ? FT_New_Memory_Face(ft, ff->data, (FT_Long)ff->data_len, ff->index, &face)
        : FT_New_Face(ft, ff->path, ff->index, &face);
    if (err) return NULL;
    FT_MM_Var *mm = NULL;
    if (ff->axes[0] && FT_HAS_MULTIPLE_MASTERS(face) && FT_Get_MM_Var(face, &mm) == 0 && mm) {
        FT_Fixed at[16];
        FT_UInt n = mm->num_axis < 16u ? mm->num_axis : 16u;
        for (FT_UInt i = 0; i < n; i++) {
            FT_ULong tag = mm->axis[i].tag;
            char name[6] = { (char)(tag >> 24), (char)(tag >> 16), (char)(tag >> 8), (char)tag, '=', 0 };
            const char *found = strstr(ff->axes, name);
            at[i] = found ? (FT_Fixed)(strtod(found + 5, NULL) * 65536.0) : mm->axis[i].def;
        }
        (void)FT_Set_Var_Design_Coordinates(face, n, at);
        FT_Done_MM_Var(ft, mm);
    }
    return face;
}

// Termy: the registered memory font of family 'name', the nearest to the weight and slant asked.
static bool mem_find(const char *name, bool bold, bool italic, FaceFile *out) {
    int best = -1, best_score = -1;
    pthread_mutex_lock(&g_mem_font_mu);
    for (uint32_t i = 0; i < g_mem_font_n; i++) {
        const MemFont *f = &g_mem_fonts[i];
        if (strcasecmp(f->family, name) != 0) continue;
        int score = (f->bold == bold ? 1 : 0) + (f->italic == italic ? 2 : 0);
        if (score > best_score) { best = (int)i; best_score = score; }
    }
    if (best >= 0) {
        const MemFont *f = &g_mem_fonts[best];
        *out = (FaceFile){ .index = f->index, .set = true, .data = f->data, .data_len = f->len, .skew = italic && !f->italic };
    }
    pthread_mutex_unlock(&g_mem_font_mu);
    return best >= 0;
}

// Termy: makes the font in 'data' known by its family name to every window. The bytes are used in
// place, so they stay valid for the life of the process.
uint64_t blood_ui_add_font(const uint8_t *data, uint64_t len) {
    if (!data || len == 0u || len > 0x7FFFFFFFu) return 0u;
    FT_Library ft = NULL;
    FT_Face face = NULL;
    if (FT_Init_FreeType(&ft) != 0) return 0u;
    uint64_t ok = 0u;
    if (FT_New_Memory_Face(ft, data, (FT_Long)len, 0, &face) == 0) {
        pthread_mutex_lock(&g_mem_font_mu);
        if (face->family_name && g_mem_font_n < MEM_FONTS) {
            MemFont *f = &g_mem_fonts[g_mem_font_n];
            *f = (MemFont){ .data = data, .len = len,
                .bold = (face->style_flags & FT_STYLE_FLAG_BOLD) != 0, .italic = (face->style_flags & FT_STYLE_FLAG_ITALIC) != 0 };
            snprintf(f->family, sizeof(f->family), "%s", face->family_name);
            g_mem_font_n++;
            ok = 1u;
        }
        pthread_mutex_unlock(&g_mem_font_mu);
        FT_Done_Face(face);
    }
    FT_Done_FreeType(ft);
    return ok;
}

static void forget_glyphs(UiText *t) {
    memset(t->glyphs, 0, sizeof(t->glyphs));
    // Termy: only the rows in use, so the rest of the atlas never takes memory.
    uint32_t used = t->shelf_y + t->shelf_h < UI_ATLAS_DIM ? t->shelf_y + t->shelf_h : UI_ATLAS_DIM;
    memset(t->atlas, 0, (size_t)used * UI_ATLAS_DIM);
    t->shelf_x = 1; t->shelf_y = 1; t->shelf_h = 0;
    t->dirty_y0 = 0; t->dirty_y1 = used;
    t->epoch++;
    t->color_x = 1; t->color_y = 1; t->color_h = 0;
    t->atlas_full = false;
}

static void drop_font(SizedFont *f) {
    if (f->hb) hb_font_destroy(f->hb);
    if (f->ft) FT_Done_Face(f->ft);
    memset(f, 0, sizeof(*f));
}

// Termy: one of the host's own faces, looked up when something is first drawn with it.
static void host_face(UiText *t, uint32_t slot) {
    if (slot >= UI_FACE_USER || t->host_asked[slot]) return;
    t->host_asked[slot] = true;
    bool mono = slot == UI_FACE_MONO || slot == UI_FACE_TABULAR_MONO;
    if (slot < UI_FACE_MONO) fc_find(FC_FAMILY, "sans-serif", fc_weight(slot), false, false, &t->faces[slot]);
    else if (mono) fc_find(FC_FAMILY, "monospace", FC_WEIGHT_REGULAR, false, false, &t->faces[slot]);
    else if (slot == UI_FACE_LIGHT) fc_find(FC_FAMILY, "sans-serif", FC_WEIGHT_LIGHT, false, false, &t->faces[slot]);
}

UiText *ui_text_create(float scale) {
    UiText *t = calloc(1, sizeof(UiText));
    if (!t) return NULL;
    t->atlas = calloc((size_t)UI_ATLAS_DIM * UI_ATLAS_DIM, 1);
    t->buf = hb_buffer_create();
    t->color_dirty_y0 = UI_COLOR_ATLAS_DIM;
    t->emoji_slot = NO_SLOT;
    memset(t->common, 0xFF, sizeof(t->common));
    if (!t->atlas || !hb_buffer_allocation_successful(t->buf) || FT_Init_FreeType(&t->ft) != 0) {
        ui_text_destroy(t);
        return NULL;
    }
    t->scale = (isfinite(scale) && scale >= 0.25f) ? scale : 1.0f;
    for (uint32_t w = 0; w < 4; w++) t->face_style[w] = (uint8_t)w;
    host_face(t, 0u);
    if (!t->faces[0].set) {
        fprintf(stderr, "ui text: Fontconfig found no sans-serif face\n");
        ui_text_destroy(t);
        return NULL;
    }
    forget_glyphs(t);
    return t;
}

void ui_text_destroy(UiText *t) {
    if (!t) return;
    for (uint32_t i = 0; i < FONT_CACHE; i++) {
        if (t->fonts[i].used) drop_font(&t->fonts[i]);
    }
    if (t->buf) hb_buffer_destroy(t->buf);
    free(t->color_atlas);
    for (uint32_t i = 0; i < UI_FACE_SLOTS; i++) free(t->spec[i]);
    if (t->ft) FT_Done_FreeType(t->ft);
    free(t->atlas);
    free(t);
}

void ui_text_set_scale(UiText *t, float scale) {
    if (!t || !isfinite(scale) || scale < 0.25f || scale == t->scale) return;
    // Faces are sized in pixels, and glyphs rasterized at the old scale would draw at the wrong size.
    t->scale = scale;
    for (uint32_t i = 0; i < FONT_CACHE; i++) {
        if (t->fonts[i].used) drop_font(&t->fonts[i]);
    }
    t->atlas_full = true;
}

void ui_text_begin_frame(UiText *t) {
    if (t && t->atlas_full) forget_glyphs(t);
}

// Termy: the slot in 'more' of 'found', added when no slot has it; 0 when there is no room.
static uint16_t more_slot(UiText *t, const FaceFile *found) {
    uint32_t i = 0;
    while (i < t->more_n && !(t->more[i].data == found->data && t->more[i].index == found->index && t->more[i].skew == found->skew &&
                              strcmp(t->more[i].path, found->path) == 0 && strcmp(t->more[i].axes, found->axes) == 0)) i++;
    if (i == MORE_FALLBACKS) return 0u;
    if (i == t->more_n) {
        t->more[i] = *found;
        t->more_n++;
    }
    return (uint16_t)(MORE_SLOT + i);
}

// Termy: one name of a family list. CSS's generic names mean what Fontconfig makes of them.
static bool find_family(UiText *t, const char *name, bool quoted, uint32_t weight, bool italic, FaceFile *out) {
    if (strchr(name, '/')) {
        // A spec with a slash is a font file; it counts only when FreeType opens a face in it.
        if (!t) return false; // ahead of the window (warm_run)
        FaceFile file = { .set = true, .skew = false };
        snprintf(file.path, sizeof(file.path), "%s", name);
        FT_Face probe = open_face(t->ft, &file);
        if (!probe) return false;
        FT_Done_Face(probe);
        *out = file;
        return true;
    }
    int w = fc_weight(weight > 3u ? 3u : weight);
    if (!quoted) {
        bool mono = strcasecmp(name, "ui-monospace") == 0 || strcasecmp(name, "monospace") == 0;
        bool sans = strcasecmp(name, "system-ui") == 0 || strcasecmp(name, "sans-serif") == 0;
        if (mono || sans) return fc_find(FC_FAMILY, mono ? "monospace" : "sans-serif", w, italic, false, out);
    }
    return mem_find(name, weight >= 2u, italic, out) || fc_find(FC_FAMILY, name, w, italic, true, out) ||
           fc_find(FC_POSTSCRIPT_NAME, name, w, false, true, out);
}

// Termy: the families of a CSS list that are installed: the first into 'first' and, when 'chain' is
// given, the others into it as slots of 'more'. Without 'chain' the search ends at the first.
static bool find_families(UiText *t, const char *spec, uint32_t weight, bool italic, FaceFile *first, uint16_t *chain) {
    size_t len = strlen(spec);
    uint32_t chain_n = 0;
    *first = (FaceFile){ .set = false };
    for (size_t at = 0; at < len;) {
        char name[PATH_CAP], quote = 0;
        size_t n = 0;
        bool quoted = false;
        for (; at < len && (quote || spec[at] != ','); at++) {
            char c = spec[at];
            if (quote ? c == quote : (c == '"' || c == '\'')) { quoted = true; quote = quote ? 0 : c; continue; }
            if (n == 0 && c == ' ' && !quote) continue;
            name[n++] = c;
        }
        at++;
        while (n > 0 && name[n - 1] == ' ') n--;
        name[n] = 0;
        // Rune's ui-monospace is Fontconfig's monospace, then these.
        static const char *const monos[] = { "DejaVu Sans Mono", "Liberation Mono", "Noto Sans Mono", "Ubuntu Mono" };
        bool ui_mono = !quoted && strcasecmp(name, "ui-monospace") == 0;
        for (size_t i = 0; n > 0 && i < (ui_mono ? 5u : 1u); i++) {
            FaceFile one = { .set = false };
            if (!(i == 0 ? find_family(t, name, quoted, weight, italic, &one) : find_family(t, monos[i - 1u], true, weight, italic, &one))) continue;
            if (!first->set) *first = one;
            else if (chain_n < CHAIN_MAX && (chain[chain_n] = more_slot(t, &one)) != 0u) chain_n++;
            if (!chain) return true;
        }
    }
    return first->set;
}

static void *warm_run(void *arg) {
    char *spec = arg;
    FaceFile found;
    if (!spec) fc_find(FC_FAMILY, "sans-serif", FC_WEIGHT_REGULAR, false, false, &found);
    for (uint32_t i = 0; spec && i < 4u; i++) (void)find_families(NULL, spec, (i & 1u) ? 3u : 0u, (i & 2u) != 0u, &found, NULL);
    free(spec);
    return NULL;
}

void ui_text_warm(const uint8_t *spec, uint64_t len) {
    char *kept = spec && len < PATH_CAP ? strndup((const char *)spec, (size_t)len) : NULL;
    pthread_t th;
    if ((spec && !kept) || pthread_create(&th, NULL, warm_run, kept) != 0) free(kept);
    else pthread_detach(th);
}

// Termy: 'spec' is a CSS family list. The first family there is becomes the face, and the others
// are where a character it lacks is looked for (chain_slots), before Fontconfig is asked.
bool ui_text_register_face(UiText *t, uint32_t face, const uint8_t *spec, uint64_t spec_len, uint32_t weight) {
    if (!t || face < UI_FACE_USER || face >= UI_FACE_SLOTS || !spec || spec_len == 0 || spec_len >= PATH_CAP) return false;
    if (memchr(spec, 0, (size_t)spec_len) != NULL) return false;
    char *kept = strndup((const char *)spec, (size_t)spec_len);
    if (!kept) return false;
    bool italic = (weight & FACE_ITALIC) != 0u;
    weight &= 3u;
    FaceFile found;
    (void)find_families(t, kept, weight, italic, &found, NULL);
    // Whatever the slot held before, no glyph or sized face made from it is used again.
    for (uint32_t i = 0; i < FONT_CACHE; i++) {
        if (t->fonts[i].used && (t->fonts[i].key >> 16) == face) drop_font(&t->fonts[i]);
    }
    t->atlas_full = true;
    t->faces[face] = found;
    free(t->spec[face]);
    t->spec[face] = kept;
    t->chain_ready[face] = false;
    memset(t->chain[face], 0, sizeof(t->chain[face]));
    t->face_style[face] = (uint8_t)(weight | (italic ? FACE_ITALIC : 0u));
    memset(t->fallback_map, 0, sizeof(t->fallback_map));
    return found.set;
}

// Termy: the other families of a face's list, a 0 after the last.
static const uint16_t *chain_slots(UiText *t, uint32_t face) {
    if (!t->chain_ready[face]) {
        t->chain_ready[face] = true;
        FaceFile first;
        if (t->spec[face]) (void)find_families(t, t->spec[face], t->face_style[face] & 3u, (t->face_style[face] & FACE_ITALIC) != 0u, &first, t->chain[face]);
    }
    return t->chain[face];
}

// Termy: the big-endian numbers of a font's table, 'len' of them bytes read into 'buf'.
static uint32_t table_bytes(FT_Face face, FT_ULong tag, uint8_t *buf, uint32_t cap) {
    FT_ULong len = 0;
    if (FT_Load_Sfnt_Table(face, tag, 0, NULL, &len) != 0 || len == 0u) return 0u;
    if (len > cap) len = cap;
    return FT_Load_Sfnt_Table(face, tag, 0, buf, &len) == 0 ? (uint32_t)len : 0u;
}

// Termy: Rune's choice of hinting off macOS (raster/windfoil.rs find_outline): the design outline,
// but the font's own instructions where its 'gasp' asks for them, and for CJK up to 24 px.
static int32_t load_flags_for(FT_Face face, float ppem) {
    if (FT_HAS_COLOR(face)) return FT_LOAD_DEFAULT | FT_LOAD_COLOR;
    const TT_OS2 *os2 = (const TT_OS2 *)FT_Get_Sfnt_Table(face, FT_SFNT_OS2);
    if (os2 && (os2->ulUnicodeRange2 & (1u << 17 | 1u << 24 | 1u << 27)) != 0u) {
        return ppem <= 24.0f ? (FT_LOAD_NO_AUTOHINT | FT_LOAD_NO_BITMAP) : (FT_LOAD_NO_HINTING | FT_LOAD_NO_BITMAP);
    }
    FT_ULong len = 0;
    if (FT_Load_Sfnt_Table(face, FT_MAKE_TAG('f', 'p', 'g', 'm'), 0, NULL, &len) != 0 || len == 0u) return FT_LOAD_NO_HINTING | FT_LOAD_NO_BITMAP;
    uint8_t gasp[256];
    uint32_t n = table_bytes(face, FT_MAKE_TAG('g', 'a', 's', 'p'), gasp, sizeof(gasp));
    bool fits = true;
    uint32_t size = (uint32_t)roundf(ppem);
    for (uint32_t i = 4; n >= 4u && i + 4u <= n && i < 4u + 4u * ((uint32_t)gasp[2] << 8 | gasp[3]); i += 4u) {
        if (size <= ((uint32_t)gasp[i] << 8 | gasp[i + 1u])) { fits = (gasp[i + 3u] & 5u) != 0u; break; }
    }
    return (fits ? FT_LOAD_NO_AUTOHINT : FT_LOAD_NO_HINTING) | FT_LOAD_NO_BITMAP;
}

// A size in sixteenths of a point as quarter pixels, 0 for the invalid/non-positive sentinel: draw
// nothing, never clamp up to 6 pt.
static uint32_t px_of(const UiText *t, uint16_t size_milli) {
    if (size_milli == 0u) return 0u;
    float pt = (float)size_milli / 16.0f;
    if (pt < 6.0f) pt = 6.0f;
    float q4 = roundf(pt * t->scale * 4.0f);
    return q4 < 24.0f ? 24u : (q4 > 65535.0f ? 65535u : (uint32_t)q4);
}

// Slot 'slot' at 'px_q4' quarter pixels, made on first use and kept in a small LRU; a slot nobody
// filled is the regular sans.
static SizedFont *get_font(UiText *t, uint32_t slot, uint32_t px_q4) {
    if (!t || px_q4 == 0u) return NULL;
    const FaceFile *ff;
    if (slot >= MORE_SLOT && slot - MORE_SLOT < t->more_n) {
        ff = &t->more[slot - MORE_SLOT];
    } else {
        host_face(t, slot);
        if (slot >= UI_FACE_SLOTS || !t->faces[slot].set) slot = 0;
        ff = &t->faces[slot];
    }
    uint32_t key = (slot << 16) | px_q4;
    uint32_t free_ix = FONT_CACHE, cold = FONT_CACHE;
    for (uint32_t i = 0; i < FONT_CACHE; i++) {
        SizedFont *f = &t->fonts[i];
        if (f->used && f->key == key) {
            f->last_use = ++t->clock;
            return f;
        }
        if (!f->used) {
            if (free_ix == FONT_CACHE) free_ix = i;
        } else if (cold == FONT_CACHE || f->last_use < t->fonts[cold].last_use) {
            cold = i;
        }
    }
    // Evicting a sized face leaves the atlas alone: a raster stays keyed by slot, size and glyph,
    // and the face made again for that key is the same face.
    SizedFont *f = &t->fonts[free_ix < FONT_CACHE ? free_ix : cold];
    if (f->used) drop_font(f);
    FT_Face face = open_face(t->ft, ff);
    if (!face) return NULL;
    float strike = 1.0f;
    if (FT_Set_Char_Size(face, 0, (FT_F26Dot6)(px_q4 * 16u), 72, 72) != 0) {
        if (face->num_fixed_sizes < 1 || FT_Select_Size(face, 0) != 0 || face->available_sizes[0].y_ppem <= 0) {
            FT_Done_Face(face);
            return NULL;
        }
        strike = ((float)px_q4 / 4.0f) / ((float)face->available_sizes[0].y_ppem / 64.0f);
    }
    hb_font_t *hb = hb_ft_font_create_referenced(face);
    if (!hb) {
        FT_Done_Face(face);
        return NULL;
    }
    f->key = key;
    f->ft = face;
    f->hb = hb;
    f->strike = strike;
    f->load = load_flags_for(face, (float)px_q4 / 4.0f);
    f->skew = ff->skew;
    if (FT_HAS_COLOR(face)) hb_ft_font_set_load_flags(hb, FT_LOAD_DEFAULT | FT_LOAD_COLOR);
    f->unit = strike / 64.0f;
    if (FT_IS_SFNT(face)) {
        // Termy: advances straight from the font's tables, a 65536th of a pixel fine; FreeType's
        // are rounded to a 64th, which adds up over a line of cells.
        int fine = (int)(px_q4 * 16384u);
        hb_font_set_scale(hb, fine, fine);
        hb_ot_font_set_funcs(hb);
        f->unit = 1.0f / 65536.0f;
    }
    for (uint32_t c = 32u; c < 127u; c++) f->ascii[c] = FT_Get_Char_Index(face, c);
    f->ascent_px = (float)face->size->metrics.ascender / 64.0f;
    f->descent_px = -(float)face->size->metrics.descender / 64.0f;
    f->line_px = (float)face->size->metrics.height / 64.0f;
    float em = (float)px_q4 / 4.0f;
    const TT_Header *head = FT_Get_Sfnt_Table(face, FT_SFNT_HEAD);
    const TT_HoriHeader *hhea = FT_Get_Sfnt_Table(face, FT_SFNT_HHEA);
    if (FT_IS_SCALABLE(face) && face->units_per_EM > 0u) {
        // Termy: the font's own numbers; FreeType's are already rounded outward.
        float k = em / (float)face->units_per_EM;
        f->ascent_px = (float)face->ascender * k;
        f->descent_px = -(float)face->descender * k;
        f->line_px = (float)face->height * k;
    } else if (head && hhea && head->Units_Per_EM > 0u) {
        // Termy: a colour bitmap face, whose size metrics are those of its one strike.
        float k = em / (float)head->Units_Per_EM;
        f->ascent_px = (float)hhea->Ascender * k;
        f->descent_px = -(float)hhea->Descender * k;
        f->line_px = f->ascent_px + f->descent_px + (float)hhea->Line_Gap * k;
    }
    f->line_px = fmaxf(f->line_px, f->ascent_px + f->descent_px);
    float cap_px = 0.0f;
    const TT_OS2 *os2 = (const TT_OS2 *)FT_Get_Sfnt_Table(face, FT_SFNT_OS2);
    if (os2 && os2->version >= 2u && os2->version != 0xFFFFu && os2->sCapHeight > 0 && face->units_per_EM > 0u) {
        cap_px = (float)FT_MulFix(os2->sCapHeight, face->size->metrics.y_scale) / 64.0f;
    }
    if (!(cap_px > 0.0f)) {
        FT_UInt h_gid = FT_Get_Char_Index(face, 'H');
        if (h_gid != 0u && FT_Load_Glyph(face, h_gid, FT_LOAD_DEFAULT | FT_LOAD_TARGET_LIGHT) == 0) {
            if (face->glyph->metrics.horiBearingY > 0) {
                cap_px = (float)face->glyph->metrics.horiBearingY / 64.0f;
            } else if (face->glyph->metrics.height > 0) {
                cap_px = (float)face->glyph->metrics.height / 64.0f;
            }
        }
    }
    f->cap_px = cap_px > 0.0f ? cap_px : 0.0f;
    f->last_use = ++t->clock;
    f->used = true;
    return f;
}

// Termy: a pixel of FreeType's premultiplied BGRA as straight red, green, blue (0..255) and alpha.
static void color_texel(const FT_Bitmap *bm, uint32_t x, uint32_t y, float out[4]) {
    const uint8_t *px = bm->buffer + (size_t)y * (size_t)bm->pitch + (size_t)x * 4u;
    uint32_t a = px[3];
    for (uint32_t c = 0; c < 3u; c++) out[c] = a ? fminf(roundf((float)px[2u - c] * 255.0f / (float)a), 255.0f) : 0.0f;
    out[3] = (float)a;
}

static uint8_t lin_to_srgb8(float v) {
    v = v <= 0.0031308f ? v * 12.92f : 1.055f * powf(v, 1.0f / 2.4f) - 0.055f;
    return (uint8_t)lroundf(fminf(fmaxf(v, 0.0f), 1.0f) * 255.0f);
}

// Termy: the bitmap's pixels under one of 'w' by 'h' smaller ones, averaged by area in linear light,
// as Rune shrinks a colour glyph (rune-image downsample_area).
static void shrink_texel(const FT_Bitmap *bm, uint32_t x, uint32_t y, uint32_t w, uint32_t h, uint8_t *dst) {
    static float linear[256];
    if (linear[255] == 0.0f) for (uint32_t i = 0; i < 256u; i++) linear[i] = srgb_to_lin((uint8_t)i);
    float x0 = (float)x * (float)bm->width / (float)w, x1 = (float)(x + 1u) * (float)bm->width / (float)w;
    float y0 = (float)y * (float)bm->rows / (float)h, y1 = (float)(y + 1u) * (float)bm->rows / (float)h;
    float sum[4] = { 0.0f, 0.0f, 0.0f, 0.0f };
    for (uint32_t sy = (uint32_t)y0; sy < bm->rows && (float)sy < y1; sy++) {
        float wy = fminf((float)(sy + 1u), y1) - fmaxf((float)sy, y0);
        for (uint32_t sx = (uint32_t)x0; sx < bm->width && (float)sx < x1; sx++) {
            float px[4];
            color_texel(bm, sx, sy, px);
            float k = (fminf((float)(sx + 1u), x1) - fmaxf((float)sx, x0)) * wy * px[3];
            for (uint32_t c = 0; c < 3u; c++) sum[c] += linear[(uint32_t)px[c]] * k;
            sum[3] += k;
        }
    }
    dst[3] = (uint8_t)lroundf(fminf(sum[3] / ((x1 - x0) * (y1 - y0)), 255.0f));
    for (uint32_t c = 0; c < 3u; c++) dst[c] = dst[3] ? lin_to_srgb8(sum[c] / sum[3]) : 0u;
}

// Termy: and as it enlarges one (raster/bitmap.rs bilinear_rgba).
static void grow_texel(const FT_Bitmap *bm, uint32_t x, uint32_t y, uint32_t w, uint32_t h, uint8_t *dst) {
    float fx = fminf(fmaxf(((float)x + 0.5f) * (float)bm->width / (float)w - 0.5f, 0.0f), (float)(bm->width - 1u));
    float fy = fminf(fmaxf(((float)y + 0.5f) * (float)bm->rows / (float)h - 0.5f, 0.0f), (float)(bm->rows - 1u));
    uint32_t x0 = (uint32_t)fx, y0 = (uint32_t)fy;
    float sum[4] = { 0.0f, 0.0f, 0.0f, 0.0f };
    for (uint32_t i = 0; i < 4u; i++) {
        float px[4], kx = fx - (float)x0, ky = fy - (float)y0;
        color_texel(bm, x0 + (i & 1u) < bm->width ? x0 + (i & 1u) : x0, y0 + (i >> 1u) < bm->rows ? y0 + (i >> 1u) : y0, px);
        float k = ((i & 1u) ? kx : 1.0f - kx) * ((i >> 1u) ? ky : 1.0f - ky);
        for (uint32_t c = 0; c < 4u; c++) sum[c] += px[c] * k;
    }
    for (uint32_t c = 0; c < 4u; c++) dst[c] = (uint8_t)(fminf(sum[c], 255.0f) + 0.5f);
}

// Termy: a colour glyph, its bitmap strike brought to the size asked for. Rune cuts the size and the
// place of it down to whole pixels.
static const GlyphEntry *raster_color(UiText *t, SizedFont *f, GlyphEntry *e, uint64_t key) {
    const FT_GlyphSlot gs = f->ft->glyph;
    const FT_Bitmap *bm = &gs->bitmap;
    float k = f->strike;
    uint32_t gw = (uint32_t)((float)bm->width * k), gh = (uint32_t)((float)bm->rows * k);
    if (!t->color_atlas) t->color_atlas = calloc((size_t)UI_COLOR_ATLAS_DIM * UI_COLOR_ATLAS_DIM, 4u);
    if (!t->color_atlas || gw == 0u || gh == 0u || gw > GLYPH_MAX_PX || gh > GLYPH_MAX_PX || bm->pitch < 0) {
        *e = (GlyphEntry){ .key = key, .used = true };
        return e;
    }
    if (t->color_x + gw + 1u >= UI_COLOR_ATLAS_DIM) {
        t->color_x = 1u;
        t->color_y += t->color_h + 1u;
        t->color_h = 0u;
    }
    if (t->color_y + gh + 1u >= UI_COLOR_ATLAS_DIM) {
        t->atlas_full = true;
        return NULL;
    }
    bool shrinks = gw <= bm->width && gh <= bm->rows;
    for (uint32_t y = 0; y < gh; y++) {
        for (uint32_t x = 0; x < gw; x++) {
            uint8_t *dst = t->color_atlas + ((size_t)(t->color_y + y) * UI_COLOR_ATLAS_DIM + t->color_x + x) * 4u;
            if (shrinks) shrink_texel(bm, x, y, gw, gh, dst);
            else grow_texel(bm, x, y, gw, gh, dst);
        }
    }
    *e = (GlyphEntry){
        .key = key,
        .x = (uint16_t)t->color_x, .y = (uint16_t)t->color_y, .w = (uint16_t)gw, .h = (uint16_t)gh,
        .bx = (int16_t)((float)gs->bitmap_left * k), .by = (int16_t)((float)gs->bitmap_top * k),
        .used = true, .color = true,
    };
    if (t->color_y < t->color_dirty_y0) t->color_dirty_y0 = t->color_y;
    if (t->color_y + gh > t->color_dirty_y1) t->color_dirty_y1 = t->color_y + gh;
    t->color_x += gw + 1u;
    if (gh > t->color_h) t->color_h = gh;
    return e;
}

// Termy: FreeType draws a curve as chords that stray up to a sixteenth of a pixel, which thins round
// letters by up to 16 of 255 next to Rune's exact coverage. The slot's outline is drawn again
// FINE times larger, where the error is as much smaller, and averaged into the slot's bitmap.
#define FINE 8
static void refine_glyph(FT_GlyphSlot gs) {
    FT_Bitmap *bm = &gs->bitmap;
    if (bm->pixel_mode != FT_PIXEL_MODE_GRAY || gs->outline.n_points <= 0 || bm->pitch < (int)bm->width) return;
    uint32_t w = bm->width, h = bm->rows;
    if (w == 0u || h == 0u || w > GLYPH_MAX_PX || h > GLYPH_MAX_PX) return;
    uint8_t *big = calloc((size_t)w * h, FINE * FINE);
    if (!big) return;
    FT_Bitmap fine = { .rows = h * FINE, .width = w * FINE, .pitch = (int)(w * FINE), .buffer = big, .num_grays = 256, .pixel_mode = FT_PIXEL_MODE_GRAY };
    FT_Matrix grow = { FINE * 0x10000, 0, 0, FINE * 0x10000 };
    FT_Outline_Transform(&gs->outline, &grow);
    FT_Outline_Translate(&gs->outline, -(FT_Pos)gs->bitmap_left * 64 * FINE, -((FT_Pos)gs->bitmap_top - (FT_Pos)h) * 64 * FINE);
    if (FT_Outline_Get_Bitmap(gs->library, &gs->outline, &fine) == 0) {
        for (uint32_t y = 0; y < h; y++) {
            for (uint32_t x = 0; x < w; x++) {
                uint32_t sum = 0u;
                for (uint32_t r = 0; r < FINE; r++) {
                    const uint8_t *px = big + ((size_t)(y * FINE + r) * w + x) * FINE;
                    for (uint32_t c = 0; c < FINE; c++) sum += px[c];
                }
                bm->buffer[(size_t)y * (size_t)bm->pitch + x] = (uint8_t)((sum + FINE * FINE / 2u) / (FINE * FINE));
            }
        }
    }
    free(big);
}

// Termy: renders a glyph into its face's slot, 'subbin' quarter pixels right, slanted 12 degrees
// for an italic the family lacks.
static FT_Error load_glyph(SizedFont *f, uint32_t gid, uint32_t subbin, int32_t load) {
    FT_Vector delta = { (FT_Pos)(subbin * 16u), 0 };
    FT_Matrix lean = { 0x10000, 0x366A, 0, 0x10000 };
    FT_Set_Transform(f->ft, f->skew ? &lean : NULL, &delta);
    FT_Error err = FT_Load_Glyph(f->ft, gid, load);
    if (!err) err = FT_Render_Glyph(f->ft->glyph, FT_RENDER_MODE_NORMAL);
    if (!err) refine_glyph(f->ft->glyph);
    FT_Set_Transform(f->ft, NULL, NULL);
    return err;
}

static const GlyphEntry *raster(UiText *t, SizedFont *f, uint32_t gid, uint32_t subbin) {
    if (FT_HAS_COLOR(f->ft)) subbin = 0u;
    // slot and size 25 bits | glyph 24 | subpixel bin 2.
    uint64_t key = ((uint64_t)f->key << 26) | ((uint64_t)(gid & 0xFFFFFFu) << 2) | (uint64_t)(subbin & 3u);
    uint32_t home = (uint32_t)((key * 0x9E3779B97F4A7C15uLL) >> (64u - GLYPH_BITS));
    uint32_t ix = GLYPH_CAP;
    for (uint32_t probe = 0; probe < 64u; probe++) {
        uint32_t i = (home + probe) & (GLYPH_CAP - 1u);
        if (!t->glyphs[i].used) { ix = i; break; }
        if (t->glyphs[i].key == key) return &t->glyphs[i];
    }
    // 64 occupied probes is a saturated map, not a missing glyph: start over on the next frame.
    if (ix == GLYPH_CAP) { t->atlas_full = true; return NULL; }
    GlyphEntry *e = &t->glyphs[ix];

    FT_Error err = load_glyph(f, gid, subbin, f->load);
    const FT_Bitmap *bm = &f->ft->glyph->bitmap;
    if (!err && bm->pixel_mode == FT_PIXEL_MODE_BGRA) return raster_color(t, f, e, key);
    uint32_t gw = err ? 0u : bm->width;
    uint32_t gh = err ? 0u : bm->rows;
    size_t stride = bm->pitch >= 0 ? (size_t)bm->pitch : (size_t)(-(ptrdiff_t)bm->pitch);
    if (gw == 0 || gh == 0 || gw > GLYPH_MAX_PX || gh > GLYPH_MAX_PX || !bm->buffer || stride < gw || bm->pixel_mode != FT_PIXEL_MODE_GRAY) {
        // Nothing to draw (a space, a colour bitmap): remember that, so it is not loaded again.
        *e = (GlyphEntry){ .key = key, .used = true };
        return e;
    }
    if (t->shelf_x + gw + 1u >= UI_ATLAS_DIM) {
        t->shelf_x = 1u;
        t->shelf_y += t->shelf_h + 1u;
        t->shelf_h = 0u;
    }
    if (t->shelf_y + gh + 1u >= UI_ATLAS_DIM) {
        // Never wipe mid-frame: glyphs this frame already placed name these texels.
        t->atlas_full = true;
        return NULL;
    }
    uint32_t ax = t->shelf_x, ay = t->shelf_y;
    for (uint32_t r = 0; r < gh; r++) {
        // A negative pitch is FreeType's bottom-up flow: the buffer holds the last row first, so
        // top row r sits (gh - 1 - r) rows of |pitch| bytes past the buffer, never before it.
        size_t row = (size_t)(bm->pitch >= 0 ? r : gh - 1u - r) * stride;
        memcpy(t->atlas + (size_t)(ay + r) * UI_ATLAS_DIM + ax, bm->buffer + row, gw);
    }
    t->shelf_x += gw + 1u;
    if (gh > t->shelf_h) t->shelf_h = gh;
    if (ay < t->dirty_y0) t->dirty_y0 = ay;
    if (ay + gh > t->dirty_y1) t->dirty_y1 = ay + gh;
    *e = (GlyphEntry){
        .key = key,
        .x = (uint16_t)ax, .y = (uint16_t)ay, .w = (uint16_t)gw, .h = (uint16_t)gh,
        .bx = (int16_t)f->ft->glyph->bitmap_left, .by = (int16_t)f->ft->glyph->bitmap_top,
        .used = true,
    };
    return e;
}

// Termy: whether Unicode shows 'cp' as an emoji without being asked.
static bool emoji_cp(uint32_t cp) {
    if (cp < 0x231Au) return false;
    size_t lo = 0, hi = sizeof(EMOJI_RANGES) / sizeof(EMOJI_RANGES[0]);
    while (lo < hi) {
        size_t mid = (lo + hi) / 2u;
        if (cp > EMOJI_RANGES[mid][1]) lo = mid + 1u;
        else if (cp < EMOJI_RANGES[mid][0]) hi = mid;
        else return true;
    }
    return false;
}

static bool has_cp(UiText *t, uint32_t slot, uint32_t px_q4, uint32_t cp) {
    SizedFont *f = get_font(t, slot, px_q4);
    return f && FT_Get_Char_Index(f->ft, cp) != 0u;
}

// Termy: the colour emoji font, 0 when there is none.
static uint32_t emoji_slot(UiText *t) {
    if (t->emoji_slot != NO_SLOT) return t->emoji_slot;
    t->emoji_slot = 0u;
    FaceFile found;
    if (!fc_find(FC_FAMILY, "emoji", FC_WEIGHT_REGULAR, false, false, &found)) return 0u;
    FT_Face face = open_face(t->ft, &found);
    if (face && FT_HAS_COLOR(face)) t->emoji_slot = more_slot(t, &found);
    if (face) FT_Done_Face(face);
    return t->emoji_slot;
}

// Termy: Fontconfig's answer to a pattern of characters and a language, as fontique asks for Rune:
// the family it names, in the style wanted. 'chars' ends with 0.
static uint32_t ask_fontconfig(UiText *t, const char *family, const uint32_t *chars, const char *lang, uint32_t style) {
    FcPattern *pat = FcPatternCreate();
    FcCharSet *set = FcCharSetCreate();
    FcLangSet *langs = lang ? FcLangSetCreate() : NULL;
    uint32_t slot = 0u;
    if (pat && set) {
        for (const uint32_t *c = chars; *c; c++) FcCharSetAddChar(set, *c);
        if (langs) {
            FcLangSetAdd(langs, (const FcChar8 *)lang);
            FcPatternAddLangSet(pat, FC_LANG, langs);
        }
        FcPatternAddCharSet(pat, FC_CHARSET, set);
        if (family) FcPatternAddString(pat, FC_FAMILY, (const FcChar8 *)family);
        FcConfigSubstitute(NULL, pat, FcMatchPattern);
        if (family) FcDefaultSubstitute(pat);
        FcResult res = FcResultNoMatch;
        FcPattern *m = FcFontMatch(NULL, pat, &res);
        FcChar8 *name = NULL;
        FaceFile found;
        if (m && FcPatternGetString(m, FC_FAMILY, 0, &name) == FcResultMatch && name &&
            fc_find(FC_FAMILY, (const char *)name, fc_weight(style & 3u), (style & FACE_ITALIC) != 0u, true, &found)) slot = more_slot(t, &found);
        if (m) FcPatternDestroy(m);
    }
    if (langs) FcLangSetDestroy(langs);
    if (set) FcCharSetDestroy(set);
    if (pat) FcPatternDestroy(pat);
    return slot;
}

// Termy: where Rune looks after a style's own families: its default sans, LINUX_SYMBOL_FAMILIES,
// and from COMMON_MATH on MATH_FAMILIES. The slot of family 'i', 0 when it is not installed.
static uint32_t common_slot(UiText *t, uint32_t style, uint32_t i) {
    static const char *const names[COMMON_MAX] = {
        "Inter", "DejaVu Sans", "Noto Sans", "Noto Sans Symbols 2", "Noto Sans Symbols2", "Noto Sans Symbols", "DejaVu Sans Mono",
        "Noto Sans Math", "STIX Two Math", "Noto Music", "Symbola",
    };
    uint16_t *slot = &t->common[style & 7u][i];
    if (*slot == NO_SLOT) {
        FaceFile found;
        bool have = fc_find(FC_FAMILY, names[i], fc_weight(style & 3u), (style & FACE_ITALIC) != 0u, true, &found);
        *slot = have ? more_slot(t, &found) : 0u;
    }
    return *slot;
}

// Termy: the languages that write Han differently, by what else is in the text; 0 is none.
typedef enum { LANG_NONE, LANG_JA, LANG_KO, LANG_TW, LANG_CN } TextLang;

static TextLang lang_of(const uint8_t *s, uint32_t len) {
    bool han = false;
    for (uint32_t i = 0; i < len; i++) {
        if (s[i] < 0xE1u) continue;
        uint32_t cp = ui_utf8_scalar_at(s, len, i);
        if ((cp >= 0x3041u && cp <= 0x30FFu) || (cp >= 0x31F0u && cp <= 0x31FFu) || (cp >= 0xFF66u && cp <= 0xFF9Fu)) return LANG_JA;
        if ((cp >= 0x1100u && cp <= 0x11FFu) || (cp >= 0x3130u && cp <= 0x318Fu) || (cp >= 0xA960u && cp <= 0xA97Fu) || (cp >= 0xAC00u && cp <= 0xD7FFu)) return LANG_KO;
        if ((cp >= 0x3100u && cp <= 0x312Fu) || (cp >= 0x31A0u && cp <= 0x31BFu)) return LANG_TW;
        han |= (cp >= 0x3400u && cp <= 0x4DBFu) || (cp >= 0x4E00u && cp <= 0x9FFFu) || (cp >= 0xF900u && cp <= 0xFAFFu) || (cp >= 0x20000u && cp <= 0x3FFFFu);
    }
    return han ? LANG_CN : LANG_NONE;
}

// Termy: the font Fontconfig has for the script of 'cp', else one that has just 'cp'.
static uint32_t script_slot(UiText *t, uint32_t cp, uint32_t style, TextLang lang, uint32_t px_q4) {
    static const char *const tags[] = { NULL, "ja", "ko", "zh-tw", "zh-cn" };
    hb_script_t script = hb_unicode_script(hb_unicode_funcs_get_default(), cp);
    char tag[5] = { 0 };
    hb_tag_to_string(hb_script_to_iso15924_tag(script), tag);
    for (size_t i = 0; i < sizeof(SCRIPT_SAMPLES) / sizeof(SCRIPT_SAMPLES[0]); i++) {
        if (memcmp(SCRIPT_SAMPLES[i].tag, tag, 4u) != 0) continue;
        uint32_t chars[33], n = 0u;
        const uint8_t *sample = (const uint8_t *)SCRIPT_SAMPLES[i].chars;
        uint32_t len = (uint32_t)strlen(SCRIPT_SAMPLES[i].chars);
        for (uint32_t at = 0; at < len && n < 32u; at++) if ((sample[at] & 0xC0u) != 0x80u) chars[n++] = ui_utf8_scalar_at(sample, len, at);
        chars[n] = 0u;
        uint32_t slot = ask_fontconfig(t, NULL, chars, tags[lang], style);
        if (slot != 0u && has_cp(t, slot, px_q4, cp)) return slot;
        break;
    }
    uint32_t one[2] = { cp, 0u };
    uint32_t slot = ask_fontconfig(t, "monospace", one, tags[lang], style);
    return slot != 0u && has_cp(t, slot, px_q4, cp) ? slot : 0u;
}

// Termy: letters of formulas, which one math font draws together (is_math_alphanumeric).
static bool math_cp(uint32_t cp) {
    return (cp >= 0x1D400u && cp <= 0x1D7FFu) || cp == 0x2102u || (cp >= 0x210Au && cp <= 0x2113u) || cp == 0x2115u ||
           (cp >= 0x2119u && cp <= 0x211Du) || cp == 0x2124u || cp == 0x2128u || cp == 0x212Cu || cp == 0x212Du ||
           (cp >= 0x212Fu && cp <= 0x2131u) || cp == 0x2133u || cp == 0x2134u || (cp >= 0x2145u && cp <= 0x2149u);
}

// Termy: the slot 'cp' draws from in text of face slot 'own': that face, the rest of its family
// list, the common families, then what Fontconfig has for the script. 'own' when nothing has it.
static uint32_t slot_for(UiText *t, uint32_t own, uint32_t cp, TextLang lang, uint32_t px_q4) {
    bool math = math_cp(cp);
    if (!math && has_cp(t, own, px_q4, cp)) return own;
    uint64_t key = (uint64_t)cp | (uint64_t)own << 24 | (uint64_t)lang << 44;
    uint32_t home = (uint32_t)((key * 0x9E3779B97F4A7C15uLL) >> 52u);
    FallbackEntry *e = NULL;
    for (uint32_t probe = 0; probe < 16u; probe++) {
        FallbackEntry *c = &t->fallback_map[(home + probe) & (FALLBACK_MAP - 1u)];
        if (c->used && c->key == key) return c->slot;
        if (!c->used) { e = c; break; }
    }
    if (!e) e = &t->fallback_map[home & (FALLBACK_MAP - 1u)];
    uint32_t face = own < UI_FACE_SLOTS ? own : 0u, style = t->face_style[face], slot = 0u;
    for (uint32_t i = COMMON_MATH; math && slot == 0u && i < COMMON_MAX; i++) {
        uint32_t common = common_slot(t, style, i);
        if (common != 0u && has_cp(t, common, px_q4, cp)) slot = common;
    }
    if (slot == 0u && has_cp(t, own, px_q4, cp)) slot = own;
    const uint16_t *chain = slot == 0u ? chain_slots(t, face) : NULL;
    for (uint32_t i = 0; slot == 0u && i < CHAIN_MAX && chain[i] != 0u; i++) {
        if (has_cp(t, chain[i], px_q4, cp)) slot = chain[i];
    }
    for (uint32_t i = 0; slot == 0u && i < COMMON_MAX; i++) {
        uint32_t common = common_slot(t, style, i);
        if (common != 0u && has_cp(t, common, px_q4, cp)) slot = common;
    }
    if (slot == 0u && emoji_slot(t) != 0u && has_cp(t, emoji_slot(t), px_q4, cp)) slot = emoji_slot(t);
    if (slot == 0u) slot = script_slot(t, cp, style, lang, px_q4);
    // Slot 0 is the sans face: nothing has the character, and the run's own face draws its box.
    if (slot == 0u) slot = own;
    *e = (FallbackEntry){ .key = key, .slot = (uint16_t)slot, .used = true };
    return e->slot;
}

// Termy: what of a cluster no font needs a glyph for: joiners, variation selectors, tags.
static bool invisible_cp(uint32_t cp) {
    return cp == 0x200Cu || cp == 0x200Du || (cp >= 0xFE00u && cp <= 0xFE0Fu) || (cp >= 0xE0020u && cp <= 0xE01EFu);
}

// Termy: cuts text into stretches of one face, never inside a character with its marks or an emoji
// sequence, which draws from the colour font as a whole. Answers how many there are.
static uint32_t face_items(UiText *t, uint32_t own, uint32_t px_q4, const uint8_t *s, uint32_t len) {
    hb_unicode_funcs_t *uf = hb_unicode_funcs_get_default();
    TextLang lang = lang_of(s, len);
    uint32_t n = 0u;
    for (uint32_t at = 0; at < len;) {
        uint32_t cps[32], cn = 0u, end = at;
        bool emoji = false, text_style = false;
        while (end < len) {
            uint32_t cp = ui_utf8_scalar_at(s, len, end);
            bool flag = cp >= 0x1F1E6u && cp <= 0x1F1FFu, tone = cp >= 0x1F3FBu && cp <= 0x1F3FFu;
            if (cn > 0u) {
                hb_unicode_general_category_t gc = cp < 0x300u ? HB_UNICODE_GENERAL_CATEGORY_UNASSIGNED : hb_unicode_general_category(uf, cp);
                bool mark = gc == HB_UNICODE_GENERAL_CATEGORY_NON_SPACING_MARK || gc == HB_UNICODE_GENERAL_CATEGORY_SPACING_MARK || gc == HB_UNICODE_GENERAL_CATEGORY_ENCLOSING_MARK;
                bool joined = cps[cn - 1u] == 0x200Du && gc == HB_UNICODE_GENERAL_CATEGORY_OTHER_SYMBOL;
                bool pair = flag && cn == 1u && cps[0] >= 0x1F1E6u && cps[0] <= 0x1F1FFu;
                if (cn == 32u || !(mark || joined || pair || (tone && cps[0] >= 0x231Au) || invisible_cp(cp))) break;
            }
            emoji |= cp == 0xFE0Fu || cp == 0x20E3u || tone || flag || (cp >= 0xE0020u && cp <= 0xE007Fu) || (cn == 0u && emoji_cp(cp));
            text_style |= cp == 0xFE0Eu;
            cps[cn++] = cp;
            end++;
            while (end < len && (s[end] & 0xC0u) == 0x80u) end++;
        }
        uint32_t slot = own;
        bool settled = false;
        if (emoji && !text_style && emoji_slot(t) != 0u) {
            settled = true;
            for (uint32_t i = 0; settled && i < cn; i++) settled = invisible_cp(cps[i]) || has_cp(t, emoji_slot(t), px_q4, cps[i]);
            if (settled) slot = t->routed[0] = emoji_slot(t);
        }
        if (!settled && (cn > 1u || cps[0] >= 128u)) {
            // The font of the character itself, unless another one also has the marks on it.
            slot = slot_for(t, own, cps[0], lang, px_q4);
            if (math_cp(cps[0])) t->routed[1] = slot;
            for (uint32_t i = 1; i < cn; i++) {
                if (invisible_cp(cps[i]) || has_cp(t, slot, px_q4, cps[i])) continue;
                uint32_t other = slot_for(t, own, cps[i], lang, px_q4);
                bool all = true;
                for (uint32_t k = 0; all && k < cn; k++) all = invisible_cp(cps[k]) || has_cp(t, other, px_q4, cps[k]);
                if (all) slot = other;
                break;
            }
        }
        if (n > 0u && t->items[n - 1u].slot == slot) t->items[n - 1u].to = end;
        else if (n < SHAPE_CAP) t->items[n++] = (FaceItem){ .from = at, .to = end, .slot = slot };
        at = end;
    }
    return n;
}

static uint32_t shape_into(UiText *t, SizedFont *f, hb_buffer_t *buf, const uint8_t *s, uint32_t from, uint32_t to, uint32_t n, uint16_t fb, hb_direction_t dir) {
    hb_buffer_clear_contents(buf);
    hb_buffer_add_utf8(buf, (const char *)s + from, (int)(to - from), 0, (int)(to - from));
    // Termy: the direction of the text it is part of, when that is known.
    if (dir != HB_DIRECTION_INVALID) hb_buffer_set_direction(buf, dir);
    hb_buffer_guess_segment_properties(buf);
    hb_shape(f->hb, buf, NULL, 0);
    unsigned int count = 0;
    const hb_glyph_info_t *info = hb_buffer_get_glyph_infos(buf, &count);
    const hb_glyph_position_t *pos = hb_buffer_get_glyph_positions(buf, &count);
    float k = f->unit;
    for (unsigned int i = 0; i < count && n < SHAPE_CAP; i++) {
        t->shaped[n++] = (Shaped){
            .gid = info[i].codepoint, .cluster = info[i].cluster + from, .adv = (float)pos[i].x_advance * k,
            .dx = (float)pos[i].x_offset * k, .dy = (float)pos[i].y_offset * k, .fb = fb,
        };
    }
    return n;
}

// Shapes 'len' bytes into t->shaped. Termy: each stretch with the face that has its characters, in
// the order they are drawn. Answers the glyph count and, through width_px, their whole advance.
static uint32_t shape(UiText *t, SizedFont *f, uint32_t px_q4, const uint8_t *s, uint32_t len, float *width_px) {
    // HarfBuzz's UTF-8 entry points take int lengths; a run longer than int can hold is cut there.
    if (len > 0x7FFFFFFFu) len = 0x7FFFFFFFu;
    uint32_t own = f->key >> 16, n = 0u, items = 1u;
    bool ascii = true;
    t->routed[0] = t->routed[1] = 0u;
    for (uint32_t i = 0; ascii && i < len; i++) ascii = s[i] < 128u;
    if (!ascii) items = face_items(t, own, px_q4, s, len);
    if (items <= 1u && (ascii || items == 0u || t->items[0].slot == own)) {
        n = shape_into(t, f, t->buf, s, 0, len, 0, 0, HB_DIRECTION_INVALID);
    } else {
        hb_buffer_clear_contents(t->buf);
        hb_buffer_add_utf8(t->buf, (const char *)s, (int)len, 0, (int)len);
        hb_buffer_guess_segment_properties(t->buf);
        hb_direction_t dir = hb_buffer_get_direction(t->buf);
        for (uint32_t i = 0; i < items; i++) {
            const FaceItem it = t->items[dir == HB_DIRECTION_RTL ? items - 1u - i : i];
            // Faces come and go in the cache, the run's own included.
            SizedFont *face = get_font(t, it.slot, px_q4);
            if (face) n = shape_into(t, face, t->buf, s, it.from, it.to, n, it.slot == own ? 0u : (uint16_t)it.slot, dir);
        }
    }
    float w = 0.0f;
    for (uint32_t k = 0; k < n; k++) w += t->shaped[k].adv;
    *width_px = w;
    return n;
}

typedef struct {
    blood_f16x4 color;
    uint32_t    clip_ix;
    GlyphInst  *out;
    uint32_t    n;
    uint32_t    cap;
    // The run's TextRun.shift in pixels and its TextRun.loose: zero for a run at rest.
    float       shift_x, shift_y, loose;
    // Termy: how much wider the run is drawn, and the pixel across that stays in place.
    float       stretch, origin_x;
} Emit;

static void emit_glyph(UiText *t, Emit *em, SizedFont *f, uint32_t gid, float gx, float base_px, float dy) {
    if (em->n >= em->cap || !isfinite(gx) || !isfinite(base_px) || !isfinite(dy)) return;
    // Termy: the nearest quarter pixel, as Rune places its pens.
    float quarters = roundf(gx * 4.0f), fl = floorf(quarters * 0.25f);
    uint32_t subbin = (uint32_t)(quarters - fl * 4.0f) & 3u;
    const GlyphEntry *e = raster(t, f, gid, subbin);
    if (!e || e->w == 0 || e->h == 0) return;
    float inv = 1.0f / (float)(e->color ? UI_COLOR_ATLAS_DIM : UI_ATLAS_DIM);
    GlyphInst *g = &em->out[em->n++];
    // At rest a glyph is the raster of its quarter-pixel bin on a whole pixel, and its baseline is
    // on a whole pixel. A run in motion is that same raster moved by its shift, between pixels
    // (glyph_fs), plus the share of the rest's rounding it has let go of.
    float snap_y = roundf(base_px - dy);
    g->pos = (blood_f32x2){ fl + (float)e->bx, snap_y - (float)e->by };
    if (em->shift_x != 0.0f || em->shift_y != 0.0f || em->loose != 0.0f) {
        g->pos = (blood_f32x2){
            g->pos[0] + em->shift_x + em->loose * (gx - fl - 0.25f * (float)subbin),
            g->pos[1] + em->shift_y + em->loose * (base_px - dy - snap_y),
        };
    }
    g->color = em->color;
    // The pen stood where it would without the stretch; glyph_vs tells one from its size over uv_size.
    if (em->stretch > 1.0f) g->pos[0] = em->origin_x + (g->pos[0] - em->origin_x) * em->stretch;
    g->size = (blood_f16x2){ (_Float16)((float)e->w * em->stretch), (_Float16)e->h };
    g->uv_pos = (blood_f16x2){ (_Float16)((float)e->x * inv), (_Float16)((float)e->y * inv) };
    g->uv_size = (blood_f16x2){ (_Float16)((float)e->w * inv), (_Float16)((float)e->h * inv) };
    // Termy: backdrop polarity 3 is a colour glyph.
    g->clip_ix = e->color ? (em->clip_ix | (3u << 30u)) : em->clip_ix;
}

// Shaped glyphs [i0, i1) from pen x_px on the baseline base_px.
static void emit_range(UiText *t, Emit *em, SizedFont *f, uint32_t px_q4, uint32_t i0, uint32_t i1, float x_px, float base_px) {
    float pen = x_px;
    for (uint32_t i = i0; i < i1; i++) {
        const Shaped *g = &t->shaped[i];
        SizedFont *own = g->fb ? get_font(t, g->fb, px_q4) : f;
        if (own) emit_glyph(t, em, own, g->gid, pen + g->dx, base_px, g->dy);
        pen += g->adv;
    }
}

// Termy: how far under the top of a line 'h' pixels high its baseline sits, as Rune's layout puts
// it: ascent and descent in whole pixels, the space above them rounded down.
static float baseline_in(const SizedFont *f, float h) {
    float a = roundf(f->ascent_px), d = roundf(f->descent_px);
    return a + floorf((h - (a + d)) * 0.5f);
}

// Termy: the same for the line shaped last: an emoji or math font is measured beside the text's own,
// and the lowest baseline holds for all.
static float line_baseline(UiText *t, const SizedFont *f, uint32_t px_q4, float h) {
    float base = baseline_in(f, h);
    for (uint32_t i = 0; i < 2u; i++) {
        const SizedFont *routed = t->routed[i] != 0u ? get_font(t, t->routed[i], px_q4) : NULL;
        if (routed) base = fmaxf(base, baseline_in(routed, h));
    }
    return base;
}

static void emit_line(UiText *t, Emit *em, SizedFont *f, const uint8_t *s, uint32_t len, const TextRun *tr) {
    float sc = t->scale;
    float box_x = tr->rect[0] * sc, box_w = tr->rect[2] * sc;
    float tw = 0.0f;
    uint32_t n = shape(t, f, px_of(t, tr->size_milli), s, len, &tw);
    uint32_t keep = n;
    uint32_t ell = 0;
    if (tw > (tr->rect[2] + 1.0f) * sc && tr->rect[2] > 20.0f) {
        // Too wide: as many glyphs as fit beside an ellipsis, then the ellipsis.
        float ell_adv = 0.0f;
        ell = FT_Get_Char_Index(f->ft, 0x2026u);
        if (ell && FT_Load_Glyph(f->ft, ell, FT_LOAD_NO_HINTING | FT_LOAD_NO_BITMAP) == 0) ell_adv = (float)f->ft->glyph->advance.x / 64.0f;
        float w = 0.0f;
        keep = 0;
        while (keep < n && w + t->shaped[keep].adv <= box_w - ell_adv) w += t->shaped[keep++].adv;
        tw = w + ell_adv;
    }
    float ox = box_x;
    uint8_t al = tr->align & 0x03u;
    if (al == 1 && tw < box_w) ox += (box_w - tw) * 0.5f;
    else if (al == 2 && tw < box_w) ox += box_w - tw;
    float base = ((tr->align & UI_RUN_TRIM_CAP) != 0u && f->cap_px > 0.0f)
        ? (tr->rect[1] * sc + (tr->rect[3] * sc + f->cap_px) * 0.5f)
        : (tr->rect[1] * sc + line_baseline(t, f, px_of(t, tr->size_milli), tr->rect[3] * sc));
    emit_range(t, em, f, px_of(t, tr->size_milli), 0, keep, ox, base);
    if (keep < n && ell) {
        float pen = ox;
        for (uint32_t i = 0; i < keep; i++) pen += t->shaped[i].adv;
        emit_glyph(t, em, f, ell, pen, base, 0.0f);
    }
}

// Termy: a run pinned to terminal cells: character i starts i cells from the run's left edge on a
// whole pixel. It goes straight from character to glyph, which is most of a full redraw's text.
static void emit_cells(UiText *t, Emit *em, SizedFont *f, const uint8_t *s, uint32_t len, const TextRun *tr, float cell_px) {
    float sc = t->scale;
    float ox = tr->rect[0] * sc;
    float base = roundf(tr->rect[1] * sc + baseline_in(f, tr->rect[3] * sc));
    float col = 0.0f;
    uint32_t px_q4 = px_of(t, tr->size_milli);
    TextLang lang = lang_of(s, len);
    for (uint32_t i = 0; i < len; col += 1.0f) {
        uint32_t cp = s[i], gid;
        if (cp < 128u) {
            i++;
            if (cp <= 32u) continue;
            gid = f->ascii[cp];
        } else {
            cp = ui_utf8_scalar_at(s, len, i);
            i++;
            while (i < len && (s[i] & 0xC0u) == 0x80u) i++;
            gid = FT_Get_Char_Index(f->ft, cp);
        }
        SizedFont *own = f;
        bool emoji = emoji_cp(cp);
        if (gid == 0u || emoji || math_cp(cp)) {
            uint32_t slot = emoji && emoji_slot(t) != 0u && has_cp(t, emoji_slot(t), px_q4, cp) ? emoji_slot(t) : slot_for(t, f->key >> 16, cp, lang, px_q4);
            SizedFont *fb = get_font(t, slot, px_q4);
            uint32_t fg = fb ? FT_Get_Char_Index(fb->ft, cp) : 0u;
            if (fg != 0u) { own = fb; gid = fg; }
        }
        float y = own != f && (emoji || math_cp(cp)) ? fmaxf(base, roundf(tr->rect[1] * sc + baseline_in(own, tr->rect[3] * sc))) : base;
        emit_glyph(t, em, own, gid, roundf(ox + col * cell_px), y, 0.0f);
    }
}

// A run taller than 2.2 lines: each paragraph wrapped greedily at its spaces.
static void emit_wrapped(UiText *t, Emit *em, SizedFont *f, const uint8_t *s, uint32_t len, const TextRun *tr) {
    float sc = t->scale;
    float box_x = tr->rect[0] * sc, box_w = tr->rect[2] * sc;
    float bottom = (tr->rect[1] + tr->rect[3]) * sc;
    float pitch = f->line_px;
    float base = tr->rect[1] * sc + pitch - f->descent_px;
    uint32_t lines = 0;
    uint32_t p0 = 0;
    while (p0 <= len) {
        uint32_t p1 = p0;
        while (p1 < len && s[p1] != '\n') p1++;
        float pw = 0.0f;
        uint32_t n = p1 > p0 ? shape(t, f, px_of(t, tr->size_milli), s + p0, p1 - p0, &pw) : 0;
        uint32_t start = 0;
        do {
            if (base + f->descent_px > bottom + 0.5f || lines >= MAX_LINES) return;
            float w = 0.0f;
            uint32_t i = start, brk = UINT32_MAX;
            while (i < n) {
                float a = t->shaped[i].adv;
                if (w + a > box_w && i > start) break;
                if (s[p0 + t->shaped[i].cluster] == ' ') brk = i;
                w += a;
                i++;
            }
            uint32_t end = i, next = i;
            if (i < n && brk != UINT32_MAX && brk > start) { end = brk; next = brk + 1; }
            emit_range(t, em, f, px_of(t, tr->size_milli), start, end, box_x, base);
            lines++;
            base += pitch;
            start = next;
        } while (start < n);
        if (p1 >= len) break;
        p0 = p1 + 1;
    }
}

uint32_t ui_text_shape(
    UiText *t,
    const TextRun *runs, uint32_t run_count,
    const uint8_t *text_bytes, uint64_t text_len,
    bool overlay,
    GlyphInst *out, uint32_t start, uint32_t cap,
    ClipRect *clips, uint32_t *clip_count, uint32_t clip_cap, uint32_t frame_clips
) {
    return ui_text_shape_band(t, runs, run_count, text_bytes, text_len, overlay,
        out, start, cap, clips, clip_count, clip_cap, frame_clips, -1);
}

uint32_t ui_text_shape_band(
    UiText *t,
    const TextRun *runs, uint32_t run_count,
    const uint8_t *text_bytes, uint64_t text_len,
    bool overlay,
    GlyphInst *out, uint32_t start, uint32_t cap,
    ClipRect *clips, uint32_t *clip_count, uint32_t clip_cap, uint32_t frame_clips,
    int32_t want_band
) {
    if (!t || !runs || !text_bytes || !out || want_band > (int32_t)UI_MAX_DRAW_BAND) return 0;
    Emit em = { .out = out, .n = start, .cap = cap };
    for (uint32_t i = 0; i < run_count; i++) {
        const TextRun *tr = &runs[i];
        if (((tr->align & UI_RUN_OVERLAY) != 0) != overlay) continue;
        if (want_band >= 0 && ui_run_band(tr) != (uint32_t)want_band) continue;
        // size_milli == 0 encodes a non-positive/NaN/Inf point size: draw zero pixels.
        if (tr->size_milli == 0u) continue;
        if (tr->byte_len == 0 || (uint64_t)tr->byte_off + (uint64_t)tr->byte_len > text_len) continue;
        if (!isfinite(tr->rect[0]) || !isfinite(tr->rect[1]) || !isfinite(tr->rect[2]) || !isfinite(tr->rect[3])) continue;
        if (!(tr->rect[2] > 1.0f) || !(tr->rect[3] > 1.0f) || tr->rgba[3] == 0) continue;

        // A run in motion is drawn TextRun.shift points from its rect.
        float shift_x = isfinite(tr->shift[0]) ? tr->shift[0] : 0.0f;
        float shift_y = isfinite(tr->shift[1]) ? tr->shift[1] : 0.0f;
        em.shift_x = shift_x * t->scale;
        em.shift_y = shift_y * t->scale;
        em.loose = isfinite(tr->loose) ? fminf(fmaxf(tr->loose, 0.0f), 1.0f) : 0.0f;

        bool clip_indexed = (tr->align & UI_RUN_CLIP_INDEX) != 0u;
        bool banded = (tr->align & (UI_RUN_BANDED | UI_RUN_CLIP_INDEX)) == (UI_RUN_BANDED | UI_RUN_CLIP_INDEX);
        em.stretch = banded && isfinite(tr->clip[2]) && isfinite(tr->clip[3]) ? fmaxf(tr->clip[2], 1.0f) : 1.0f;
        ClipRect ref_clip = { { 0.0f, 0.0f, 0.0f, 0.0f }, { 0.0f, 0.0f, 0.0f, 0.0f } };
        bool has_ref = false;
        // Glyphs are clipped to the run's rect, where it is drawn, cut by its clip when it has one.
        float cx = tr->rect[0] + shift_x, cy = tr->rect[1] + shift_y, cw = tr->rect[2], ch = tr->rect[3];
        if (em.stretch > 1.0f) {
            // Termy: half a texel of its first and last pixels spreads past its sides.
            float spill = ceilf(em.stretch * 0.5f) / t->scale;
            cx -= spill;
            cw += 2.0f * spill;
        }
        if (clip_indexed) {
            uint32_t ref_ix = 0u;
            memcpy(&ref_ix, &tr->clip, sizeof(ref_ix));
            if (!(banded && ref_ix == UI_NO_CLIP)) {
                if (!clips || ref_ix >= frame_clips || ref_ix >= clip_cap) continue;
                ref_clip = clips[ref_ix];
                if (!isfinite(ref_clip.rect[0]) || !isfinite(ref_clip.rect[1]) ||
                    !isfinite(ref_clip.rect[2]) || !isfinite(ref_clip.rect[3])) continue;
                if (ref_clip.rect[0] != 0.0f || ref_clip.rect[1] != 0.0f || ref_clip.rect[2] != 0.0f || ref_clip.rect[3] != 0.0f) {
                    float x0 = fmaxf(cx, ref_clip.rect[0]), y0 = fmaxf(cy, ref_clip.rect[1]);
                    float x1 = fminf(cx + cw, ref_clip.rect[0] + ref_clip.rect[2]), y1 = fminf(cy + ch, ref_clip.rect[1] + ref_clip.rect[3]);
                    cx = x0; cy = y0; cw = fmaxf(0.0f, x1 - x0); ch = fmaxf(0.0f, y1 - y0);
                    has_ref = true;
                }
            }
        } else if (tr->clip[0] != 0.0f || tr->clip[1] != 0.0f || tr->clip[2] != 0.0f || tr->clip[3] != 0.0f) {
            if (!isfinite(tr->clip[0]) || !isfinite(tr->clip[1]) ||
                !isfinite(tr->clip[2]) || !isfinite(tr->clip[3])) continue;
            float x0 = fmaxf(cx, tr->clip[0]), y0 = fmaxf(cy, tr->clip[1]);
            float x1 = fminf(cx + cw, tr->clip[0] + tr->clip[2]), y1 = fminf(cy + ch, tr->clip[1] + tr->clip[3]);
            cx = x0; cy = y0; cw = fmaxf(0.0f, x1 - x0); ch = fmaxf(0.0f, y1 - y0);
        }
        if (!isfinite(cx) || !isfinite(cy) || !(cw > 0.5f) || !(ch > 0.5f)) continue;
        // Every text run requires a clip slot; fail closed (drop) when the clip table is full.
        if (!clips || !clip_count || *clip_count >= clip_cap) continue;
        SizedFont *f = get_font(t, tr->face, px_of(t, tr->size_milli));
        if (!f) continue;
        uint32_t slot = (*clip_count)++;
        float clip_y = cy, clip_h = ch;
        uint32_t clip_ix = slot;
        bool has_fade_rect = clip_indexed
            ? (has_ref && ref_clip.rect[2] > 0.0f && ref_clip.rect[3] > 0.0f)
            : (tr->clip[2] > 0.0f && tr->clip[3] > 0.0f);
        if (isfinite(tr->fade_y) && tr->fade_y > 0.0f && has_fade_rect) {
            uint32_t feather = (uint32_t)lrintf(fminf(255.0f, tr->fade_y) * 64.0f) & 0x3FFFu;
            clip_ix |= feather << 16;
            clip_y = clip_indexed ? ref_clip.rect[1] : tr->clip[1];
            clip_h = clip_indexed ? ref_clip.rect[3] : tr->clip[3];
        }
        if (has_ref) {
            clips[slot] = ui_clip_intersect_aabb(ref_clip, cx, clip_y, cw, clip_h);
        } else {
            clips[slot] = (ClipRect){
                .rect = { cx, clip_y, cw, clip_h },
                .radii = { 0.0f, 0.0f, 0.0f, 0.0f },
            };
        }
        uint32_t pol = (tr->align & UI_RUN_ON_LIGHT) ? 1u : ((tr->align & UI_RUN_ON_DARK) ? 2u : 0u);
        em.clip_ix = clip_ix | (pol << 30);
        float a = (float)tr->rgba[3] / 255.0f;
        em.color = (blood_f16x4){
            (_Float16)(srgb_to_lin(tr->rgba[0]) * a), (_Float16)(srgb_to_lin(tr->rgba[1]) * a),
            (_Float16)(srgb_to_lin(tr->rgba[2]) * a), (_Float16)a,
        };
        // Termy: a stretched run is laid out where it lies before the stretch.
        TextRun narrow;
        if (em.stretch > 1.0f) {
            em.origin_x = roundf(tr->clip[3] * t->scale);
            em.shift_x /= em.stretch;
            narrow = *tr;
            narrow.rect[0] = tr->clip[3] + (tr->rect[0] - tr->clip[3]) / em.stretch;
            narrow.rect[2] = tr->rect[2] / em.stretch;
            tr = &narrow;
        }
        const uint8_t *s = text_bytes + tr->byte_off;
        float size_pt = (float)tr->size_milli / 16.0f;
        if (tr->fade_y < 0.0f && isfinite(tr->fade_y)) emit_cells(t, &em, f, s, tr->byte_len, tr, -tr->fade_y * t->scale);
        else if ((tr->align & UI_RUN_TRIM_CAP) == 0u && tr->rect[3] > size_pt * 2.2f) emit_wrapped(t, &em, f, s, tr->byte_len, tr);
        else emit_line(t, &em, f, s, tr->byte_len, tr);
    }
    return em.n - start;
}

bool ui_text_take_dirty(UiText *t, uint32_t *y0, uint32_t *y1) {
    if (!t || t->dirty_y1 <= t->dirty_y0) return false;
    *y0 = t->dirty_y0;
    *y1 = t->dirty_y1 > UI_ATLAS_DIM ? UI_ATLAS_DIM : t->dirty_y1;
    t->dirty_y0 = UI_ATLAS_DIM;
    t->dirty_y1 = 0;
    return true;
}

const uint8_t *ui_text_atlas(const UiText *t) {
    return t ? t->atlas : NULL;
}

uint64_t ui_text_epoch(const UiText *t) { return t ? t->epoch : 0u; }

// Termy: the rows of the colour atlas written since the last call, and its pixels.
const uint8_t *ui_text_take_color(UiText *t, uint32_t *y0, uint32_t *y1) {
    if (!t || !t->color_atlas || t->color_dirty_y1 <= t->color_dirty_y0) return NULL;
    *y0 = t->color_dirty_y0;
    *y1 = t->color_dirty_y1;
    t->color_dirty_y0 = UI_COLOR_ATLAS_DIM;
    t->color_dirty_y1 = 0;
    return t->color_atlas;
}

// Matches ui.engine.size_pt_to_milli in pkg/ui/gpu/abi.blood for finite sizes; invalid/non-finite sizes return 0.
static uint16_t ft_size_milli(float size_pt) {
    if (!(size_pt > 0.0f) || !isfinite(size_pt)) return 0u;
    if (size_pt >= 4095.9375f) return 65535u;
    long long sm = llround((double)size_pt * 16.0);
    if (sm < 1) sm = 1;
    return (uint16_t)sm;
}

bool ui_text_font_metrics(UiText *t, float size_pt, uint32_t face, float out[4]) {
    if (!t || !out) return false;
    uint16_t sm = ft_size_milli(size_pt);
    if (sm == 0u) return false;
    // Clamp out-of-range face slots to 0 so face == UI_FACE_SLOTS never selects a fallback face.
    uint32_t slot = face < UI_FACE_SLOTS ? face : 0u;
    SizedFont *f = get_font(t, slot, px_of(t, sm));
    if (!f) return false;
    float sc = (isfinite(t->scale) && t->scale > 0.0f) ? t->scale : 1.0f;
    float asc = f->ascent_px / sc;
    float desc = fmaxf(f->descent_px / sc, 0.0f);
    float line = fmaxf(f->line_px / sc, asc + desc);
    float lead = fmaxf(line - asc - desc, 0.0f);
    float cap = fmaxf(f->cap_px / sc, 0.0f);
    if (!isfinite(asc) || !(asc > 0.0f) || !isfinite(desc) || !isfinite(lead) || !isfinite(cap)) {
        return false;
    }
    out[0] = asc;
    out[1] = desc;
    out[2] = lead;
    out[3] = cap;
    return true;
}

// Termy: a line's advance in points, with the faces it is drawn from.
float ui_text_width(UiText *t, const uint8_t *text, uint64_t len, float size_pt, uint32_t face) {
    if (!t || !text || len == 0u || len > 1048576u) return 0.0f;
    SizedFont *f = get_font(t, face < UI_FACE_SLOTS ? face : 0u, px_of(t, ft_size_milli(size_pt)));
    float w = 0.0f;
    if (!f) return 0.0f;
    (void)shape(t, f, f->key & 0xFFFFu, text, (uint32_t)len, &w);
    return w / t->scale;
}

// Termy: where a line's ink sits, as rune::text::ink measures it: rastered without hinting at
// eight times the size, in points, x from the pen's start and y from the top of a line 'line_h'
// high. False when nothing is drawn.
bool ui_text_ink(UiText *t, const uint8_t *text, uint64_t len, float size_pt, uint32_t face, float line_h, float out[4]) {
    if (!t || !text || len == 0u || len > 4096u || !(size_pt > 0.0f) || !isfinite(size_pt) || !isfinite(line_h)) return false;
    const float over = 8.0f;
    float q4 = roundf(size_pt * over * 4.0f);
    SizedFont *f = get_font(t, face < UI_FACE_SLOTS ? face : 0u, q4 < 1.0f ? 1u : (q4 > 65535.0f ? 65535u : (uint32_t)q4));
    if (!f) return false;
    uint32_t px_q4 = f->key & 0xFFFFu;
    float width = 0.0f, pen = 0.0f;
    float x0 = 0.0f, y0 = 0.0f, x1 = 0.0f, y1 = 0.0f;
    bool any = false;
    uint32_t n = shape(t, f, px_q4, text, (uint32_t)len, &width);
    float base = line_baseline(t, f, px_q4, line_h * over);
    for (uint32_t i = 0; i < n; i++) {
        const Shaped g = t->shaped[i];
        SizedFont *own = g.fb ? get_font(t, g.fb, px_q4) : f;
        float gx = pen + g.dx, left = floorf(gx), top = roundf(base - g.dy);
        pen += g.adv;
        if (!own) continue;
        bool color = FT_HAS_COLOR(own->ft);
        FT_Vector delta = { (FT_Pos)lroundf((gx - left) * 64.0f), 0 };
        FT_Matrix lean = { 0x10000, 0x366A, 0, 0x10000 };
        FT_Set_Transform(own->ft, own->skew ? &lean : NULL, color ? NULL : &delta);
        FT_Error err = FT_Load_Glyph(own->ft, g.gid, color ? own->load : (FT_LOAD_NO_HINTING | FT_LOAD_NO_BITMAP));
        if (!err) err = FT_Render_Glyph(own->ft->glyph, FT_RENDER_MODE_NORMAL);
        FT_Set_Transform(own->ft, NULL, NULL);
        const FT_Bitmap *bm = &own->ft->glyph->bitmap;
        bool bgra = bm->pixel_mode == FT_PIXEL_MODE_BGRA;
        if (err || !bm->buffer || bm->pitch < 0 || (!bgra && bm->pixel_mode != FT_PIXEL_MODE_GRAY)) continue;
        // A colour glyph as raster_color draws it: scaled, on whole pixels.
        float k = own->strike;
        uint32_t w = (uint32_t)((float)bm->width * k), h = (uint32_t)((float)bm->rows * k);
        bool shrinks = w <= bm->width && h <= bm->rows;
        uint32_t bx0 = w, by0 = h, bx1 = 0u, by1 = 0u;
        for (uint32_t y = 0; y < h; y++) {
            for (uint32_t x = 0; x < w; x++) {
                uint8_t px[4] = { 0u };
                if (!bgra) px[3] = bm->buffer[(size_t)y * (size_t)bm->pitch + x];
                else if (shrinks) shrink_texel(bm, x, y, w, h, px);
                else grow_texel(bm, x, y, w, h, px);
                if (px[3] == 0u) continue;
                if (x < bx0) bx0 = x;
                if (x + 1u > bx1) bx1 = x + 1u;
                if (y < by0) by0 = y;
                by1 = y + 1u;
            }
        }
        if (bx1 <= bx0) continue;
        float gl = left + truncf((float)own->ft->glyph->bitmap_left * k), gt = top - truncf((float)own->ft->glyph->bitmap_top * k);
        float a0 = gl + (float)bx0, b0 = gt + (float)by0, a1 = gl + (float)bx1, b1 = gt + (float)by1;
        if (!any || a0 < x0) x0 = a0;
        if (!any || b0 < y0) y0 = b0;
        if (!any || a1 > x1) x1 = a1;
        if (!any || b1 > y1) y1 = b1;
        any = true;
    }
    out[0] = x0 / over; out[1] = y0 / over; out[2] = (x1 - x0) / over; out[3] = (y1 - y0) / over;
    return any;
}

#else
#include <errno.h>

uint64_t blood_ui_add_font(const uint8_t *data, uint64_t len) {
    (void)data; (void)len;
    errno = ENOSYS;
    return 0u;
}

void ui_text_warm(const uint8_t *spec, uint64_t len) { (void)spec; (void)len; }

float ui_text_width(UiText *t, const uint8_t *text, uint64_t len, float size_pt, uint32_t face) {
    (void)t; (void)text; (void)len; (void)size_pt; (void)face;
    return 0.0f;
}

bool ui_text_ink(UiText *t, const uint8_t *text, uint64_t len, float size_pt, uint32_t face, float line_h, float out[4]) {
    (void)t; (void)text; (void)len; (void)size_pt; (void)face; (void)line_h; (void)out;
    return false;
}

UiText *ui_text_create(float scale) {
    (void)scale;
    errno = ENOSYS;
    return NULL;
}

void ui_text_destroy(UiText *t) {
    (void)t;
}

void ui_text_set_scale(UiText *t, float scale) {
    (void)t; (void)scale;
}

void ui_text_begin_frame(UiText *t) {
    (void)t;
}

bool ui_text_register_face(UiText *t, uint32_t face, const uint8_t *spec, uint64_t spec_len, uint32_t weight) {
    (void)t; (void)face; (void)spec; (void)spec_len; (void)weight;
    errno = ENOSYS;
    return false;
}

uint32_t ui_text_shape(
    UiText *t,
    const TextRun *runs, uint32_t run_count,
    const uint8_t *text_bytes, uint64_t text_len,
    bool overlay,
    GlyphInst *out, uint32_t start, uint32_t cap,
    ClipRect *clips, uint32_t *clip_count, uint32_t clip_cap, uint32_t frame_clips
) {
    return ui_text_shape_band(t, runs, run_count, text_bytes, text_len, overlay,
        out, start, cap, clips, clip_count, clip_cap, frame_clips, -1);
}

uint32_t ui_text_shape_band(
    UiText *t,
    const TextRun *runs, uint32_t run_count,
    const uint8_t *text_bytes, uint64_t text_len,
    bool overlay,
    GlyphInst *out, uint32_t start, uint32_t cap,
    ClipRect *clips, uint32_t *clip_count, uint32_t clip_cap, uint32_t frame_clips,
    int32_t want_band
) {
    (void)t; (void)runs; (void)run_count; (void)text_bytes; (void)text_len;
    (void)overlay; (void)out; (void)start; (void)cap;
    (void)clips; (void)clip_count; (void)clip_cap; (void)frame_clips; (void)want_band;
    errno = ENOSYS;
    return 0;
}

bool ui_text_take_dirty(UiText *t, uint32_t *y0, uint32_t *y1) {
    (void)t; (void)y0; (void)y1;
    errno = ENOSYS;
    return false;
}

uint64_t ui_text_epoch(const UiText *t) { (void)t; return 0u; }

const uint8_t *ui_text_atlas(const UiText *t) {
    (void)t;
    errno = ENOSYS;
    return NULL;
}

bool ui_text_font_metrics(UiText *t, float size_pt, uint32_t face, float out[4]) {
    (void)t; (void)size_pt; (void)face; (void)out;
    errno = ENOSYS;
    return false;
}
#endif
