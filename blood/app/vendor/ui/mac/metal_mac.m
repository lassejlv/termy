// Owned Metal renderer + CoreText R8 4-subpixel-bin glyph atlas for ui (pkg/ui/mac/metal_mac.m).
// Zero external dependencies; renders 80-byte QuadInst, 64-byte ImageInst, 64-byte StrokeInst and
// 32-byte GlyphInst as instanced draws, with a face table (system faces plus registered families
// and font files), a table of uploaded RGBA8 images, a table of external texture slots an app
// binds live textures to, and a frosted backdrop under each QUAD_FROST overlay quad.
#if !__has_feature(objc_arc)
#error "pkg/ui/mac requires -fobjc-arc"
#endif
#import <Foundation/Foundation.h>
#import <TargetConditionals.h>
#if TARGET_OS_IOS
#import <UIKit/UIKit.h>
#else
#import <AppKit/AppKit.h>
#endif
#import <Metal/Metal.h>
#import <QuartzCore/CAMetalLayer.h>
#import <QuartzCore/CATransaction.h>
#import <CoreVideo/CoreVideo.h>
#import <IOSurface/IOSurfaceRef.h>
#import <CoreText/CoreText.h>
#import <CoreGraphics/CoreGraphics.h>
#import <ImageIO/ImageIO.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#include <mach/mach_time.h>
#include <math.h>
#include <objc/runtime.h>
#include <os/lock.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <dispatch/dispatch.h>
#include "ui_abi.h"
#include "../ui_clips.h"
#include "../ui_ime.h" // Termy: ui_utf8_scalar_at for emit_cells

// C23 embeds the guarded types followed by the shaders as one NUL-terminated MSL string.
#include "shaders_msl.h"
#if TARGET_OS_OSX
#import <CommonCrypto/CommonDigest.h>
#include "shaders_metallib.inc"
#endif

#define RING_COUNT        3
// The longest a frame waits for the GPU to finish an earlier one (or to idle for an atlas reset)
// before dropping itself. A submitted command buffer signals a permit on completion, so a wait
// that times out means the GPU stalled, never that the caller is early.
#define FRAME_WAIT_NS     (2ull * 1000000000ull)
#define MAX_CLIPS         16384u
_Static_assert(MAX_CLIPS == UI_CLIP_CAP, "MAX_CLIPS must match ui_clips.h UI_CLIP_CAP");
#define ATLAS_SIZE        2048
#define ATLAS_RESET_COOLDOWN_NS 1000000000uLL
// Reset provenance is a bitmask: a concurrent non-overflow reset (face rebind, scale change)
// must not be mistaken for a pure overflow reset and charge the overflow cooldown.
#define ATLAS_RESET_OTHER    1u
#define ATLAS_RESET_OVERFLOW 2u
#define ATLAS_DROP_RETRY_BASE_NS (16uLL * 1000000uLL)
#define ATLAS_DROP_RETRY_MAX_NS  (250uLL * 1000000uLL)
#define GLYPH_RASTER_BUDGET_NS      (4uLL * 1000000uLL)
#define GLYPH_RASTER_MIN_PER_FRAME  32u
// Large glyphs keep one full-resolution coverage texture, not four atlas copies. Both limits
// are per renderer; dedicated large-glyph exhaustion keeps resident glyphs until a face/scale
// reset, while small-glyph shelf/hash exhaustion triggers a cooldown-gated atlas reset.
#define LARGE_GLYPH_CAP   128
#define LARGE_GLYPH_BYTES (24u << 20)
#define GLYPH_MAX_PX      2048
#define GLYPH_SINGLE_BIN_PX 128
#define GLYPH_FALLBACK    (LARGE_GLYPH_CAP + 1)
// Termy: what every pass draws into. Plain, not _sRGB: the shaders write sRGB-encoded colour, so
// the blending happens in encoded sRGB, as in Rune. The layers are tagged sRGB either way.
#define UI_TARGET_FORMAT  MTLPixelFormatBGRA8Unorm
#define ICON_ATLAS_INIT_SIZE 1024u
#define ICON_ATLAS_MAX_SIZE  2048u
#define GLYPH_HASH_SIZE   32768
#define ICON_HASH_SIZE    2048
#define ICON_READY_CAP    256
#define ICON_INFLIGHT_CAP 512
// Per ring slot: initial and max staged bytes for new icons (allocated lazily, auto-grows on burst).
#define ICON_STAGE_INIT_BYTES  (256u << 10)
#define ICON_STAGE_MAX_BYTES   (2u << 20)
#define ICON_UPLOAD_CAP        256
// Per ring slot: initial and max staged bytes for new small R8 glyphs (auto-grows on burst frames
// so atlas_tex is never mutated from the CPU while earlier ring frames still sample it).
#define GLYPH_STAGE_INIT_BYTES (256u << 10)
#define GLYPH_STAGE_MAX_BYTES  (6u << 20)
// Release idle staging buffers and frost blur targets after this many consecutive unused frames.
#define IDLE_RELEASE_FRAMES    60u
#define FONT_ID_CAP            512u
#define FONT_CACHE_SIZE        256
#define WIDTH_CACHE_SIZE  4096
#define WIDTH_MAX_BYTES   96
#define CTFRAME_CACHE_SIZE 128
// Image ids are 1..MAX_IMAGES; 0 names none.
#define MAX_IMAGES       256
// TextRun.face slots 0..6 are the system faces; from FACE_USER on an app registers its own.
#define FACE_MONO         4
#define FACE_LIGHT        5
#define FACE_TABULAR_MONO 6
#define FACE_USER         16
#define FACE_SLOTS        256
// Overlay quads flagged QUAD_FROST that get a frosted backdrop in one frame; the rest draw unfrosted.
#define MAX_FROSTED      8
#define QUAD_FROST       16u

typedef struct {
    uint64_t key;
    uint16_t ax, ay, w, h;
    int16_t  bx, by;
    bool     used;
    bool     evicted;
    uint16_t texture; // 0: small atlas; 1..CAP: dedicated coverage; FALLBACK: missing-glyph box.
    bool     color;   // Termy: a dedicated texture of colour, as an emoji's.
} AtlasEntry;

typedef struct {
    uint64_t hash;
    float    width_pt;
    uint16_t size_milli;
    uint8_t  face;
    uint8_t  len;
    bool     used;
    uint8_t  bytes[WIDTH_MAX_BYTES];
} WidthCacheEntry;

// Multiline CoreText frames, keyed by text bytes and layout box. Retained frames keep their
// lines; a hit skips attributed-string, paragraph-style and framesetter construction entirely.
typedef struct {
    uint64_t hash;
    uint64_t width_milli;
    uint64_t height_milli;
    uint64_t last_use;
    uint32_t len;
    uint16_t size_milli;
    uint8_t  face;
    bool     used;
    uint8_t *text;
    CTFrameRef frame;
} CTFrameCacheEntry;

// Render-thread only. A shaped CTLine can move, recolor, realign and clip every frame without
// asking Core Text to lay the same label out again. 1024 sets x 4 ways (4096 lines), keyed by
// (bytes, size, face) and verified byte-exactly; keys live out of line so labels up to
// LABEL_MAX_BYTES cache too. Each slot also keeps its last ellipsis cut for one width, so a
// static truncated label builds neither its token line nor its truncated line again.
#define LABEL_SETS 1024
#define LABEL_WAYS 4
#define LABEL_MAX_BYTES 1024u
typedef struct {
    CTLineRef line;
    CTLineRef trunc;      // `line` cut with "…" to `trunc_w` points, or NULL.
    double width;
    double trunc_width;
    uint64_t used;
    uint8_t *bytes;       // Owned key copy (`len` bytes, `cap` allocated).
    uint32_t len, cap;
    float trunc_w;
    uint16_t size;
    uint8_t face;
} Label;

static const char kExternalOwnerKey = 0;

// Retains a bound CVPixelBufferRef and increments its IOSurface's in-use count for the full
// lifetime of the wrapping MTLTexture (both while the external slot holds it and while any
// submitted MTLCommandBuffer still samples it), so releasing or pooling the CVPixelBuffer right
// after binding cannot recycle or unmap the surface under the GPU.
@interface UiExternalOwner : NSObject {
@public
    CVPixelBufferRef pixel_buffer;
    IOSurfaceRef     surface;
}
@end

@implementation UiExternalOwner
- (void)dealloc {
    if (surface) {
        IOSurfaceDecrementUseCount(surface);
        CFRelease(surface);
    }
    if (pixel_buffer) {
        CVPixelBufferRelease(pixel_buffer);
    }
}
@end

enum {
    UI_ASYNC_FAIL_ICON_GROW     = 1u << 0,
    UI_ASYNC_FAIL_OVERLAY_CLEAR = 1u << 1,
    UI_ASYNC_FAIL_ATLAS_CLEAR   = 1u << 2,
};

// Separately retained completion flags shared with MTLCommandBuffer completion handlers so an
// async GPU failure reports back without the handler ever dereferencing UiMetal *m.
@interface UiMetalAsyncState : NSObject {
@public
    _Atomic uint32_t fail_bits;
}
@end

@implementation UiMetalAsyncState
@end

typedef struct {
    uint16_t size_milli;
    uint8_t  face;
    CTFontRef font;
    // The cache's own tick when this face was last asked for, so a full cache evicts the coldest.
    uint64_t last_use;
} CachedFont;

// Retained CTFontRef -> monotonic 32-bit generation ID table. Retaining the font while resident
// prevents malloc address reuse from aliasing a different CoreText cascade or evicted font, and
// evicting assigns strictly newer IDs so glyph_map keys never collide.
// Render-thread only. Maps (base_font_id, Unicode scalar) to a resolved font_id, CGGlyph and
// horizontal advance so single-codepoint and system-mono ASCII runs skip CoreText attributed-string
// and CTLine construction (avoiding 4096-slot label-cache thrash on dense Unicode frames).
// 8192 sets x 4 ways (32768 entries, 640 KiB), lazily allocated on first use and cleared with
// clear_font_ids. Move-to-front gives exact LRU per set with zero wraparound counters.
#define CP_GLYPH_SETS 8192u
#define CP_GLYPH_WAYS 4u
#define ASCII_FAST_MAX 512u
enum {
    CP_GLYPH_EMPTY = 0u,
    CP_GLYPH_OK    = 1u,
    CP_GLYPH_DEFER = 2u, // Color glyph, missing glyph, or complex: route to CTLine.
};
typedef struct {
    uint32_t base_font_id;
    uint32_t codepoint;
    uint32_t res_font_id;
    uint16_t glyph;
    uint8_t  status;
    uint8_t  single_bin;
    float    advance;
} CpGlyphEntry;

// Per-frame clip-table deduplication slot (render-thread only; cleared in O(1) via generation).
#define CLIP_DEDUP_SIZE 2048u
typedef struct {
    uint32_t gen;
    uint16_t slot;
    uint16_t _pad;
} ClipDedupEntry;

typedef struct {
    CTFontRef       font;
    CFDictionaryRef attrs; // Lazily allocated { kCTFontAttributeName: font }; render-thread only.
    uint32_t        id;
    uint64_t        last_use;
} FontIdEntry;

typedef struct {
    uint16_t x;
    uint16_t y;
    uint16_t w;
    uint16_t h;
    uint32_t off;
} GlyphBlit;

// A registered face: the descriptor CoreText makes a font of at any size (NULL for the system face),
// plus optional per-slot OpenType feature settings (guarded by font_mu).
typedef struct {
    CTFontDescriptorRef desc;
    CFArrayRef          features;
} FaceSlot;

typedef struct {
    uint32_t start[UI_MAX_DRAW_BAND + 1u];
    uint32_t count[UI_MAX_DRAW_BAND + 1u];
} UiBandRanges;

typedef struct {
    UiBandRanges icons;
    UiBandRanges glyphs;
} UiLayerBands;

static inline uint32_t ui_max32(uint32_t a, uint32_t b) {
    return a > b ? a : b;
}

typedef struct {
    bool            valid;
    uint32_t        ri;
    uint32_t        base_q_end;
    uint32_t        ov_q_start;
    uint32_t        ov_q_count;
    uint32_t        base_t_count;
    uint32_t        ov_t_count;
    uint32_t        base_i_count;
    uint32_t        ov_i_count;
    uint32_t        base_max_band;
    uint32_t        ov_max_band;
    uint32_t        base_band_mask[UI_BAND_MASK_WORDS];
    uint32_t        ov_band_mask[UI_BAND_MASK_WORDS];
    uint32_t        base_s_count;
    uint32_t        ov_s_start;
    uint32_t        ov_s_count;
    uint32_t        base_ic_count;
    uint32_t        ov_ic_start;
    uint32_t        ov_ic_count;
    uint32_t        base_g_count;
    uint32_t        ov_g_start;
    uint32_t        ov_g_count;
    uint32_t        frost_n;
    FrostUniforms   frost[MAX_FROSTED];
    uint32_t        frost_quad[MAX_FROSTED];
    FrameUniforms   uniforms;
} UiLastFrame;

typedef enum {
    PIPE_QUAD, PIPE_TRI, PIPE_GLYPH, PIPE_ICON, PIPE_STROKE, PIPE_IMAGE, PIPE_BLUR, PIPE_FROST, PIPE_COUNT
} UiPipeline;

// One retained snapshot per encode: a frame never mixes a reloaded shader with an old one.
typedef struct UiMetalPipelines {
    id<MTLLibrary> library;
    id<MTLRenderPipelineState> state[PIPE_COUNT];
} UiMetalPipelines;

typedef struct {
    id<MTLRenderPipelineState> state[UI_MAX_MATERIALS];
    bool any;
} UiMaterialPipelines;

// One slot per in-flight submission. Only the slot whose permit the UI thread
// holds may grow. A later screenshot can still replay the last submitted slot.
typedef struct {
    id<MTLBuffer> buffer;
    void *items;
    uint32_t capacity;
} InstanceBuffer;

typedef struct {
    InstanceBuffer quads, tris, glyphs, icons, clips, strokes, images;
    UiLayerBands base_bands, ov_bands;
} InstanceSlot;

#define UI_METAL_TRACE_CAP              256u
#define UI_METAL_TRACE_DEFAULT_INTERVAL 120u

enum {
    TRACE_PH_PRESENT = 0,
    TRACE_PH_PERMIT,
    TRACE_PH_UPLOAD,
    TRACE_PH_ICON,
    TRACE_PH_GLYPH,
    TRACE_PH_DRAWABLE,
    TRACE_PH_OV_DRAWABLE,
    TRACE_PH_ENCODE,
    TRACE_PH_SCHED,
    TRACE_PH_OFFSCREEN,
    TRACE_PH_COUNT,
};

enum {
    TRACE_W_HIT = 0,
    TRACE_W_MISS,
    TRACE_W_BYPASS_97_192,
    TRACE_W_BYPASS_193_PLUS,
    TRACE_W_BYPASS_FAMILY,
    TRACE_W_COUNT,
};

typedef struct {
    uint32_t base_cand, ov_cand, base_runs, ov_runs;
    uint32_t line_builds, frame_builds;
} UiMetalTraceFrameCur;

typedef struct {
    uint32_t ph[TRACE_PH_COUNT];
    uint32_t emitted_glyphs;
} UiMetalTraceFrame;

typedef struct {
    uint32_t n;
    uint32_t drops;
    uint32_t ph[TRACE_PH_COUNT][UI_METAL_TRACE_CAP];
    uint64_t base_cand, ov_cand, base_runs, ov_runs;
    uint64_t emitted_glyphs, line_builds, frame_builds;
    uint64_t sync_tx, sync_flush;
    uint32_t sync_flush_n;
    uint32_t sync_us[UI_METAL_TRACE_CAP];
    uint64_t sync_reasons[5]; // resize, next, pre_show, caller, overlay
} UiMetalTraceBucket;

typedef struct {
    bool                 enabled;
    uint32_t             interval;
    uint64_t             win_id;
    uint64_t             seq;
    UiMetalTraceFrameCur cur;
    UiMetalTraceBucket   bucket[2]; // 0 = live (offscreen=0), 1 = offscreen (offscreen=1)
    atomic_uint_fast64_t width[TRACE_W_COUNT];
} UiMetalTrace;

static atomic_uint_fast64_t g_trace_win_seq = 0;

struct UiMetal {
    id<MTLDevice>              device;
    id<MTLCommandQueue>        queue;
    UiMetalPipelines           pipelines;
    UiMaterialPipelines        materials;
    // Termy: how much wider the run being shaped is drawn (PaintText.stretch_x), and the pixel across
    // that stays in place. shape_runs_to_glyphs sets both before each run, emit_glyph_inst reads them.
    float                      run_stretch, run_origin_px;
    // Frosted backdrops use a separable blur ping-pong at half-point resolution.
    id<MTLTexture>             blur_tex_a;
    id<MTLTexture>             blur_tex_b;
    uint32_t                   blur_w;
    uint32_t                   blur_h;
    uint32_t                   blur_idle_frames;
    CAMetalLayer              *layer;
    // Optional transparent overlay CAMetalLayer drawn above hosted sibling NSViews when live.
    CAMetalLayer              *overlay_layer;
    bool                       overlay_dirty;
    bool                       overlay_allocated;
    id<MTLTexture>             offscreen_tex;
#ifdef UI_METAL_TEST
    uint32_t                   test_offscreen_w;
    uint32_t                   test_offscreen_h;
#endif
    id<MTLTexture>             atlas_tex;
    id<MTLTexture>             large_glyph_tex[LARGE_GLYPH_CAP];
    id<MTLTexture>             glyph_fallback_tex;
    uint32_t                   large_glyph_count;
    size_t                     large_glyph_bytes;
    bool                       glyph_limit_reported;
    bool                       atlas_overflowed;
    uint64_t                   last_atlas_reset_ns;
#ifdef UI_METAL_TEST
    bool                       used_metallib;
    uint64_t                   instance_grows;
    uint64_t                   glyph_uploads;
    uint64_t                   txb_frame_builds;
    uint64_t                   txb_raster_grows;
    uint64_t                   label_builds;
    uint64_t                   label_trunc_builds;
    uint32_t                   last_clip_count;
    bool                       disable_cp_fast_path;
    uint64_t                   cp_ctline_builds;
    uint32_t                   last_emitted_glyphs;
    uint64_t                   test_glyph_budget_ns;
    uint32_t                   test_glyph_budget_min;
    bool                       test_glyph_budget_force;
    uint64_t                   test_drop_retry_base_ns;
    uint64_t                   test_frame_wait_ns;
#endif
    id<MTLTexture>             icon_atlas_tex;
    id<MTLTexture>             icon_atlas_prev; // Pending 1024->2048 copy source until frame commit.
    uint32_t                   icon_atlas_size;
    InstanceSlot               slots[RING_COUNT];
    // images[id - 1]; a frame's command buffer retains the textures it reads, so replacing or
    // releasing one never pulls texels out from under a frame still on the GPU. Re-uploading an
    // existing slot reuses an entry from image_ring[slot] once every slot_done group in its
    // bitmask has completed (safe even under out-of-order completion callbacks).
    id<MTLTexture>             images[MAX_IMAGES];
    id<MTLTexture>             image_ring[MAX_IMAGES][RING_COUNT];
    uint8_t                    image_ring_mask[MAX_IMAGES][RING_COUNT];
    uint8_t                    image_active[MAX_IMAGES];
    // externals[slot - 1], retained the same way; ext_premul says its texels are premultiplied.
    id<MTLTexture>             externals[UI_MAX_EXTERNAL];
    bool                       ext_premul[UI_MAX_EXTERNAL];
    uint32_t                   ring_ix;
    uint32_t                   encode_ri;
    bool                       encode_pending;
    bool                       replay_pending;
    uint32_t                   frame_ix;
    uint32_t                   width_pt;
    uint32_t                   height_pt;
    float                      scale;
    bool                       headless;
    atomic_bool                offscreen_fresh;
    bool                       capturing_offscreen;
    UiLastFrame                last_frame;

    // One permit per frame in flight: a ring slot's CPU writes wait until the command buffer
    // that last read that slot has completed, so an upload never lands under a running GPU pass.
    dispatch_semaphore_t       inflight;
    // One reusable signal per active command. Only the UI thread owns
    // tickets. A callback holds a group, never the UiMetal allocation.
    dispatch_group_t           gpu_done[RING_COUNT];
    // Per-ring-slot completion group so staging buffers are only purged (MTLPurgeableStateEmpty)
    // once that exact slot's prior command buffer has completed, even under out-of-order callbacks.
    dispatch_group_t           slot_done[RING_COUNT];
    UiMetalAsyncState         *async_state;
    uint64_t                   gpu_ticket[RING_COUNT], gpu_serial;
    // Counts failed submissions, including a stalled GPU or refused staging
    // allocation. Storage failures discard the frame, never an overlay suffix.
    uint64_t                   dropped_frames;
    uint64_t                   dropped_quads;
    // Glyphs reset only on face/scale changes; icons also reset on atlas exhaustion.
    // Atomic so concurrent replace_face / eviction cannot race or lose a reset.
    _Atomic uint32_t           atlas_reset_bits;
    bool                       atlas_needs_clear;
    atomic_bool                icon_atlas_full;

    // Shelf packer for R8 2048x2048 subpixel glyph atlas
    uint16_t                   shelf_x;
    uint16_t                   shelf_y;
    uint16_t                   shelf_h;
    AtlasEntry                 glyph_map[GLYPH_HASH_SIZE];
    CachedFont                 fonts[FONT_CACHE_SIZE];
    FaceSlot                   faces[FACE_SLOTS];
    Label                      labels[LABEL_SETS][LABEL_WAYS];
    uint64_t                   label_clock;
    WidthCacheEntry            width_cache[WIDTH_CACHE_SIZE];
    // Guards width_cache and width_gen: measuring and face rebinding may run on different
    // threads. calloc leaves it at OS_UNFAIR_LOCK_INIT. Never held across CoreText work.
    os_unfair_lock             width_mu;
    // Guards fonts[] and the face table lookups: render, measuring and metrics may run on
    // different threads. calloc leaves both locks at OS_UNFAIR_LOCK_INIT.
    os_unfair_lock             font_mu;
    uint64_t                   width_gen;
    CTFrameCacheEntry          txb_frames[CTFRAME_CACHE_SIZE];
    uint64_t                   txb_frame_clock;
    os_unfair_lock             txb_frame_mu;
    uint32_t                   font_count;
    uint64_t                   font_clock;
    FontIdEntry                font_ids[FONT_ID_CAP];
    uint32_t                   font_id_count;
    uint32_t                   next_font_id;
    uint64_t                   font_id_clock;
    CTFontRef                  last_font;
    uint32_t                   last_font_id;
    CpGlyphEntry              *cp_glyphs;
    ClipDedupEntry             clip_dedup[CLIP_DEDUP_SIZE];
    uint32_t                   clip_dedup_gen;

    // Shelf packer for BGRA8_sRGB icon / SF Symbol / Apple Color Emoji atlas (1024->2048, 4 px gutter)
    uint16_t                   icon_shelf_x;
    uint16_t                   icon_shelf_y;
    uint16_t                   icon_shelf_h;
    AtlasEntry                 icon_map[ICON_HASH_SIZE];
    uint64_t                   icon_key_hashes[ICON_HASH_SIZE];

    // Async background file/bundle icon rasterizer for live windows
    dispatch_queue_t           icon_urgent_q;
    dispatch_queue_t           icon_prewarm_q;
    pthread_mutex_t            icon_mu;
    bool                       icon_mu_init;
    atomic_bool                icon_shutdown;
    atomic_bool                has_icon_ready_cb;

    // Async serial-queue shader reloader: compiles off the render thread and swaps
    // the library and all eight pipelines atomically under pso_mu. Errors keep the live set.
    pthread_mutex_t            pso_mu;
    bool                       pso_mu_init;
    dispatch_queue_t           shader_reload_q;
    atomic_bool                shader_shutdown;
    uint64_t                   shader_reload_req_seq;
    uint64_t                   shader_reload_gen;
    uint32_t                   shader_reload_state;
    uint32_t                   shader_reload_ms;
    char                       shader_reload_msg[512];
    void                     (*shader_ready_cb)(void *);
    void                      *shader_ready_ctx;
    // The post-pass hook, set from any thread: post_pass_mu is held while it is written and while
    // the render thread calls it, so once ui_metal_set_post_pass returns no call of the old one runs.
    pthread_mutex_t            post_pass_mu;
    UiMetalPostPassFn          post_pass_fn;
    void                      *post_pass_ctx;
    void                     (*icon_ready_cb)(void *);
    void                      *icon_ready_ctx;
    dispatch_queue_t           atlas_wake_q;
    dispatch_group_t           atlas_wake_grp;
    dispatch_source_t          atlas_wake_timer;
    uint64_t                   atlas_wake_gen;
    uint64_t                   atlas_wake_deadline_ns;
    struct { uint64_t key; uint64_t khash; uint16_t w; uint16_t h; uint8_t *rgba; bool urgent; } ready_icons[ICON_READY_CAP];
    uint32_t                   ready_count;
    // A worker's result lands only while its (key, seq) is still here: an evict or reset that
    // drops the entry turns a worker already running into a no-op instead of a resurrection.
    uint32_t                   inflight_icon_count;
    uint32_t                   icon_seq;
    struct { uint64_t key; uint64_t khash; uint32_t seq; bool urgent; } inflight_icons[ICON_INFLIGHT_CAP];

    // New icon texels never reach icon_atlas_tex from the CPU: each frame stages them in its ring
    // slot and blits them in its own command buffer, which the queue orders after every earlier
    // frame's reads of the atlas. icon_upload_n left over at the next frame means a dropped frame.
    id<MTLBuffer>              icon_stage[RING_COUNT];
    uint8_t                   *icon_stage_dst;
    uint32_t                   icon_stage_used;
    uint32_t                   icon_upload_n;
    uint32_t                   icon_idle_frames;
    bool                       icon_stage_short;
    // Render-thread-only: set when an already-ready prewarm icon is promoted to urgent mid-frame.
    bool                       urgent_ready_promoted;
    struct { uint16_t x; uint16_t y; uint16_t w; uint16_t h; uint32_t off; } icon_uploads[ICON_UPLOAD_CAP];

    // Per-ring staging buffers for small R8 glyph uploads blitted before the frame's render pass.
    // glyph_blit_n left over at the next frame means the previous frame dropped before commit.
    id<MTLBuffer>              glyph_stage[RING_COUNT];
    uint8_t                   *glyph_stage_dst;
    uint32_t                   glyph_stage_used;
    uint32_t                   glyph_idle_frames;
    bool                       glyph_stage_short;
    bool                       glyph_budget_short;
    bool                       glyph_budget_active;
    bool                       frame_offscreen;
    bool                       immediate_wake_needed;
    uint8_t                    drop_retry_shift;
    uint32_t                   glyph_raster_n;
    uint64_t                   glyph_raster_ns;
    GlyphBlit                 *glyph_blits;
    uint32_t                   glyph_blit_n;
    uint32_t                   glyph_blit_cap;

    // Reusable scratch buffers for glyph and icon rasterization
    uint8_t                    raster_buf[128 * 128];
    // One persistent bitmap context for glyph rasterization; regrown only when a glyph exceeds it,
    // so steady-state misses allocate no color space, context or backing store. Termy: opaque sRGB,
    // where CoreText smooths text as it does in a window; txb_raster_buf is the coverage read off it.
    CGColorSpaceRef            txb_srgb_space;
    CGContextRef               txb_raster_ctx;
    uint8_t                   *txb_raster_px;
    uint8_t                   *txb_raster_buf;
    // Termy: the last font asked about by font_has_color.
    uint32_t                   color_font_id;
    bool                       color_font;
    uint32_t                   txb_raster_w;
    uint32_t                   txb_raster_h;
    uint8_t                    icon_raster_buf[128 * 128 * 4];
    mach_timebase_info_data_t  tb;
    UiMetalTrace               trace;
};

static inline uint64_t now_ns(const UiMetal *m) {
    uint64_t t = mach_absolute_time();
    // An unreadable timebase must not divide by zero: a submit latency is still a number, so a
    // ratio of 0/0 reads as nanoseconds being Mach ticks rather than crashing the frame.
    uint64_t numer = m->tb.numer ? (uint64_t)m->tb.numer : 1u;
    uint64_t denom = m->tb.denom ? (uint64_t)m->tb.denom : 1u;
    return (uint64_t)(((__uint128_t)t * (__uint128_t)numer) / (__uint128_t)denom);
}

static inline uint64_t trace_ns_diff(uint64_t t1, uint64_t t0) { return t1 >= t0 ? (t1 - t0) : 0uLL; }
static inline uint32_t trace_ns_to_us(uint64_t ns) {
    uint64_t us = ns / 1000uLL;
    return us > UINT32_MAX ? UINT32_MAX : (uint32_t)us;
}
static inline void trace_width_inc(UiMetal *m, uint32_t slot) {
    atomic_fetch_add_explicit(&m->trace.width[slot], 1uLL, memory_order_relaxed);
}

// Opt-in via BLOOD_UI_METAL_TRACE=1 (interval 120) or <N> (clamped to UI_METAL_TRACE_CAP).
static void trace_init(UiMetalTrace *t) {
    const char *v = getenv("BLOOD_UI_METAL_TRACE");
    if (!v || v[0] < '0' || v[0] > '9') return;
    char *end = NULL;
    unsigned long n = strtoul(v, &end, 10);
    if (end == v || (end && *end != '\0') || n == 0uL) return;
    t->enabled = true;
    t->interval = n == 1uL ? UI_METAL_TRACE_DEFAULT_INTERVAL
        : (n > UI_METAL_TRACE_CAP ? UI_METAL_TRACE_CAP : (uint32_t)n);
    t->win_id = (uint64_t)atomic_fetch_add_explicit(&g_trace_win_seq, 1uLL, memory_order_relaxed) + 1uLL;
    for (uint32_t i = 0u; i < TRACE_W_COUNT; i++) atomic_init(&t->width[i], 0uLL);
}

static void trace_percentiles(const uint32_t *vals, uint32_t n, uint32_t out[4]) {
    if (n == 0u) { out[0] = out[1] = out[2] = out[3] = 0u; return; }
    uint32_t tmp[UI_METAL_TRACE_CAP];
    if (n > UI_METAL_TRACE_CAP) n = UI_METAL_TRACE_CAP;
    memcpy(tmp, vals, (size_t)n * sizeof(uint32_t));
    for (uint32_t i = 1u; i < n; i++) {
        uint32_t v = tmp[i], j = i;
        while (j > 0u && tmp[j - 1u] > v) { tmp[j] = tmp[j - 1u]; j--; }
        tmp[j] = v;
    }
    out[0] = tmp[(uint32_t)(((uint64_t)n * 50uLL + 99uLL) / 100uLL - 1uLL)];
    out[1] = tmp[(uint32_t)(((uint64_t)n * 95uLL + 99uLL) / 100uLL - 1uLL)];
    out[2] = tmp[(uint32_t)(((uint64_t)n * 99uLL + 99uLL) / 100uLL - 1uLL)];
    out[3] = tmp[n - 1u];
}

static void trace_flush_bucket(UiMetal *m, uint32_t bi, bool drain_width) {
    UiMetalTrace *t = &m->trace;
    UiMetalTraceBucket *b = &t->bucket[bi];
    // Width-cache lookups happen renderer-wide during layout (outside live/offscreen frames),
    // so only the renderer's primary bucket (or explicit destroy drain) claims and prints them.
    const uint32_t primary_bi = m->headless ? 1u : 0u;
    const bool emit_width = drain_width || (bi == primary_bi && (b->n > 0u || b->sync_tx > 0u));
    uint64_t w[TRACE_W_COUNT] = { 0 };
    bool any_w = false;
    if (emit_width) {
        for (uint32_t i = 0u; i < TRACE_W_COUNT; i++) {
            w[i] = (uint64_t)atomic_exchange_explicit(&t->width[i], 0uLL, memory_order_relaxed);
            if (w[i] != 0u) any_w = true;
        }
    }
    if (b->n == 0u && b->sync_tx == 0u && !any_w) return;
    uint32_t p[TRACE_PH_COUNT][4], sp[4];
    for (uint32_t k = 0u; k < TRACE_PH_COUNT; k++) trace_percentiles(b->ph[k], b->n, p[k]);
    trace_percentiles(b->sync_us, b->sync_flush_n, sp);
    t->seq++;
    char width_buf[256];
    if (emit_width) {
        snprintf(width_buf, sizeof(width_buf),
            " width_hit=%llu width_miss=%llu width_bypass_len_97_192=%llu "
            "width_bypass_len_193_plus=%llu width_bypass_family=%llu",
            (unsigned long long)w[TRACE_W_HIT], (unsigned long long)w[TRACE_W_MISS],
            (unsigned long long)w[TRACE_W_BYPASS_97_192], (unsigned long long)w[TRACE_W_BYPASS_193_PLUS],
            (unsigned long long)w[TRACE_W_BYPASS_FAMILY]);
    } else {
        width_buf[0] = '\0';
    }
    char line[2048];
    int len = snprintf(
        line, sizeof(line),
        "ui metal trace: win=%llu seq=%llu offscreen=%u n=%u drops=%u "
        "present_us=%u/%u/%u/%u permit_us=%u/%u/%u/%u upload_us=%u/%u/%u/%u "
        "icon_us=%u/%u/%u/%u glyph_us=%u/%u/%u/%u drawable_us=%u/%u/%u/%u "
        "ov_drawable_us=%u/%u/%u/%u encode_commit_us=%u/%u/%u/%u sched_us=%u/%u/%u/%u "
        "offscreen_us=%u/%u/%u/%u base_cand=%llu overlay_cand=%llu "
        "base_runs=%llu overlay_runs=%llu emitted_glyphs=%llu "
        "line_builds=%llu frame_builds=%llu "
        "sync_tx=%llu sync_flush=%llu sync_reasons=%llu/%llu/%llu/%llu/%llu "
        "sync_tx_us=%u/%u/%u/%u%s\n",
        (unsigned long long)t->win_id, (unsigned long long)t->seq, bi, b->n, b->drops,
        p[TRACE_PH_PRESENT][0], p[TRACE_PH_PRESENT][1], p[TRACE_PH_PRESENT][2], p[TRACE_PH_PRESENT][3],
        p[TRACE_PH_PERMIT][0], p[TRACE_PH_PERMIT][1], p[TRACE_PH_PERMIT][2], p[TRACE_PH_PERMIT][3],
        p[TRACE_PH_UPLOAD][0], p[TRACE_PH_UPLOAD][1], p[TRACE_PH_UPLOAD][2], p[TRACE_PH_UPLOAD][3],
        p[TRACE_PH_ICON][0], p[TRACE_PH_ICON][1], p[TRACE_PH_ICON][2], p[TRACE_PH_ICON][3],
        p[TRACE_PH_GLYPH][0], p[TRACE_PH_GLYPH][1], p[TRACE_PH_GLYPH][2], p[TRACE_PH_GLYPH][3],
        p[TRACE_PH_DRAWABLE][0], p[TRACE_PH_DRAWABLE][1], p[TRACE_PH_DRAWABLE][2], p[TRACE_PH_DRAWABLE][3],
        p[TRACE_PH_OV_DRAWABLE][0], p[TRACE_PH_OV_DRAWABLE][1], p[TRACE_PH_OV_DRAWABLE][2], p[TRACE_PH_OV_DRAWABLE][3],
        p[TRACE_PH_ENCODE][0], p[TRACE_PH_ENCODE][1], p[TRACE_PH_ENCODE][2], p[TRACE_PH_ENCODE][3],
        p[TRACE_PH_SCHED][0], p[TRACE_PH_SCHED][1], p[TRACE_PH_SCHED][2], p[TRACE_PH_SCHED][3],
        p[TRACE_PH_OFFSCREEN][0], p[TRACE_PH_OFFSCREEN][1], p[TRACE_PH_OFFSCREEN][2], p[TRACE_PH_OFFSCREEN][3],
        (unsigned long long)b->base_cand, (unsigned long long)b->ov_cand,
        (unsigned long long)b->base_runs, (unsigned long long)b->ov_runs,
        (unsigned long long)b->emitted_glyphs,
        (unsigned long long)b->line_builds, (unsigned long long)b->frame_builds,
        (unsigned long long)b->sync_tx, (unsigned long long)b->sync_flush,
        (unsigned long long)b->sync_reasons[0], (unsigned long long)b->sync_reasons[1],
        (unsigned long long)b->sync_reasons[2], (unsigned long long)b->sync_reasons[3],
        (unsigned long long)b->sync_reasons[4],
        sp[0], sp[1], sp[2], sp[3],
        width_buf
    );
    if (len > 0) {
        size_t nwrite = (size_t)len < sizeof(line) ? (size_t)len : sizeof(line) - 1u;
        (void)fwrite(line, 1u, nwrite, stderr);
        (void)fflush(stderr);
    }
    b->n = 0u;
    b->drops = 0u;
    b->base_cand = b->ov_cand = b->base_runs = b->ov_runs = 0uLL;
    b->emitted_glyphs = b->line_builds = b->frame_builds = 0uLL;
    b->sync_tx = b->sync_flush = 0uLL;
    b->sync_flush_n = 0u;
    memset(b->sync_reasons, 0, sizeof(b->sync_reasons));
}

static void trace_record_frame(UiMetal *m, bool use_offscreen, bool dropped, bool sync_tx,
                               const UiMetalTraceFrame *f) {
    UiMetalTrace *t = &m->trace;
    uint32_t bi = use_offscreen ? 1u : 0u;
    UiMetalTraceBucket *b = &t->bucket[bi];
    // If a prior sync_tx frame deferred its flush at interval/cap and the caller omitted the
    // finalizer, close that batch before recording the next frame so no sample is dropped.
    if (b->n >= t->interval || b->n >= UI_METAL_TRACE_CAP) {
        trace_flush_bucket(m, bi, false);
    }
    for (uint32_t k = 0u; k < TRACE_PH_COUNT; k++) b->ph[k][b->n] = f->ph[k];
    b->n++;
    if (dropped) b->drops++;
    b->base_cand += t->cur.base_cand;
    b->ov_cand += t->cur.ov_cand;
    b->base_runs += t->cur.base_runs;
    b->ov_runs += t->cur.ov_runs;
    b->emitted_glyphs += f->emitted_glyphs;
    b->line_builds += t->cur.line_builds;
    b->frame_builds += t->cur.frame_builds;
    // Defer interval flush on sync_tx (even at interval == UI_METAL_TRACE_CAP) when the bucket
    // matches ui_metal_trace_sync_tx so its finalizer records the tx in the same batch and flushes.
    const bool defer_sync = sync_tx && bi == (m->headless ? 1u : 0u);
    if (b->n >= t->interval && !defer_sync) {
        trace_flush_bucket(m, bi, false);
    }
}

static void trace_finish_drop(UiMetal *m, bool use_offscreen, bool sync_tx,
                              uint64_t t_start, uint64_t phase_t0, uint64_t phase_accum,
                              uint32_t phase_ix, uint32_t emitted_glyphs,
                              UiMetalTraceFrame *f) {
    uint64_t te = now_ns(m);
    f->ph[phase_ix] = trace_ns_to_us(phase_accum + trace_ns_diff(te, phase_t0));
    f->ph[TRACE_PH_PRESENT] = trace_ns_to_us(trace_ns_diff(te, t_start));
    f->emitted_glyphs = emitted_glyphs;
    trace_record_frame(m, use_offscreen, true, sync_tx, f);
}

bool ui_metal_trace_enabled(const UiMetal *m) { return m && m->trace.enabled; }

void ui_metal_trace_sync_tx(UiMetal *m, uint32_t reason_mask, bool flushed, uint64_t flush_ns) {
    if (!m || !__builtin_expect(m->trace.enabled, 0)) return;
    uint32_t bi = m->headless ? 1u : 0u;
    UiMetalTraceBucket *b = &m->trace.bucket[bi];
    b->sync_tx++;
    for (uint32_t i = 0u; i < 5u; i++) {
        if (reason_mask & (1u << i)) b->sync_reasons[i]++;
    }
    if (flushed) {
        b->sync_flush++;
        if (b->sync_flush_n < UI_METAL_TRACE_CAP) {
            b->sync_us[b->sync_flush_n++] = trace_ns_to_us(flush_ns);
        }
    }
    if (b->n >= m->trace.interval) trace_flush_bucket(m, bi, false);
}

static inline float srgb_to_lin(uint8_t c) {
    float s = (float)c / 255.0f;
    return s <= 0.04045f ? s / 12.92f : powf((s + 0.055f) / 1.055f, 2.4f);
}

// Termy: a premultiplied channel without its alpha.
static inline uint8_t straight_u8(uint8_t c, uint8_t a) {
    uint32_t v = ((uint32_t)c * 255u + (uint32_t)a / 2u) / (uint32_t)a;
    return v > 255u ? 255u : (uint8_t)v;
}

static inline MTLStorageMode cpu_tex_storage_mode(id<MTLDevice> dev) {
#if TARGET_OS_IOS
    (void)dev;
    return MTLStorageModeShared;
#else
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
    return dev.hasUnifiedMemory ? MTLStorageModeShared : MTLStorageModeManaged;
#pragma clang diagnostic pop
#endif
}

// The CoreText weight trait of system weight w (0 regular, 1 medium, 2 semibold, 3 bold, 5 light).
static CGFloat weight_trait(uint8_t w) {
    if (w == FACE_LIGHT) return -0.40;
    return w == 0 ? 0.0 : (w == 1 ? 0.23 : (w == 2 ? 0.30 : 0.40));
}

// `base` at weight w, or `base` itself when CoreText has no such weight of it.
static CTFontRef with_weight(CTFontRef base, CGFloat pt, uint8_t w) {
    if (!base || w == 0) return base;
    CGFloat wval = weight_trait(w);
    CFNumberRef wn = CFNumberCreate(NULL, kCFNumberCGFloatType, &wval);
    CFMutableDictionaryRef traits = wn ? CFDictionaryCreateMutable(NULL, 1, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks) : NULL;
    if (traits) CFDictionarySetValue(traits, kCTFontWeightTrait, wn);
    CFMutableDictionaryRef attrs = traits ? CFDictionaryCreateMutable(NULL, 1, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks) : NULL;
    if (attrs) CFDictionarySetValue(attrs, kCTFontTraitsAttribute, traits);
    CTFontDescriptorRef desc = attrs ? CTFontDescriptorCreateWithAttributes(attrs) : NULL;
    CTFontRef weighted = desc ? CTFontCreateCopyWithAttributes(base, pt, NULL, desc) : NULL;
    if (desc) CFRelease(desc);
    if (attrs) CFRelease(attrs);
    if (traits) CFRelease(traits);
    if (wn) CFRelease(wn);
    if (weighted) { CFRelease(base); return weighted; }
    return base;
}

// Applies monospaced / tabular lining figures (kNumberSpacingType, kMonospacedNumbersSelector)
// and case-sensitive layout (kCaseSensitiveLayoutType, kCaseSensitiveLayoutOnSelector) so numeric
// counters and timers never jitter horizontally and ':' sits at digit height instead of dropping.
static CTFontRef with_tabular_digits(CTFontRef base, CGFloat pt) {
    if (!base) return NULL;
    static const int types[2] = { kNumberSpacingType, kCaseSensitiveLayoutType };
    static const int sels[2]  = { kMonospacedNumbersSelector, kCaseSensitiveLayoutOnSelector };
    CFMutableArrayRef farr = CFArrayCreateMutable(NULL, 2, &kCFTypeArrayCallBacks);
    for (int i = 0; i < 2 && farr; i++) {
        int ftype = types[i];
        int fsel = sels[i];
        CFNumberRef fn_type = CFNumberCreate(NULL, kCFNumberIntType, &ftype);
        CFNumberRef fn_sel = CFNumberCreate(NULL, kCFNumberIntType, &fsel);
        const void *fkeys[2] = { kCTFontFeatureTypeIdentifierKey, kCTFontFeatureSelectorIdentifierKey };
        const void *fvals[2] = { fn_type, fn_sel };
        CFDictionaryRef feat = (fn_type && fn_sel) ? CFDictionaryCreate(NULL, fkeys, fvals, 2, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks) : NULL;
        if (feat) CFArrayAppendValue(farr, feat);
        if (feat) CFRelease(feat);
        if (fn_sel) CFRelease(fn_sel);
        if (fn_type) CFRelease(fn_type);
    }
    const void *akeys[1] = { kCTFontFeatureSettingsAttribute };
    const void *avals[1] = { farr };
    CFDictionaryRef attrs = farr ? CFDictionaryCreate(NULL, akeys, avals, 1, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks) : NULL;
    CTFontDescriptorRef desc = attrs ? CTFontDescriptorCreateWithAttributes(attrs) : NULL;
    CTFontRef tab = desc ? CTFontCreateCopyWithAttributes(base, pt, NULL, desc) : NULL;
    if (desc) CFRelease(desc);
    if (attrs) CFRelease(attrs);
    if (farr) CFRelease(farr);
    if (tab) { CFRelease(base); return tab; }
    return base;
}

// Applies a CoreText kCTFontFeatureSettingsAttribute array, consuming base on success.
static CTFontRef with_feature_array(CTFontRef base, CGFloat pt, CFArrayRef features) {
    if (!base || !features || CFArrayGetCount(features) == 0) return base;
    const void *akeys[1] = { kCTFontFeatureSettingsAttribute };
    const void *avals[1] = { features };
    CFDictionaryRef attrs = CFDictionaryCreate(NULL, akeys, avals, 1, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
    CTFontDescriptorRef desc = attrs ? CTFontDescriptorCreateWithAttributes(attrs) : NULL;
    CTFontRef out = desc ? CTFontCreateCopyWithAttributes(base, pt, NULL, desc) : NULL;
    if (desc) CFRelease(desc);
    if (attrs) CFRelease(attrs);
    if (out) { CFRelease(base); return out; }
    return base;
}

// Attaches kCTFontOpticalSizeAttribute = pt to a system-face font so SF switches between its
// Text and Display optical designs at the exact drawn size instead of a fixed default.
static CTFontRef with_optical_size(CTFontRef base, CGFloat pt) {
    if (!base) return NULL;
    CTFontDescriptorRef base_desc = CTFontCopyFontDescriptor(base);
    if (!base_desc) return base;
    CFNumberRef opt = CFNumberCreate(NULL, kCFNumberCGFloatType, &pt);
    const void *keys[1] = { kCTFontOpticalSizeAttribute };
    const void *vals[1] = { opt };
    CFDictionaryRef attrs = opt ? CFDictionaryCreate(NULL, keys, vals, 1, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks) : NULL;
    CTFontDescriptorRef desc = attrs ? CTFontDescriptorCreateCopyWithAttributes(base_desc, attrs) : NULL;
    CTFontRef out = desc ? CTFontCreateWithFontDescriptor(desc, pt, NULL) : NULL;
    if (desc) CFRelease(desc);
    if (attrs) CFRelease(attrs);
    if (opt) CFRelease(opt);
    CFRelease(base_desc);
    if (out) { CFRelease(base); return out; }
    return base;
}

// Caller holds font_mu.
static CTFontRef get_font_locked(UiMetal *m, uint16_t size_milli, uint8_t face) {
    // A zero size is the invalid/non-positive sentinel: draw nothing, never clamp up to 6 pt.
    if (!m || size_milli == 0u) return NULL;
    for (uint32_t i = 0; i < m->font_count; i++) {
        if (m->fonts[i].size_milli == size_milli && m->fonts[i].face == face) {
            m->fonts[i].last_use = ++m->font_clock;
            return m->fonts[i].font;
        }
    }
    CGFloat pt = (CGFloat)size_milli / 16.0;
    if (pt < 6.0) pt = 6.0;
    CTFontRef base = NULL;
    bool system_face = false;
    if (m->faces[face].desc) {
        // A registered face carries its own family and weight; a slot nobody filled is the system face.
        base = CTFontCreateWithFontDescriptor(m->faces[face].desc, pt, NULL);
    }
    if (base) {
        // Registered and made: nothing more to choose.
    } else if (face == FACE_MONO) {
        // The system's fixed-pitch UI face (SF Mono): CTFontCreateWithName never answers NULL for
        // a name it lacks, it substitutes a proportional face, so a name lookup is no fallback.
        system_face = true;
        base = CTFontCreateUIFontForLanguage(kCTFontUIFontUserFixedPitch, pt, NULL);
        if (!base) base = CTFontCreateWithName(CFSTR("Menlo-Regular"), pt, NULL);
    } else if (face == FACE_LIGHT) {
        system_face = true;
        base = CTFontCreateUIFontForLanguage(kCTFontUIFontSystem, pt, NULL);
        base = with_weight(base, pt, FACE_LIGHT);
    } else if (face == FACE_TABULAR_MONO) {
        system_face = true;
        base = CTFontCreateUIFontForLanguage(kCTFontUIFontSystem, pt, NULL);
        base = with_tabular_digits(base, pt);
        if (!base) base = CTFontCreateUIFontForLanguage(kCTFontUIFontUserFixedPitch, pt, NULL);
    } else {
        system_face = true;
        base = CTFontCreateUIFontForLanguage(kCTFontUIFontSystem, pt, NULL);
        base = with_weight(base, pt, face < FACE_MONO ? face : 0);
    }
    if (!base) base = CTFontCreateWithName(CFSTR("Helvetica"), pt, NULL);
    if (!base) return NULL;
    if (system_face) base = with_optical_size(base, pt);
    if (m->faces[face].features) base = with_feature_array(base, pt, m->faces[face].features);
    // The cache always owns the face it returns: a new one takes a free slot, and a full cache
    // releases its coldest face before overwriting it, so a frame never adds an uncached +1
    // reference that nothing ever gives back. Evicting a face leaves the glyph atlas alone: each
    // CTFontRef is mapped via CFEqual to a monotonic 32-bit font_id (never a raw pointer tag), so
    // recreating the same face reuses its cached glyphs while a different face never collides.
    uint32_t slot;
    if (m->font_count < FONT_CACHE_SIZE) {
        slot = m->font_count++;
    } else {
        slot = 0;
        for (uint32_t i = 1; i < m->font_count; i++) {
            if (m->fonts[i].last_use < m->fonts[slot].last_use) slot = i;
        }
        if (m->fonts[slot].font) CFRelease(m->fonts[slot].font);
    }
    m->fonts[slot] = (CachedFont){ size_milli, face, base, ++m->font_clock };
    return base;
}

// Returns a +1 retained CTFontRef so concurrent LRU eviction or face rebinding never frees a
// borrowed font while a caller is measuring, querying metrics, or shaping a run.
static CTFontRef copy_font_with_meta(UiMetal *m, uint16_t size_milli, uint8_t face, bool *out_system_mono, bool *out_has_features) {
    if (out_system_mono) *out_system_mono = false;
    if (out_has_features) *out_has_features = false;
    if (!m || size_milli == 0u) return NULL;
    os_unfair_lock_lock(&m->font_mu);
    CTFontRef font = get_font_locked(m, size_milli, face);
    if (font) CFRetain(font);
    if (out_system_mono) *out_system_mono = (face == FACE_MONO && m->faces[FACE_MONO].desc == NULL);
    if (out_has_features) *out_has_features = (m->faces[face].features != NULL);
    os_unfair_lock_unlock(&m->font_mu);
    return font;
}

static CTFontRef copy_font(UiMetal *m, uint16_t size_milli, uint8_t face) {
    return copy_font_with_meta(m, size_milli, face, NULL, NULL);
}

// Releases every cached multiline frame and drops its text copies.
static void txb_frame_cache_clear(UiMetal *m) {
    if (!m) return;
    os_unfair_lock_lock(&m->txb_frame_mu);
    for (uint32_t i = 0; i < CTFRAME_CACHE_SIZE; i++) {
        if (m->txb_frames[i].frame) CFRelease(m->txb_frames[i].frame);
        if (m->txb_frames[i].text) free(m->txb_frames[i].text);
        m->txb_frames[i] = (CTFrameCacheEntry){ 0 };
    }
    os_unfair_lock_unlock(&m->txb_frame_mu);
}

// Caller holds font_mu. Drops every cached CTFontRef built from slot `face`.
static void evict_cached_fonts_locked(UiMetal *m, uint8_t face) {
    uint32_t kept = 0;
    for (uint32_t i = 0; i < m->font_count; i++) {
        if (m->fonts[i].face == face) {
            if (m->fonts[i].font) CFRelease(m->fonts[i].font);
        } else {
            m->fonts[kept++] = m->fonts[i];
        }
    }
    for (uint32_t i = kept; i < m->font_count; i++) m->fonts[i] = (CachedFont){ 0 };
    m->font_count = kept;
}

// Clears shaped frame/width caches and schedules a glyph-atlas/label/cp_glyph reset next frame.
// Caller must not hold font_mu.
static void invalidate_face_caches(UiMetal *m) {
    txb_frame_cache_clear(m);
    os_unfair_lock_lock(&m->width_mu);
    memset(m->width_cache, 0, sizeof(m->width_cache));
    m->width_gen++;
    os_unfair_lock_unlock(&m->width_mu);
    atomic_fetch_or_explicit(&m->atlas_reset_bits, ATLAS_RESET_OTHER, memory_order_release);
}

// Atomically swaps slot `face`'s descriptor and drops every cached face made from `face` inside
// `font_mu`, then clears cached frames/widths and marks the glyph atlas for reset next frame.
// Preserves `m->faces[face].features` when `desc != NULL`; clears and releases it when
// `desc == NULL` (failed rebind resetting the slot to the fallback system face).
static void replace_face(UiMetal *m, uint8_t face, CTFontDescriptorRef desc) {
    CTFontDescriptorRef old_desc = NULL;
    CFArrayRef old_features = NULL;
    os_unfair_lock_lock(&m->font_mu);
    old_desc = m->faces[face].desc;
    m->faces[face].desc = desc;
    if (!desc) {
        old_features = m->faces[face].features;
        m->faces[face].features = NULL;
    }
    evict_cached_fonts_locked(m, face);
    os_unfair_lock_unlock(&m->font_mu);
    if (old_desc) CFRelease(old_desc);
    if (old_features) CFRelease(old_features);
    invalidate_face_caches(m);
}

// A descriptor for the family (or PostScript name) `name` at system weight w, or NULL when no
// installed font matches.
static CTFontDescriptorRef family_desc(CFStringRef name, uint8_t w) {
    CTFontDescriptorRef found = NULL;
    CFStringRef keys[2] = { kCTFontFamilyNameAttribute, kCTFontNameAttribute };
    for (int k = 0; k < 2 && !found; k++) {
        CGFloat wval = weight_trait(w);
        CFNumberRef wn = CFNumberCreate(NULL, kCFNumberCGFloatType, &wval);
        CFMutableDictionaryRef traits = wn ? CFDictionaryCreateMutable(NULL, 1, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks) : NULL;
        if (traits) CFDictionarySetValue(traits, kCTFontWeightTrait, wn);
        CFMutableDictionaryRef attrs = traits ? CFDictionaryCreateMutable(NULL, 2, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks) : NULL;
        if (attrs) {
            CFDictionarySetValue(attrs, keys[k], name);
            if (k == 0) CFDictionarySetValue(attrs, kCTFontTraitsAttribute, traits);
        }
        CTFontDescriptorRef want = attrs ? CTFontDescriptorCreateWithAttributes(attrs) : NULL;
        if (want) {
            CFSetRef mandatory = CFSetCreate(NULL, (const void **)&keys[k], 1, &kCFTypeSetCallBacks);
            found = CTFontDescriptorCreateMatchingFontDescriptor(want, mandatory);
            if (mandatory) CFRelease(mandatory);
            CFRelease(want);
        }
        if (attrs) CFRelease(attrs);
        if (traits) CFRelease(traits);
        if (wn) CFRelease(wn);
    }
    return found;
}

// The first face in the font file at `path` (.ttf, .otf, .ttc), or NULL when it is not one.
static CTFontDescriptorRef file_desc(const uint8_t *path, uint64_t len) {
    CFURLRef url = CFURLCreateFromFileSystemRepresentation(NULL, path, (CFIndex)len, false);
    if (!url) return NULL;
    CFArrayRef all = CTFontManagerCreateFontDescriptorsFromURL(url);
    CFRelease(url);
    if (!all) return NULL;
    CTFontDescriptorRef first = NULL;
    if (CFArrayGetCount(all) > 0) {
        first = (CTFontDescriptorRef)CFArrayGetValueAtIndex(all, 0);
        if (first) CFRetain(first);
    }
    CFRelease(all);
    return first;
}

// Termy: `desc` slanted, for a weight with FONT_ITALIC (4): the family's own italic, or a 12 degree
// shear when it has none, as Rune draws it. Consumes desc. Not compiled or run on a Mac.
static CTFontDescriptorRef italic_desc(CTFontDescriptorRef desc) {
    CTFontDescriptorRef own = CTFontDescriptorCreateCopyWithSymbolicTraits(desc, kCTFontTraitItalic, kCTFontTraitItalic);
    if (own) {
        CTFontRef font = CTFontCreateWithFontDescriptor(own, 12.0, NULL);
        bool slanted = font && (CTFontGetSymbolicTraits(font) & kCTFontTraitItalic) != 0;
        if (font) CFRelease(font);
        if (slanted) { CFRelease(desc); return own; }
        CFRelease(own);
    }
    CGAffineTransform lean = CGAffineTransformMake(1.0, 0.0, tan(12.0 * M_PI / 180.0), 1.0, 0.0, 0.0);
    CFDataRef matrix = CFDataCreate(NULL, (const UInt8 *)&lean, sizeof(lean));
    const void *keys[1] = { kCTFontMatrixAttribute };
    const void *vals[1] = { matrix };
    CFDictionaryRef attrs = matrix ? CFDictionaryCreate(NULL, keys, vals, 1, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks) : NULL;
    CTFontDescriptorRef sheared = attrs ? CTFontDescriptorCreateCopyWithAttributes(desc, attrs) : NULL;
    if (attrs) CFRelease(attrs);
    if (matrix) CFRelease(matrix);
    if (!sheared) return desc;
    CFRelease(desc);
    return sheared;
}

// Termy: one name of a family list. The generic names are the system's own faces: SF Mono for
// ui-monospace, as Rune takes it.
static CTFontDescriptorRef listed_desc(const char *name, size_t len, bool quoted, uint32_t weight) {
    uint8_t w = (uint8_t)(weight & 3u);
    bool italic = (weight & 4u) != 0u;
    CTFontDescriptorRef desc = NULL;
    if (memchr(name, '/', len)) return file_desc((const uint8_t *)name, len);
    bool mono = !quoted && (strcasecmp(name, "ui-monospace") == 0 || strcasecmp(name, "monospace") == 0);
    bool sans = !quoted && (strcasecmp(name, "system-ui") == 0 || strcasecmp(name, "sans-serif") == 0);
    if (mono || sans) {
        NSFont *font = mono ? [NSFont monospacedSystemFontOfSize:12.0 weight:weight_trait(w)] : [NSFont systemFontOfSize:12.0 weight:weight_trait(w)];
        if (font) desc = CTFontCopyFontDescriptor((__bridge CTFontRef)font);
    } else {
        CFStringRef family = CFStringCreateWithBytes(NULL, (const UInt8 *)name, (CFIndex)len, kCFStringEncodingUTF8, false);
        if (family) {
            desc = family_desc(family, w);
            CFRelease(family);
        }
    }
    return desc && italic ? italic_desc(desc) : desc;
}

// Termy: `spec` is a CSS family list. The first family there is becomes the face, and the others
// its cascade, where CoreText looks for the characters it lacks.
bool ui_metal_register_face(UiMetal *m, uint32_t face, const uint8_t *spec, uint64_t spec_len, uint32_t weight) {
    if (!m || face < FACE_USER || face >= FACE_SLOTS || !spec || spec_len == 0 || spec_len > 4096) return false;
    if (memchr(spec, 0, (size_t)spec_len) != NULL) return false;
    CTFontDescriptorRef desc = NULL;
    CFMutableArrayRef cascade = CFArrayCreateMutable(NULL, 0, &kCFTypeArrayCallBacks);
    for (uint64_t at = 0; at < spec_len;) {
        char name[4097];
        size_t n = 0;
        uint8_t quote = 0;
        bool quoted = false;
        for (; at < spec_len && (quote || spec[at] != ','); at++) {
            uint8_t c = spec[at];
            if (quote ? c == quote : (c == '"' || c == '\'')) { quoted = true; quote = quote ? 0 : c; continue; }
            if (n == 0 && c == ' ' && !quote) continue;
            name[n++] = (char)c;
        }
        at++;
        while (n > 0 && name[n - 1] == ' ') n--;
        name[n] = 0;
        CTFontDescriptorRef one = n > 0 ? listed_desc(name, n, quoted, weight) : NULL;
        if (!one) continue;
        if (!desc) { desc = one; continue; }
        if (cascade) CFArrayAppendValue(cascade, one);
        CFRelease(one);
    }
    if (desc && cascade && CFArrayGetCount(cascade) > 0) {
        const void *keys[1] = { kCTFontCascadeListAttribute };
        const void *vals[1] = { cascade };
        CFDictionaryRef attrs = CFDictionaryCreate(NULL, keys, vals, 1, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
        CTFontDescriptorRef with = attrs ? CTFontDescriptorCreateCopyWithAttributes(desc, attrs) : NULL;
        if (attrs) CFRelease(attrs);
        if (with) { CFRelease(desc); desc = with; }
    }
    if (cascade) CFRelease(cascade);
    replace_face(m, (uint8_t)face, desc);
    return desc != NULL;
}

// Termy: makes the font in `data` known by its family name to the whole process. The bytes are
// used in place, so they stay valid for the life of the process. Not compiled or run on a Mac.
uint64_t blood_ui_add_font(const uint8_t *data, uint64_t len) {
    if (!data || len == 0u) return 0u;
    CGDataProviderRef bytes = CGDataProviderCreateWithData(NULL, data, (size_t)len, NULL);
    CGFontRef font = bytes ? CGFontCreateWithDataProvider(bytes) : NULL;
    if (bytes) CGDataProviderRelease(bytes);
    if (!font) return 0u;
    CFErrorRef err = NULL;
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
    bool ok = CTFontManagerRegisterGraphicsFont(font, &err);
#pragma clang diagnostic pop
    if (err) CFRelease(err);
    CGFontRelease(font);
    return ok ? 1u : 0u;
}

static inline bool is_feature_ws(uint8_t b) {
    return b == ' ' || b == '\t' || b == '\r' || b == '\n';
}

bool ui_metal_set_face_features(UiMetal *m, uint32_t face, const uint8_t *spec, uint64_t spec_len) {
    if (!m || face >= FACE_SLOTS || (face > FACE_TABULAR_MONO && face < FACE_USER) ||
        spec_len > 4096uLL || (spec_len > 0uLL && !spec)) return false;
    if (spec_len > 0uLL && memchr(spec, 0, (size_t)spec_len) != NULL) return false;
    size_t start = 0u;
    size_t end = (size_t)spec_len;
    while (start < end && is_feature_ws(spec[start])) start++;
    while (end > start && is_feature_ws(spec[end - 1u])) end--;
    CFMutableArrayRef arr = NULL;
    if (start < end) {
        arr = CFArrayCreateMutable(NULL, 0, &kCFTypeArrayCallBacks);
        if (!arr) return false;
        size_t pos = start;
        for (;;) {
            size_t comma = pos;
            while (comma < end && spec[comma] != ',') comma++;
            size_t tok_end = (comma == end) ? (size_t)spec_len : comma;
            size_t ts = pos;
            size_t te = comma;
            while (ts < te && is_feature_ws(spec[ts])) ts++;
            while (te > ts && is_feature_ws(spec[te - 1u])) te--;
            if (ts == te || CFArrayGetCount(arr) >= 64) { CFRelease(arr); return false; }
            int val = 1;
            bool has_sign = false;
            if (spec[ts] == '+') { has_sign = true; val = 1; ts++; }
            else if (spec[ts] == '-') { has_sign = true; val = 0; ts++; }
            // Preserve trailing ASCII space padding on 4-byte OpenType tags (e.g. "ROM ").
            while (te - ts < 4u && te < tok_end && spec[te] == ' ') te++;
            if (te - ts < 4u) { CFRelease(arr); return false; }
            uint8_t b0 = spec[ts];
            if (b0 < 0x21u || b0 > 0x7Eu || b0 == '+' || b0 == '-' || b0 == ',' || b0 == '=') {
                CFRelease(arr); return false;
            }
            bool saw_space = false;
            for (size_t k = 1u; k < 4u; k++) {
                uint8_t b = spec[ts + k];
                if (b < 0x20u || b > 0x7Eu || b == ',' || b == '=') { CFRelease(arr); return false; }
                if (b == ' ') saw_space = true;
                else if (saw_space) { CFRelease(arr); return false; }
            }
            const uint8_t *tag_ptr = spec + ts;
            ts += 4u;
            if (ts < te) {
                if (has_sign || spec[ts] != '=') { CFRelease(arr); return false; }
                ts++;
                size_t dlen = te - ts;
                if (dlen == 0u || dlen > 5u) { CFRelease(arr); return false; }
                uint32_t parsed = 0u;
                for (size_t k = 0u; k < dlen; k++) {
                    uint8_t d = spec[ts + k];
                    if (d < '0' || d > '9') { CFRelease(arr); return false; }
                    parsed = parsed * 10u + (uint32_t)(d - '0');
                    if (parsed > 65535u) { CFRelease(arr); return false; }
                }
                val = (int)parsed;
            }
            CFStringRef tag = CFStringCreateWithBytes(NULL, tag_ptr, 4, kCFStringEncodingASCII, false);
            CFNumberRef num = CFNumberCreate(NULL, kCFNumberIntType, &val);
            const void *fkeys[2] = { kCTFontOpenTypeFeatureTag, kCTFontOpenTypeFeatureValue };
            const void *fvals[2] = { tag, num };
            CFDictionaryRef entry = (tag && num) ? CFDictionaryCreate(NULL, fkeys, fvals, 2, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks) : NULL;
            if (entry) CFArrayAppendValue(arr, entry);
            if (entry) CFRelease(entry);
            if (num) CFRelease(num);
            if (tag) CFRelease(tag);
            if (!entry) { CFRelease(arr); return false; }
            if (comma == end) break;
            pos = comma + 1u;
        }
    }
    CFArrayRef old_features = NULL;
    os_unfair_lock_lock(&m->font_mu);
    old_features = m->faces[face].features;
    m->faces[face].features = arr;
    evict_cached_fonts_locked(m, (uint8_t)face);
    os_unfair_lock_unlock(&m->font_mu);
    if (old_features) CFRelease(old_features);
    invalidate_face_caches(m);
    return true;
}

// Exact size quantization (INTERFACE §1.4): floor(size_pt * 16 + 0.5), clamped to 1..65535,
// matching ui.engine.size_pt_to_milli in pkg/ui/gpu/abi.blood bit-for-bit for finite sizes. Invalid/non-finite sizes return 0.
static uint16_t txb_size_milli(float size_pt) {
    if (!(size_pt > 0.0f) || !isfinite(size_pt)) return 0u;
    if (size_pt >= 4095.9375f) return 65535u;
    long long sm = llround((double)size_pt * 16.0);
    if (sm < 1) sm = 1;
    return (uint16_t)sm;
}

// CoreText ascent, descent (positive), leading and cap height in points of slot `face` at
// exactly `size_pt`, from the same CTFont TextRun drawing uses. No Objective-C objects.
bool ui_metal_font_metrics(UiMetal *m, float size_pt, uint32_t face, float out[4]) {
    if (!m || !out) return false;
    uint16_t sm = txb_size_milli(size_pt);
    if (sm == 0u) return false;
    uint8_t slot = face < FACE_SLOTS ? (uint8_t)face : 0u;
    CTFontRef font = copy_font(m, sm, slot);
    if (!font) return false;
    out[0] = (float)CTFontGetAscent(font);
    out[1] = (float)CTFontGetDescent(font);
    out[2] = (float)CTFontGetLeading(font);
    out[3] = (float)CTFontGetCapHeight(font);
    CFRelease(font);
    return true;
}

// Termy: how far under the top of a line `h` pixels high its baseline sits, as Rune's layout puts
// it: ascent and descent in whole pixels, the space above them rounded down.
static float baseline_in(float asc_px, float desc_px, float h_px) {
    float a = roundf(asc_px), d = roundf(desc_px);
    return a + floorf((h_px - (a + d)) * 0.5f);
}

// Termy: where a line's ink sits, as rune::text::ink measures it, at eight times the size: in
// points, x from the pen's start and y from the top of a line `line_h` high. Colour glyphs count
// with their bitmap's box. Not compiled or run on a Mac.
bool ui_metal_text_ink(UiMetal *m, const uint8_t *text, uint64_t len, float size_pt, uint32_t face, float line_h, float out[4]) {
    if (!m || !text || len == 0u || len > 4096u || !(size_pt > 0.0f) || !isfinite(size_pt) || !isfinite(line_h)) return false;
    const float over = 8.0f;
    CTFontRef font = copy_font(m, txb_size_milli(size_pt * over), face < FACE_SLOTS ? (uint8_t)face : 0u);
    CFStringRef str = font ? CFStringCreateWithBytes(NULL, text, (CFIndex)len, kCFStringEncodingUTF8, false) : NULL;
    const void *keys[1] = { kCTFontAttributeName };
    const void *vals[1] = { font };
    CFDictionaryRef attrs = str ? CFDictionaryCreate(NULL, keys, vals, 1, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks) : NULL;
    CFAttributedStringRef astr = attrs ? CFAttributedStringCreate(NULL, str, attrs) : NULL;
    CTLineRef line = astr ? CTLineCreateWithAttributedString(astr) : NULL;
    bool any = false;
    if (line) {
        CGRect ink = CTLineGetBoundsWithOptions(line, kCTLineBoundsUseGlyphPathBounds);
        if (CGRectIsNull(ink) || ink.size.width <= 0.0 || ink.size.height <= 0.0) {
            // A colour glyph has no path; its image's box comes from the font.
            CFArrayRef runs = CTLineGetGlyphRuns(line);
            ink = CGRectNull;
            for (CFIndex i = 0; i < CFArrayGetCount(runs); i++) {
                CTRunRef run = (CTRunRef)CFArrayGetValueAtIndex(runs, i);
                CTFontRef rf = (CTFontRef)CFDictionaryGetValue(CTRunGetAttributes(run), kCTFontAttributeName);
                for (CFIndex g = 0; rf && g < CTRunGetGlyphCount(run); g++) {
                    CGGlyph glyph = 0;
                    CGPoint at = CGPointZero;
                    CTRunGetGlyphs(run, CFRangeMake(g, 1), &glyph);
                    CTRunGetPositions(run, CFRangeMake(g, 1), &at);
                    CGRect box = CTFontGetBoundingRectsForGlyphs(rf, kCTFontOrientationDefault, &glyph, NULL, 1);
                    if (box.size.width > 0.0 && box.size.height > 0.0) ink = CGRectUnion(ink, CGRectOffset(box, at.x, at.y));
                }
            }
        }
        if (!CGRectIsNull(ink) && ink.size.width > 0.0 && ink.size.height > 0.0) {
            float base = baseline_in((float)CTFontGetAscent(font), (float)CTFontGetDescent(font), line_h * over);
            float x0 = floorf((float)CGRectGetMinX(ink)), x1 = ceilf((float)CGRectGetMaxX(ink));
            float y0 = base - ceilf((float)CGRectGetMaxY(ink)), y1 = base - floorf((float)CGRectGetMinY(ink));
            out[0] = x0 / over; out[1] = y0 / over; out[2] = (x1 - x0) / over; out[3] = (y1 - y0) / over;
            any = true;
        }
        CFRelease(line);
    }
    if (astr) CFRelease(astr);
    if (attrs) CFRelease(attrs);
    if (str) CFRelease(str);
    if (font) CFRelease(font);
    return any;
}

static inline uint64_t fnv1a_bytes(const uint8_t *bytes, uint32_t len) {
    uint64_t h = 14695981039346656037uLL;
    for (uint32_t i = 0; i < len; i++) {
        h = (h ^ bytes[i]) * 1099511628211uLL;
    }
    return h == 0 ? 1uLL : h;
}

static uint64_t txb_frame_hash(const uint8_t *text, uint32_t len, uint16_t size_milli,
                               uint8_t face, uint64_t width_milli, uint64_t height_milli) {
    uint64_t h = fnv1a_bytes(text, len);
    h = (h ^ (uint64_t)len) * 1099511628211uLL;
    h = (h ^ size_milli) * 1099511628211uLL;
    h = (h ^ face) * 1099511628211uLL;
    h = (h ^ width_milli) * 1099511628211uLL;
    h = (h ^ height_milli) * 1099511628211uLL;
    return h;
}

// Returns a retained cached frame for the exact key, or NULL. Four-slot linear probing keeps
// lookups bounded while avoiding direct-map thrash between two nearby labels.
static CTFrameRef txb_frame_cache_lookup(UiMetal *m, const uint8_t *text, uint32_t len,
                                         uint16_t size_milli, uint8_t face,
                                         uint64_t width_milli, uint64_t height_milli) {
    if (!m || !text || len == 0) return NULL;
    uint64_t h = txb_frame_hash(text, len, size_milli, face, width_milli, height_milli);
    uint32_t base = (uint32_t)(h & (CTFRAME_CACHE_SIZE - 1));
    CTFrameRef found = NULL;
    os_unfair_lock_lock(&m->txb_frame_mu);
    for (uint32_t i = 0; i < 4; i++) {
        CTFrameCacheEntry *e = &m->txb_frames[(base + i) & (CTFRAME_CACHE_SIZE - 1)];
        if (!e->used) break;
        if (e->hash == h && e->len == len && e->size_milli == size_milli && e->face == face &&
            e->width_milli == width_milli && e->height_milli == height_milli &&
            e->frame && e->text && memcmp(e->text, text, len) == 0) {
            e->last_use = ++m->txb_frame_clock;
            found = (CTFrameRef)CFRetain(e->frame);
            break;
        }
    }
    os_unfair_lock_unlock(&m->txb_frame_mu);
    return found;
}

// Stores a retained frame and a full copy of its text, evicting the coldest probed entry when
// the four-slot window is full. Copy failure simply skips caching; rendering still proceeds.
static void txb_frame_cache_store(UiMetal *m, const uint8_t *text, uint32_t len,
                                  uint16_t size_milli, uint8_t face,
                                  uint64_t width_milli, uint64_t height_milli,
                                  CTFrameRef frame) {
    if (!m || !text || len == 0 || !frame) return;
    uint8_t *copy = malloc(len);
    if (!copy) return;
    memcpy(copy, text, len);
    uint64_t h = txb_frame_hash(text, len, size_milli, face, width_milli, height_milli);
    uint32_t base = (uint32_t)(h & (CTFRAME_CACHE_SIZE - 1));
    os_unfair_lock_lock(&m->txb_frame_mu);
    uint32_t slot = base;
    uint64_t oldest = UINT64_MAX;
    for (uint32_t i = 0; i < 4; i++) {
        uint32_t at = (base + i) & (CTFRAME_CACHE_SIZE - 1);
        CTFrameCacheEntry *e = &m->txb_frames[at];
        if (!e->used) { slot = at; break; }
        if (e->last_use < oldest) { oldest = e->last_use; slot = at; }
    }
    CTFrameCacheEntry *dst = &m->txb_frames[slot];
    if (dst->frame) CFRelease(dst->frame);
    if (dst->text) free(dst->text);
    CFRetain(frame);
    *dst = (CTFrameCacheEntry){
        .hash = h, .width_milli = width_milli, .height_milli = height_milli,
        .last_use = ++m->txb_frame_clock, .len = len, .size_milli = size_milli,
        .face = face, .used = true, .text = copy, .frame = frame,
    };
    os_unfair_lock_unlock(&m->txb_frame_mu);
}

typedef struct {
    CFIndex lo;
    CFIndex hi;
    double x;
    double w;
    size_t vis;
    bool rtl;
} UiCtRun;

static int ui_ct_run_cmp_lo(const void *a, const void *b) {
    const UiCtRun *ra = (const UiCtRun *)a;
    const UiCtRun *rb = (const UiCtRun *)b;
    return (ra->lo < rb->lo) ? -1 : (ra->lo > rb->lo) ? 1 : 0;
}

// Resolve CoreText's natural (UAX #9 P2/P3) base direction for a mixed-direction line.
// Fast-paths common ASCII/Hebrew/Arabic/LRM/RLM scalars outside U+2066..U+2068..U+2069 isolates;
// falls back to CoreText's own L1 trailing-space direction for any other leading non-ASCII scalar.
// Returns false if the probe line cannot be built or does not cover the appended space.
static bool ui_ct_line_base_rtl(const uint8_t *text, uint64_t len, NSString *string,
                                CTFontRef font, bool *out_rtl) {
    uint32_t iso = 0;
    uint64_t i = 0;
    while (i < len) {
        uint8_t b0 = text[i];
        if (b0 < 0x80u) {
            if (iso == 0 && ((b0 >= 'A' && b0 <= 'Z') || (b0 >= 'a' && b0 <= 'z'))) {
                *out_rtl = false;
                return true;
            }
            i += 1;
            continue;
        }
        uint32_t cp = 0;
        uint64_t step = 0;
        if ((b0 & 0xE0u) == 0xC0u && i + 1 < len) {
            cp = ((uint32_t)(b0 & 0x1Fu) << 6) | (uint32_t)(text[i + 1] & 0x3Fu);
            step = 2;
        } else if ((b0 & 0xF0u) == 0xE0u && i + 2 < len) {
            cp = ((uint32_t)(b0 & 0x0Fu) << 12) | ((uint32_t)(text[i + 1] & 0x3Fu) << 6) |
                 (uint32_t)(text[i + 2] & 0x3Fu);
            step = 3;
        } else if ((b0 & 0xF8u) == 0xF0u && i + 3 < len) {
            cp = ((uint32_t)(b0 & 0x07u) << 18) | ((uint32_t)(text[i + 1] & 0x3Fu) << 12) |
                 ((uint32_t)(text[i + 2] & 0x3Fu) << 6) | (uint32_t)(text[i + 3] & 0x3Fu);
            step = 4;
        } else {
            return false;
        }
        i += step;
        if (cp >= 0x2066u && cp <= 0x2068u) {
            if (iso < UINT32_MAX) iso++;
            continue;
        }
        if (cp == 0x2069u) {
            if (iso > 0) iso--;
            continue;
        }
        if (iso > 0) continue;
        if (cp == 0x200Eu) { *out_rtl = false; return true; }
        if (cp == 0x200Fu) { *out_rtl = true; return true; }
        if ((cp >= 0x05D0u && cp <= 0x05EAu) ||
            (cp >= 0x0621u && cp <= 0x063Au) ||
            (cp >= 0x0641u && cp <= 0x064Au)) {
            *out_rtl = true;
            return true;
        }
        NSString *probe = [string stringByAppendingString:@" "];
        NSAttributedString *pattr = probe ? [[NSAttributedString alloc] initWithString:probe
            attributes:@{ (__bridge NSString *)kCTFontAttributeName: (__bridge id)font }] : nil;
        CTLineRef pline = pattr ? CTLineCreateWithAttributedString((__bridge CFAttributedStringRef)pattr) : NULL;
        if (!pline) return false;
        bool found = false;
        bool rtl = false;
        CFIndex target = (CFIndex)string.length;
        CFArrayRef pruns = CTLineGetGlyphRuns(pline);
        CFIndex prc = pruns ? CFArrayGetCount(pruns) : 0;
        for (CFIndex k = 0; k < prc; ++k) {
            CTRunRef run = (CTRunRef)CFArrayGetValueAtIndex(pruns, k);
            CFRange rng = CTRunGetStringRange(run);
            if (target >= rng.location && target < rng.location + rng.length) {
                rtl = (CTRunGetStatus(run) & kCTRunStatusRightToLeft) != 0;
                found = true;
                break;
            }
        }
        CFRelease(pline);
        if (!found) return false;
        *out_rtl = rtl;
        return true;
    }
    *out_rtl = false;
    return true;
}

/// One shaped line for hit testing, caret placement, selection and reveal. Each
/// offset names a UTF-8 grapheme boundary, including the end of the line.
/// On mixed-direction lines, line ends and run boundaries use the lower-level
/// (enclosing) run edge so single-caret width, selection, and hit-testing match
/// `pkg/ui/field_offsets.blood` instead of CoreText's split primary offset.
uint64_t ui_metal_field_offsets(UiMetal *m, const uint8_t *text, uint64_t len, float size,
                                uint64_t face, const uint64_t *bytes, uint64_t count,
                                float *out, uint64_t cap) {
    if (!m || !text || !len || len > 1048576 || !bytes || !out || !count || count > cap ||
        !isfinite(size) || size <= 0 || face >= FACE_SLOTS) return 0;
    uint16_t sm = txb_size_milli(size);
    if (sm == 0u) return 0;
    CTFontRef font = copy_font(m, sm, (uint8_t)face);
    if (!font) return 0;
    NSString *string = [[NSString alloc] initWithBytes:text length:len encoding:NSUTF8StringEncoding];
    if (!string) { CFRelease(font); return 0; }
    NSAttributedString *attr = [[NSAttributedString alloc] initWithString:string
        attributes:@{ (__bridge NSString *)kCTFontAttributeName: (__bridge id)font }];
    CTLineRef line = attr ? CTLineCreateWithAttributedString((__bridge CFAttributedStringRef)attr) : NULL;
    if (!line) { CFRelease(font); return 0; }

    UiCtRun stack_runs[32];
    size_t stack_vis[32];
    UiCtRun *heap_runs = NULL;
    size_t *heap_vis = NULL;
    UiCtRun *runs = stack_runs;
    size_t *vis_log = stack_vis;
    size_t nruns = 0;
    double line_x0 = 0.0;
    double line_x1 = 0.0;
    bool mixed = false;
    uint64_t done = 0;

    CFArrayRef ct_runs = CTLineGetGlyphRuns(line);
    CFIndex rc = ct_runs ? CFArrayGetCount(ct_runs) : 0;
    if (rc > 1) {
        bool any_ltr = false;
        bool any_rtl = false;
        bool disordered = false;
        CFIndex prev_lo = 0;
        CFIndex prev_hi = 0;
        for (CFIndex k = 0; k < rc; ++k) {
            CTRunRef run = (CTRunRef)CFArrayGetValueAtIndex(ct_runs, k);
            CFRange rng = CTRunGetStringRange(run);
            bool rtl = (CTRunGetStatus(run) & kCTRunStatusRightToLeft) != 0;
            if (rtl) any_rtl = true; else any_ltr = true;
            if (k > 0 && (rtl ? (rng.location + rng.length != prev_lo) : (rng.location != prev_hi))) {
                disordered = true;
            }
            prev_lo = rng.location;
            prev_hi = rng.location + rng.length;
        }
        mixed = (any_ltr && any_rtl) || disordered;
    }

    if (mixed) {
        size_t need = (size_t)rc;
        if (need > 32u) {
            if (need > SIZE_MAX / sizeof(UiCtRun) || need > SIZE_MAX / sizeof(size_t)) goto cleanup;
            heap_runs = calloc(need, sizeof(UiCtRun));
            heap_vis = calloc(need, sizeof(size_t));
            if (!heap_runs || !heap_vis) goto cleanup;
            runs = heap_runs;
            vis_log = heap_vis;
        }
        double pen = 0.0;
        for (CFIndex k = 0; k < rc; ++k) {
            CTRunRef run = (CTRunRef)CFArrayGetValueAtIndex(ct_runs, k);
            CFRange rng = CTRunGetStringRange(run);
            double rw = CTRunGetTypographicBounds(run, CFRangeMake(0, 0), NULL, NULL, NULL);
            if (rng.location >= 0 && rng.length > 0) {
                CFIndex lo = rng.location;
                CFIndex hi = rng.location + rng.length;
                bool rtl = (CTRunGetStatus(run) & kCTRunStatusRightToLeft) != 0;
                if (nruns > 0 && runs[nruns - 1].rtl == rtl &&
                    (rtl ? (hi == runs[nruns - 1].lo) : (lo == runs[nruns - 1].hi))) {
                    if (rtl) runs[nruns - 1].lo = lo; else runs[nruns - 1].hi = hi;
                    runs[nruns - 1].w += rw;
                } else {
                    runs[nruns] = (UiCtRun){ .lo = lo, .hi = hi, .x = pen, .w = rw, .vis = nruns, .rtl = rtl };
                    nruns++;
                }
            }
            pen += rw;
        }
        if (nruns == 0) {
            mixed = false;
        } else {
            // Anchor to CoreText's own typographic caret coordinate (including any RTL trailing-space
            // shift) rather than positioned glyph coordinates, which can include shaping offsets.
            CFIndex left_idx = runs[0].rtl ? runs[0].hi : runs[0].lo;
            CGFloat left_sec = 0.0;
            CGFloat left_pri = CTLineGetOffsetForStringIndex(line, left_idx, &left_sec);
            line_x0 = fmin((double)left_pri, (double)left_sec) - runs[0].x;
            if (line_x0 != 0.0) {
                for (size_t j = 0; j < nruns; ++j) runs[j].x += line_x0;
            }
            line_x1 = line_x0 + pen;
            qsort(runs, nruns, sizeof(UiCtRun), ui_ct_run_cmp_lo);
            for (size_t r = 0; r < nruns; ++r) vis_log[runs[r].vis] = r;
        }
    }

    CFIndex utf16_len = (CFIndex)string.length;
    bool have_base = false;
    bool base_rtl = false;
    size_t run_cur = 1;
    uint64_t pos = 0;
    CFIndex units = 0;
    for (uint64_t i = 0; i < count; ++i) {
        if (bytes[i] < pos || bytes[i] > len) goto cleanup;
        while (pos < bytes[i]) {
            uint8_t b = text[pos++];
            if ((b & 0xC0u) != 0x80u) units += b >= 0xF0u ? 2 : 1;
        }
        if (mixed && (units == 0 || units == utf16_len)) {
            if (!have_base) {
                if (!ui_ct_line_base_rtl(text, len, string, font, &base_rtl)) goto cleanup;
                have_base = true;
            }
            out[i] = (float)((units == 0) == base_rtl ? line_x1 : line_x0);
            continue;
        }
        if (mixed) {
            while (run_cur < nruns && runs[run_cur].lo < units) run_cur++;
            if (run_cur < nruns && runs[run_cur].lo == units && runs[run_cur - 1].hi == units) {
                const UiCtRun *prev = &runs[run_cur - 1];
                const UiCtRun *cur = &runs[run_cur];
                bool override = false;
                bool use_prev = false;
                if (prev->rtl != cur->rtl) {
                    // Under UAX #9 L2, min(lvl(prev), lvl(cur)) is odd iff prev appears right of cur.
                    bool enc_rtl = prev->vis > cur->vis;
                    use_prev = (prev->rtl == enc_rtl);
                    override = true;
                } else if (prev->vis + 1u != cur->vis && cur->vis + 1u != prev->vis) {
                    // Same parity and visually separated: any intervening run belongs to the deeper side.
                    size_t mid_vis = (prev->vis < cur->vis) ? (prev->vis + 1u) : (cur->vis + 1u);
                    if (vis_log[mid_vis] > run_cur) {
                        use_prev = true;
                        override = true;
                    } else if (vis_log[mid_vis] + 1u < run_cur) {
                        use_prev = false;
                        override = true;
                    }
                }
                if (override) {
                    const UiCtRun *enc = use_prev ? prev : cur;
                    bool right_edge = use_prev ? !enc->rtl : enc->rtl;
                    out[i] = (float)(right_edge ? (enc->x + enc->w) : enc->x);
                    continue;
                }
            }
        }
        out[i] = (float)CTLineGetOffsetForStringIndex(line, units, NULL);
    }
    done = count;

cleanup:
    free(heap_runs);
    free(heap_vis);
    CFRelease(line);
    CFRelease(font);
    return done;
}

static uint64_t text_hash(const uint8_t *text, uint32_t len, uint16_t size_milli, uint8_t face) {
    uint64_t h = fnv1a_bytes(text, len);
    h = (h ^ size_milli) * 1099511628211uLL;
    h = (h ^ face) * 1099511628211uLL;
    return h;
}

// Probe a few neighbors: otherwise two stable labels sharing a slot force
// each other through CoreText on every frame. Forgetting a face clears all
// slots, so the first unused one always ends the search. Callers hold width_mu.
typedef struct {
    WidthCacheEntry *entry;
    uint64_t hash;
    bool hit;
} WidthLookup;

static WidthLookup width_lookup(UiMetal *m, const uint8_t *text, uint32_t len,
                                uint16_t size_milli, uint8_t face) {
    uint64_t h = text_hash(text, len, size_milli, face);
    uint32_t start = (uint32_t)(h ^ (h >> 32));
    for (uint32_t i = 0; i < 4; ++i) {
        WidthCacheEntry *we = &m->width_cache[(start + i) & (WIDTH_CACHE_SIZE - 1u)];
        if (!we->used) return (WidthLookup){ we, h, false };
        if (we->hash == h && we->size_milli == size_milli && we->face == face &&
            we->len == len && memcmp(we->bytes, text, len) == 0) {
            return (WidthLookup){ we, h, true };
        }
    }
    return (WidthLookup){ &m->width_cache[start & (WIDTH_CACHE_SIZE - 1u)], h, false };
}

// Slot faces only. No Objective-C objects or autoreleases on this path.
bool ui_metal_measure_text_cached(UiMetal *m, const uint8_t *text, uint64_t text_len,
                                  float size_pt, uint32_t weight, float *width) {
    if (!m || !text || !text_len || text_len > WIDTH_MAX_BYTES || !width ||
        !(size_pt > 0.0f) || !isfinite(size_pt)) return false;
    uint8_t face = weight < FACE_SLOTS ? (uint8_t)weight : 0;
    uint16_t size_milli = txb_size_milli(size_pt);
    os_unfair_lock_lock(&m->width_mu);
    WidthLookup found = width_lookup(m, text, (uint32_t)text_len, size_milli, face);
    if (found.hit) *width = found.entry->width_pt;
    os_unfair_lock_unlock(&m->width_mu);
    // Count only hits here: misses and length bypasses fall through to ui_metal_measure_text.
    if (found.hit && __builtin_expect(m->trace.enabled, 0)) trace_width_inc(m, TRACE_W_HIT);
    return found.hit;
}

float ui_metal_measure_text(
    UiMetal *m,
    const uint8_t *text, uint64_t text_len,
    float size_pt,
    uint32_t weight,
    const uint8_t *family, uint64_t family_len
) {
    if (!m || !text || text_len == 0 || text_len > 1048576u || !(size_pt > 0.0f) || isnan(size_pt) || isinf(size_pt)) return 0.0f;
    uint16_t size_milli = txb_size_milli(size_pt);
    bool custom_family = family != NULL && family_len > 0 && family_len <= 4096u;
    uint8_t face = (uint8_t)(weight < FACE_SLOTS ? weight : 0u);

    bool cacheable = !custom_family && text_len <= WIDTH_MAX_BYTES;
    uint64_t gen = 0;
    if (cacheable) {
        os_unfair_lock_lock(&m->width_mu);
        WidthLookup found = width_lookup(m, text, (uint32_t)text_len, size_milli, face);
        float hit_pt = found.hit ? found.entry->width_pt : 0.0f;
        gen = m->width_gen;
        os_unfair_lock_unlock(&m->width_mu);
        if (found.hit) {
            if (__builtin_expect(m->trace.enabled, 0)) trace_width_inc(m, TRACE_W_HIT);
            return hit_pt;
        }
        if (__builtin_expect(m->trace.enabled, 0)) trace_width_inc(m, TRACE_W_MISS);
    } else if (__builtin_expect(m->trace.enabled, 0)) {
        trace_width_inc(m, custom_family ? TRACE_W_BYPASS_FAMILY
            : (text_len <= 192u ? TRACE_W_BYPASS_97_192 : TRACE_W_BYPASS_193_PLUS));
    }

    CTFontRef font = NULL;
    if (custom_family) {
        CGFloat pt = (CGFloat)size_milli / 16.0;
        if (pt < 6.0) pt = 6.0;
        CTFontDescriptorRef desc = NULL;
        if (memchr(family, '/', (size_t)family_len) != NULL) {
            desc = file_desc(family, family_len);
        } else {
            CFStringRef fname = CFStringCreateWithBytes(NULL, family, (CFIndex)family_len, kCFStringEncodingUTF8, false);
            if (fname) {
                desc = family_desc(fname, (uint8_t)(weight > 3u ? 3u : weight));
                CFRelease(fname);
            }
        }
        if (desc) {
            font = CTFontCreateWithFontDescriptor(desc, pt, NULL);
            CFRelease(desc);
            if (font && memchr(family, '/', (size_t)family_len) != NULL && weight > 0u) {
                font = with_weight(font, pt, (uint8_t)(weight > 3u ? 3u : weight));
            }
        }
        if (!font) font = copy_font(m, size_milli, (uint8_t)(weight <= FACE_MONO ? weight : 0u));
    } else {
        font = copy_font(m, size_milli, face);
    }
    if (!font) return 0.0f;

    CFStringRef str = CFStringCreateWithBytesNoCopy(NULL, text, (CFIndex)text_len, kCFStringEncodingUTF8, false, kCFAllocatorNull);
    if (!str) {
        CFRelease(font);
        return 0.0f;
    }
    const void *keys[1] = { kCTFontAttributeName };
    const void *vals[1] = { font };
    CFDictionaryRef attrs = CFDictionaryCreate(NULL, keys, vals, 1, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
    CFAttributedStringRef astr = attrs ? CFAttributedStringCreate(NULL, str, attrs) : NULL;
    CTLineRef line = astr ? CTLineCreateWithAttributedString(astr) : NULL;
    double tw = line ? CTLineGetTypographicBounds(line, NULL, NULL, NULL) : 0.0;
    if (line) CFRelease(line);
    if (astr) CFRelease(astr);
    if (attrs) CFRelease(attrs);
    CFRelease(str);
    CFRelease(font);
    float out_pt = tw > 0.0 ? (float)tw : 0.0f;

    if (cacheable) {
        // Look the slot up again under the lock; a face rebound meanwhile (new width_gen)
        // means this width came from the old binding and must not be cached.
        os_unfair_lock_lock(&m->width_mu);
        if (m->width_gen == gen) {
            WidthLookup found = width_lookup(m, text, (uint32_t)text_len, size_milli, face);
            WidthCacheEntry *we = found.entry;
            we->hash = found.hash;
            we->width_pt = out_pt;
            we->size_milli = size_milli;
            we->face = face;
            we->len = (uint8_t)text_len;
            memcpy(we->bytes, text, (size_t)text_len);
            we->used = true;
        }
        os_unfair_lock_unlock(&m->width_mu);
    }
    return out_pt;
}

// In-flight GPU command buffers retain the textures they sample, so mutating a slot is safe for
// already-submitted work. last_frame stores only image IDs, however, so drop its replay descriptor
// when a referenced image or external slot changes. Leave offscreen_fresh intact so an already
// rendered offscreen_tex stays readable without stalling the GPU or eagerly replaying here.
static void invalidate_last_frame_for_image(UiMetal *m, uint32_t img) {
    const UiLastFrame *f = &m->last_frame;
    if (!f->valid) return;
    uint32_t total = f->base_i_count + f->ov_i_count;
    if (total == 0u) return;
    const ImageInst *idst = (const ImageInst *)m->slots[f->ri].images.items;
    if (!idst) return;
    for (uint32_t i = 0u; i < total; i++) {
        if (idst[i].image == img) {
            m->last_frame.valid = false;
            return;
        }
    }
}

static inline bool slot_is_gpu_idle(const UiMetal *m, uint32_t ri);

#define IMAGE_RING_REPLAY_BIT ((uint8_t)(1u << 6))

static uint8_t image_ring_busy_mask(UiMetal *m, uint32_t slot, uint32_t k) {
    uint8_t cur = m->image_ring_mask[slot][k];
    if (cur == 0u) return 0u;
    uint8_t busy = 0u;
    if ((cur & IMAGE_RING_REPLAY_BIT) != 0u && m->replay_pending) busy |= IMAGE_RING_REPLAY_BIT;
    for (uint32_t r = 0u; r < RING_COUNT; r++) {
        uint8_t bit = (uint8_t)(1u << r);
        if ((cur & bit) != 0u && ((m->encode_pending && r == m->encode_ri) || !slot_is_gpu_idle(m, r))) {
            busy |= bit;
        }
    }
    m->image_ring_mask[slot][k] = busy;
    return busy;
}

static void clear_image_ring(UiMetal *m) {
    for (uint32_t i = 0u; i < MAX_IMAGES; i++) {
        for (uint32_t k = 0u; k < RING_COUNT; k++) {
            m->image_ring[i][k] = nil;
            m->image_ring_mask[i][k] = 0u;
        }
        m->image_active[i] = 0u;
    }
}

uint32_t ui_metal_upload_image(UiMetal *m, uint32_t image, const uint8_t *rgba, uint64_t len, uint32_t w, uint32_t h) {
    if (!m || !m->device || !rgba || w == 0 || h == 0 || w > 16384 || h > 16384) return 0;
    if ((uint64_t)w * (uint64_t)h * 4u > len) return 0;
    uint32_t slot;
    if (image == 0) {
        slot = MAX_IMAGES;
        for (uint32_t i = 0; i < MAX_IMAGES; i++) {
            if (!m->images[i]) { slot = i; break; }
        }
        if (slot == MAX_IMAGES) return 0;
    } else if (image <= MAX_IMAGES) {
        slot = image - 1;
    } else {
        return 0;
    }
    // Reuse a GPU-idle same-size ring texture so per-frame updates (e.g. emulator/video
    // framebuffers) never allocate a fresh MTLTexture or write into an in-flight texture.
    id<MTLTexture> tex = nil;
    uint32_t idle_k = RING_COUNT;
    for (uint32_t k = 0u; k < RING_COUNT; k++) {
        if (image_ring_busy_mask(m, slot, k) != 0u) continue;
        id<MTLTexture> cand = m->image_ring[slot][k];
        if (cand && cand.width == w && cand.height == h) {
            tex = cand;
            m->image_active[slot] = (uint8_t)k;
            break;
        }
        if (idle_k == RING_COUNT) idle_k = k;
    }
    if (!tex) {
        MTLTextureDescriptor *td = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatRGBA8Unorm_sRGB width:w height:h mipmapped:NO];
        td.usage = MTLTextureUsageShaderRead;
        td.storageMode = cpu_tex_storage_mode(m->device);
        tex = [m->device newTextureWithDescriptor:td];
        if (!tex) return 0;
        if (idle_k < RING_COUNT) {
            m->image_ring[slot][idle_k] = tex;
            m->image_ring_mask[slot][idle_k] = 0u;
            m->image_active[slot] = (uint8_t)idle_k;
        }
    }
    [tex replaceRegion:MTLRegionMake2D(0, 0, w, h) mipmapLevel:0 withBytes:rgba bytesPerRow:(NSUInteger)w * 4u];
    invalidate_last_frame_for_image(m, slot + 1u);
    m->images[slot] = tex;
    return slot + 1;
}

void ui_metal_release_image(UiMetal *m, uint32_t image) {
    if (!m || image == 0 || image > MAX_IMAGES || !m->images[image - 1]) return;
    invalidate_last_frame_for_image(m, image);
    uint32_t slot = image - 1u;
    m->images[slot] = nil;
    for (uint32_t k = 0u; k < RING_COUNT; k++) {
        m->image_ring[slot][k] = nil;
        m->image_ring_mask[slot][k] = 0u;
    }
    m->image_active[slot] = 0u;
}

// A texture over the IOSurface `surf`, or nil when it is not one 8-bit BGRA or RGBA plane. The
// texture retains the surface, so the slot keeps it alive for as long as it is bound.
static id<MTLTexture> surface_texture(UiMetal *m, IOSurfaceRef surf, bool linear) {
    if (!surf || IOSurfaceGetPlaneCount(surf) > 1) return nil;
    OSType fourcc = IOSurfaceGetPixelFormat(surf);
    MTLPixelFormat fmt;
    if (fourcc == kCVPixelFormatType_32BGRA) fmt = linear ? MTLPixelFormatBGRA8Unorm : MTLPixelFormatBGRA8Unorm_sRGB;
    else if (fourcc == kCVPixelFormatType_32RGBA) fmt = linear ? MTLPixelFormatRGBA8Unorm : MTLPixelFormatRGBA8Unorm_sRGB;
    else return nil;
    size_t w = IOSurfaceGetWidth(surf);
    size_t h = IOSurfaceGetHeight(surf);
    if (w == 0 || h == 0 || w > 16384 || h > 16384) return nil;
    MTLTextureDescriptor *td = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:fmt width:w height:h mipmapped:NO];
    td.usage = MTLTextureUsageShaderRead;
    td.storageMode = cpu_tex_storage_mode(m->device);
    return [m->device newTextureWithDescriptor:td iosurface:surf plane:0];
}

bool ui_metal_set_external(UiMetal *m, uint32_t slot, uint32_t kind, void *object, uint32_t flags) {
    if (!m || !m->device || slot == 0 || slot > UI_MAX_EXTERNAL || !object) return false;
    bool linear = (flags & UI_EXT_LINEAR) != 0;
    id<MTLTexture> tex = nil;
    if (kind == ExternalSource_MetalTexture) {
        id obj = (__bridge id)object;
        if (![obj conformsToProtocol:@protocol(MTLTexture)]) return false;
        id<MTLTexture> given = (id<MTLTexture>)obj;
        // A texture another device made, or one no shader may read, cannot be sampled here.
        if (given.device != m->device || (given.usage & MTLTextureUsageShaderRead) == 0 || given.textureType != MTLTextureType2D) return false;
        tex = given;
    } else if (kind == ExternalSource_PixelBuffer) {
        CVPixelBufferRef pb = (CVPixelBufferRef)object;
        if (CFGetTypeID(pb) != CVPixelBufferGetTypeID()) return false;
        IOSurfaceRef surf = CVPixelBufferGetIOSurface(pb);
        tex = surface_texture(m, surf, linear);
        if (tex && surf) {
            UiExternalOwner *owner = [[UiExternalOwner alloc] init];
            if (!owner) return false;
            owner->pixel_buffer = CVPixelBufferRetain(pb);
            owner->surface = (IOSurfaceRef)CFRetain(surf);
            IOSurfaceIncrementUseCount(surf);
            objc_setAssociatedObject(tex, &kExternalOwnerKey, owner, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
        }
    } else if (kind == ExternalSource_Surface) {
        IOSurfaceRef surf = (IOSurfaceRef)object;
        if (CFGetTypeID(surf) != IOSurfaceGetTypeID()) return false;
        tex = surface_texture(m, surf, linear);
        if (tex) {
            UiExternalOwner *owner = [[UiExternalOwner alloc] init];
            if (!owner) return false;
            owner->surface = (IOSurfaceRef)CFRetain(surf);
            IOSurfaceIncrementUseCount(surf);
            objc_setAssociatedObject(tex, &kExternalOwnerKey, owner, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
        }
    }
    if (!tex) return false;
    invalidate_last_frame_for_image(m, UI_IMAGE_EXTERNAL | slot);
    m->externals[slot - 1] = tex;
    m->ext_premul[slot - 1] = (flags & UI_EXT_PREMULTIPLIED) != 0;
    return true;
}

bool ui_metal_upload_external(UiMetal *m, uint32_t slot, const uint8_t *px, uint64_t len, uint32_t w, uint32_t h, uint64_t row_bytes, uint32_t order) {
    if (!m || !m->device || slot == 0 || slot > UI_MAX_EXTERNAL || !px || w == 0 || h == 0 || w > 16384 || h > 16384) return false;
    if (order != PixelOrder_Rgba8 && order != PixelOrder_Bgra8) return false;
    uint64_t min_row = (uint64_t)w * 4u;
    uint64_t total_stride = 0, prev_rows = 0, need = 0;
    if (row_bytes < min_row || row_bytes > (1uLL << 28) || (row_bytes & 3uLL) != 0uLL ||
        __builtin_mul_overflow((uint64_t)h, row_bytes, &total_stride) ||
        __builtin_mul_overflow((uint64_t)(h - 1u), row_bytes, &prev_rows) ||
        __builtin_add_overflow(prev_rows, min_row, &need) ||
        need > len) {
        return false;
    }
    MTLPixelFormat fmt = order == PixelOrder_Bgra8 ? MTLPixelFormatBGRA8Unorm_sRGB : MTLPixelFormatRGBA8Unorm_sRGB;
    MTLTextureDescriptor *td = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:fmt width:w height:h mipmapped:NO];
    td.usage = MTLTextureUsageShaderRead;
    td.storageMode = cpu_tex_storage_mode(m->device);
    id<MTLTexture> tex = [m->device newTextureWithDescriptor:td];
    if (!tex) return false;
    // A new texture every upload, as for images: a frame still on the GPU keeps the pixels it had.
    [tex replaceRegion:MTLRegionMake2D(0, 0, w, h) mipmapLevel:0 withBytes:px bytesPerRow:(NSUInteger)row_bytes];
    invalidate_last_frame_for_image(m, UI_IMAGE_EXTERNAL | slot);
    m->externals[slot - 1] = tex;
    m->ext_premul[slot - 1] = false;
    return true;
}

bool ui_metal_clear_external(UiMetal *m, uint32_t slot) {
    if (!m || slot == 0 || slot > UI_MAX_EXTERNAL) return false;
    bool had = m->externals[slot - 1] != nil;
    if (had) invalidate_last_frame_for_image(m, UI_IMAGE_EXTERNAL | slot);
    m->externals[slot - 1] = nil;
    m->ext_premul[slot - 1] = false;
    return had;
}

// A reserved coverage texture makes every capacity/allocation failure visible, even when the
// small atlas and hash table are full. Whitespace still has an honestly empty entry.
static const AtlasEntry *glyph_fallback(UiMetal *m) {
    static const AtlasEntry box = { .w = 16, .h = 24, .by = -24, .used = true, .texture = GLYPH_FALLBACK };
    if (!m->glyph_limit_reported) {
        fprintf(stderr, "ui metal: glyph cache or raster limit reached; drawing missing-glyph boxes until atlas reset\n");
        m->glyph_limit_reported = true;
    }
    return &box;
}

static id<MTLTexture> glyph_texture(UiMetal *m, uint16_t texture) {
    if (texture == 0) return m->atlas_tex;
    if (texture == GLYPH_FALLBACK) return m->glyph_fallback_tex;
    return m->large_glyph_tex[texture - 1];
}

// Empty streams need no buffer. This replaces storage, so reserve before
// writing a stream, or move its prefix as grow_glyphs does below.
static bool reserve_instances(UiMetal *m, InstanceBuffer *b, uint64_t need, size_t stride, uint32_t initial) {
    if (need <= b->capacity) return true;
    uint64_t limit = MIN((uint64_t)UINT32_MAX, m->device.maxBufferLength / stride);
    if (need > limit) return false;
    uint64_t cap = b->capacity ? b->capacity : initial;
    while (cap < need) cap *= 2;
    if (cap > limit) cap = limit;
    id<MTLBuffer> next = [m->device newBufferWithLength:cap * stride options:MTLResourceStorageModeShared];
    void *items = next.contents;
    if (!items) return false;
    *b = (InstanceBuffer){ next, items, (uint32_t)cap };
#ifdef UI_METAL_TEST
    m->instance_grows++;
#endif
    return true;
}

// CoreText decides how many glyphs a string emits. Keep their CPU-only texture
// selectors at the end of the same allocation, after the tightly packed GPU
// instances. Copy both prefixes before releasing the old buffer.
static uint16_t *glyph_textures(const InstanceBuffer *b) {
    return (uint16_t *)((GlyphInst *)b->items + b->capacity);
}

static bool grow_glyphs(UiMetal *m, InstanceBuffer *b) {
    InstanceBuffer next = {0};
    if (!reserve_instances(m, &next, (uint64_t)b->capacity + 1, sizeof(GlyphInst) + sizeof(uint16_t), 1024)) return false;
    if (b->capacity) {
        memcpy(next.items, b->items, (size_t)b->capacity * sizeof(GlyphInst));
        memcpy(glyph_textures(&next), glyph_textures(b), (size_t)b->capacity * sizeof(uint16_t));
    }
    *b = next;
    return true;
}

// Preserve painter order across small/large glyphs and overlays; only adjacent texture runs
// coalesce. The per-ring selectors also survive screenshot replays of the last submitted frame.
static void draw_glyphs(UiMetal *m, id<MTLRenderCommandEncoder> enc, uint32_t ri, uint32_t start, uint32_t count) {
    const uint16_t *textures = glyph_textures(&m->slots[ri].glyphs);
    uint32_t end = start + count;
    while (start < end) {
        uint16_t texture = textures[start];
        uint32_t next = start + 1;
        while (next < end && textures[next] == texture) next++;
        [enc setFragmentTexture:glyph_texture(m, texture) atIndex:0];
        [enc drawPrimitives:MTLPrimitiveTypeTriangle vertexStart:0 vertexCount:6 instanceCount:next - start baseInstance:start];
        start = next;
    }
}

// Detaches the armed wake timer and bumps its generation; caller must hold icon_mu
// and cancel the returned source (if non-nil) after unlocking.
static dispatch_source_t atlas_wake_take_locked(UiMetal *m) {
    dispatch_source_t t = m->atlas_wake_timer;
    m->atlas_wake_timer = nil;
    m->atlas_wake_deadline_ns = 0uLL;
    m->atlas_wake_gen++;
    return t;
}

// A single coalesced one-shot timer that fires the icon-ready callback once an overflowed atlas
// becomes cooldown-ready, so an idle window still receives its reset wake.
static void atlas_wake_cancel(UiMetal *m) {
    if (!m || !m->icon_mu_init) return;
    pthread_mutex_lock(&m->icon_mu);
    dispatch_source_t t = atlas_wake_take_locked(m);
    pthread_mutex_unlock(&m->icon_mu);
    if (t) dispatch_source_cancel(t);
}

static bool atlas_wake_schedule(UiMetal *m, uint64_t delay_ns) {
    if (!m || !m->icon_mu_init || atomic_load_explicit(&m->icon_shutdown, memory_order_acquire)) return false;
    if (delay_ns < 1uLL) delay_ns = 1uLL;
    if (delay_ns > (uint64_t)INT64_MAX) delay_ns = (uint64_t)INT64_MAX;
    uint64_t leeway = delay_ns / 16uLL;
    if (leeway > 20000000uLL) leeway = 20000000uLL;
    if (leeway < 1000000uLL) leeway = delay_ns < 1000000uLL ? delay_ns : 1000000uLL;
    dispatch_source_t replaced = nil;
    pthread_mutex_lock(&m->icon_mu);
    if (atomic_load_explicit(&m->icon_shutdown, memory_order_acquire) || !m->icon_ready_cb) {
        pthread_mutex_unlock(&m->icon_mu);
        return false;
    }
    uint64_t now = now_ns(m);
    uint64_t deadline = (delay_ns <= UINT64_MAX - now) ? (now + delay_ns) : UINT64_MAX;
    if (m->atlas_wake_timer != nil) {
        // Never push an armed wake later; only replace it when the new deadline is >1 ms earlier.
        if (m->atlas_wake_deadline_ns <= 1000000uLL ||
            deadline >= m->atlas_wake_deadline_ns - 1000000uLL) {
            pthread_mutex_unlock(&m->icon_mu);
            return false;
        }
    }
    if (!m->atlas_wake_q || !m->atlas_wake_grp) {
        if (!m->atlas_wake_q) {
            dispatch_queue_attr_t attr = dispatch_queue_attr_make_with_qos_class(DISPATCH_QUEUE_SERIAL, QOS_CLASS_USER_INTERACTIVE, 0);
            m->atlas_wake_q = attr ? dispatch_queue_create("blood.ui.atlas.wake", attr) : nil;
        }
        if (!m->atlas_wake_grp) m->atlas_wake_grp = dispatch_group_create();
        if (!m->atlas_wake_q || !m->atlas_wake_grp) {
            pthread_mutex_unlock(&m->icon_mu);
            return false;
        }
    }
    dispatch_source_t t = dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0, 0, m->atlas_wake_q);
    if (!t) {
        pthread_mutex_unlock(&m->icon_mu);
        return false;
    }
    replaced = m->atlas_wake_timer;
    m->atlas_wake_timer = t;
    m->atlas_wake_deadline_ns = deadline;
    uint64_t gen = ++m->atlas_wake_gen;
    dispatch_group_t wg = m->atlas_wake_grp;
    dispatch_source_set_timer(t, dispatch_time(DISPATCH_TIME_NOW, (int64_t)delay_ns), DISPATCH_TIME_FOREVER, leeway);
    dispatch_source_set_event_handler(t, ^{
        if (atomic_load_explicit(&m->icon_shutdown, memory_order_acquire)) return;
        pthread_mutex_lock(&m->icon_mu);
        if (m->atlas_wake_gen != gen) {
            pthread_mutex_unlock(&m->icon_mu);
            return;
        }
        dispatch_source_t done = atlas_wake_take_locked(m);
        void (*cb)(void *) = m->icon_ready_cb;
        void *ctx = m->icon_ready_ctx;
        pthread_mutex_unlock(&m->icon_mu);
        if (done) dispatch_source_cancel(done);
        if (cb) cb(ctx);
    });
    dispatch_group_enter(wg);
    dispatch_source_set_cancel_handler(t, ^{
        dispatch_group_leave(wg);
    });
    dispatch_activate(t);
    pthread_mutex_unlock(&m->icon_mu);
    if (replaced) dispatch_source_cancel(replaced);
    return true;
}

#ifdef UI_METAL_TEST
uint64_t ui_metal_test_device_id(UiMetal *m) { return m->device.registryID; }
uint64_t ui_metal_test_instance_grows(UiMetal *m) { return m->instance_grows; }
bool ui_metal_test_used_metallib(UiMetal *m) { return m->used_metallib; }
uint32_t ui_metal_test_pipeline_count(UiMetal *m) {
    uint32_t count = 0;
    pthread_mutex_lock(&m->pso_mu);
    for (UiPipeline i = 0; i < PIPE_COUNT; i++) if (m->pipelines.state[i]) count++;
    pthread_mutex_unlock(&m->pso_mu);
    return count;
}
uint64_t ui_metal_test_glyph_uploads(UiMetal *m) { return m->glyph_uploads; }
uint32_t ui_metal_test_large_glyph_count(UiMetal *m) { return m->large_glyph_count; }
uint64_t ui_metal_test_frame_builds(UiMetal *m) { return m->txb_frame_builds; }
uint64_t ui_metal_test_label_builds(UiMetal *m) { return m->label_builds; }
uint64_t ui_metal_test_label_trunc_builds(UiMetal *m) { return m->label_trunc_builds; }
uint32_t ui_metal_test_last_clip_count(UiMetal *m) { return m->last_clip_count; }
void ui_metal_test_set_cp_fast_path(UiMetal *m, bool enabled) { m->disable_cp_fast_path = !enabled; }
uint64_t ui_metal_test_raster_grows(UiMetal *m) { return m->txb_raster_grows; }
uint64_t ui_metal_test_cp_ctline_builds(UiMetal *m) { return m->cp_ctline_builds; }
uint32_t ui_metal_test_last_emitted_glyphs(UiMetal *m) { return m->last_emitted_glyphs; }
void ui_metal_test_set_glyph_budget(UiMetal *m, uint32_t min_per_frame, uint64_t budget_ns, bool force) {
    if (!m) return;
    m->test_glyph_budget_min = min_per_frame;
    m->test_glyph_budget_ns = budget_ns;
    m->test_glyph_budget_force = force;
}
bool ui_metal_test_glyph_budget_short(UiMetal *m) { return m ? m->glyph_budget_short : false; }
uint64_t ui_metal_test_last_atlas_reset_ns(UiMetal *m) { return m ? m->last_atlas_reset_ns : 0uLL; }
void ui_metal_test_mark_atlas_overflow(UiMetal *m) {
    if (m) m->atlas_overflowed = true;
}
void ui_metal_test_mark_atlas_other(UiMetal *m) {
    if (m) atomic_fetch_or_explicit(&m->atlas_reset_bits, ATLAS_RESET_OTHER, memory_order_release);
}
void ui_metal_test_schedule_atlas_wake(UiMetal *m, uint64_t delay_ns) {
    (void)atlas_wake_schedule(m, delay_ns);
}
bool ui_metal_test_atlas_wake_armed(UiMetal *m) {
    if (!m || !m->icon_mu_init) return false;
    pthread_mutex_lock(&m->icon_mu);
    bool armed = m->atlas_wake_timer != nil;
    pthread_mutex_unlock(&m->icon_mu);
    return armed;
}
uint64_t ui_metal_test_atlas_wake_gen(UiMetal *m) {
    if (!m || !m->icon_mu_init) return 0uLL;
    pthread_mutex_lock(&m->icon_mu);
    uint64_t gen = m->atlas_wake_gen;
    pthread_mutex_unlock(&m->icon_mu);
    return gen;
}
bool ui_metal_test_budget_active_for_live(UiMetal *m) {
    return m ? atomic_load_explicit(&m->has_icon_ready_cb, memory_order_acquire) : false;
}
void ui_metal_test_set_offscreen_size(UiMetal *m, uint32_t pw, uint32_t ph) {
    if (!m) return;
    m->test_offscreen_w = pw > 16384u ? 16384u : pw;
    m->test_offscreen_h = ph > 16384u ? 16384u : ph;
    atomic_store(&m->offscreen_fresh, false);
    m->offscreen_tex = nil;
}

bool ui_metal_test_atlas_state(UiMetal *m, uint32_t *out_usage, uint32_t *out_storage, bool *out_needs_clear, uint64_t *out_nonzero) {
    if (!m || !m->atlas_tex || !m->device || !m->queue) return false;
    if (out_usage) *out_usage = (uint32_t)m->atlas_tex.usage;
    if (out_storage) *out_storage = (uint32_t)m->atlas_tex.storageMode;
    if (out_needs_clear) *out_needs_clear = m->atlas_needs_clear;
    if (out_nonzero) {
        size_t bytes = (size_t)ATLAS_SIZE * ATLAS_SIZE;
        id<MTLBuffer> buf = [m->device newBufferWithLength:bytes options:MTLResourceStorageModeShared];
        id<MTLCommandBuffer> cb = [m->queue commandBuffer];
        if (!buf || !cb) return false;
        id<MTLBlitCommandEncoder> blit = [cb blitCommandEncoder];
        if (!blit) return false;
        [blit copyFromTexture:m->atlas_tex sourceSlice:0 sourceLevel:0
                 sourceOrigin:MTLOriginMake(0, 0, 0) sourceSize:MTLSizeMake(ATLAS_SIZE, ATLAS_SIZE, 1)
                     toBuffer:buf destinationOffset:0 destinationBytesPerRow:ATLAS_SIZE
          destinationBytesPerImage:bytes];
        [blit endEncoding];
        [cb commit];
        [cb waitUntilCompleted];
        if (cb.status != MTLCommandBufferStatusCompleted) return false;
        const uint8_t *p = (const uint8_t *)buf.contents;
        uint64_t nz = 0;
        for (size_t i = 0; i < bytes; i++) if (p[i] != 0) nz++;
        *out_nonzero = nz;
    }
    return true;
}
bool ui_metal_test_cached_frame_probe(UiMetal *m, double *out_trunc_w) {
    if (!m || !out_trunc_w) return false;
    *out_trunc_w = 0.0;
    CTFrameRef frame = NULL;
    os_unfair_lock_lock(&m->txb_frame_mu);
    for (uint32_t i = 0; i < CTFRAME_CACHE_SIZE; i++) {
        if (m->txb_frames[i].used && m->txb_frames[i].frame) {
            frame = (CTFrameRef)CFRetain(m->txb_frames[i].frame);
            break;
        }
    }
    os_unfair_lock_unlock(&m->txb_frame_mu);
    if (!frame) return false;
    bool ok = false;
    CFArrayRef lines = CTFrameGetLines(frame);
    if (lines && CFArrayGetCount(lines) > 0) {
        CTLineRef ln = (CTLineRef)CFArrayGetValueAtIndex(lines, 0);
        CTLineRef trunc = CTLineCreateTruncatedLine(ln, 12.0, kCTLineTruncationEnd, NULL);
        if (trunc) {
            *out_trunc_w = CTLineGetTypographicBounds(trunc, NULL, NULL, NULL);
            CFRelease(trunc);
            ok = *out_trunc_w > 0.0;
        }
    }
    CFRelease(frame);
    return ok;
}
uint32_t ui_metal_test_size_milli(float size_pt) { return (uint32_t)txb_size_milli(size_pt); }

// Vertical bounds centres (points relative to baseline) of the shaped colon and digit zero of
// `0:` in FACE_TABULAR_MONO at `size_pt`, for the rolling-timer alignment smoke assert.
bool ui_metal_test_tabular_colon(UiMetal *m, float size_pt, float *colon_center, float *zero_center) {
    if (!m || !colon_center || !zero_center) return false;
    uint16_t sm = txb_size_milli(size_pt);
    if (sm == 0u) return false;
    CTFontRef font = copy_font(m, sm, FACE_TABULAR_MONO);
    if (!font) return false;
    CFStringRef str = CFStringCreateWithCString(NULL, "0:", kCFStringEncodingUTF8);
    if (!str) { CFRelease(font); return false; }
    const void *keys[1] = { kCTFontAttributeName };
    const void *vals[1] = { font };
    CFDictionaryRef attrs = CFDictionaryCreate(NULL, keys, vals, 1, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
    CFAttributedStringRef astr = attrs ? CFAttributedStringCreate(NULL, str, attrs) : NULL;
    if (attrs) CFRelease(attrs);
    CFRelease(str);
    CTLineRef line = astr ? CTLineCreateWithAttributedString(astr) : NULL;
    if (astr) CFRelease(astr);
    if (!line) { CFRelease(font); return false; }
    CFArrayRef runs = CTLineGetGlyphRuns(line);
    CFIndex nruns = runs ? CFArrayGetCount(runs) : 0;
    CGGlyph glyphs[8];
    CGPoint positions[8];
    CGRect rects[8];
    float ys[8];
    CFIndex total = 0;
    for (CFIndex r = 0; r < nruns && total < 8; r++) {
        CTRunRef run = (CTRunRef)CFArrayGetValueAtIndex(runs, r);
        CFIndex gn = CTRunGetGlyphCount(run);
        if (gn <= 0) continue;
        if (total + gn > 8) gn = 8 - total;
        CFRange range = CFRangeMake(0, gn);
        CTRunGetGlyphs(run, range, glyphs + total);
        CTRunGetPositions(run, range, positions + total);
        CTFontRef rf = (CTFontRef)CFDictionaryGetValue(CTRunGetAttributes(run), kCTFontAttributeName);
        if (!rf) rf = font;
        CTFontGetBoundingRectsForGlyphs(rf, kCTFontOrientationHorizontal, glyphs + total, rects + total, gn);
        for (CFIndex i = 0; i < gn; i++) {
            ys[total + i] = (float)(positions[total + i].y + rects[i].origin.y + rects[i].size.height * 0.5);
        }
        total += gn;
    }
    CFRelease(line);
    CFRelease(font);
    if (total < 2) return false;
    *zero_center = ys[0];
    *colon_center = ys[1];
    return true;
}

uint32_t ui_metal_test_overlay_state(UiMetal *m) {
    if (!m) return 0u;
    return (m->overlay_layer != nil ? 1u : 0u)
         | (m->overlay_dirty ? 2u : 0u)
         | (m->overlay_allocated ? 4u : 0u);
}
#endif

static void clear_font_ids(UiMetal *m) {
    // This is the render-thread reset after a face rebind or scale change,
    // and also runs on teardown. No line may outlive its font generation.
    for (size_t s = 0; s < LABEL_SETS; s++) {
        for (size_t i = 0; i < LABEL_WAYS; i++) {
            Label *l = &m->labels[s][i];
            if (l->line) CFRelease(l->line);
            if (l->trunc) CFRelease(l->trunc);
            free(l->bytes);
        }
    }
    memset(m->labels, 0, sizeof(m->labels));
    if (m->cp_glyphs) {
        memset(m->cp_glyphs, 0, (size_t)CP_GLYPH_SETS * CP_GLYPH_WAYS * sizeof(CpGlyphEntry));
    }
    for (uint32_t i = 0; i < m->font_id_count; i++) {
        if (m->font_ids[i].attrs) CFRelease(m->font_ids[i].attrs);
        if (m->font_ids[i].font) CFRelease(m->font_ids[i].font);
        m->font_ids[i] = (FontIdEntry){ 0 };
    }
    m->font_id_count = 0;
    m->last_font = NULL;
    m->last_font_id = 0;
    if (m->next_font_id > (UINT32_MAX / 2u)) m->next_font_id = 0;
}

// Assigns a collision-free monotonic 32-bit generation ID to `font` (including transient CoreText
// cascade fallback fonts). While resident, the font is CFRetained so malloc cannot reuse its address.
static uint32_t font_id_for_ctfont(UiMetal *m, CTFontRef font) {
    if (!m || !font) return 0u;
    if (m->last_font == font && m->last_font_id != 0u) return m->last_font_id;
    uint32_t cold = 0u;
    for (uint32_t i = 0; i < m->font_id_count; i++) {
        if (m->font_ids[i].font == font) {
            m->font_ids[i].last_use = ++m->font_id_clock;
            m->last_font = font;
            m->last_font_id = m->font_ids[i].id;
            return m->last_font_id;
        }
        if (m->font_ids[i].last_use < m->font_ids[cold].last_use) cold = i;
    }
    for (uint32_t i = 0; i < m->font_id_count; i++) {
        if (CFEqual(m->font_ids[i].font, font)) {
            m->font_ids[i].last_use = ++m->font_id_clock;
            return m->font_ids[i].id;
        }
    }
    if (m->next_font_id == UINT32_MAX) {
        atomic_fetch_or_explicit(&m->atlas_reset_bits, ATLAS_RESET_OTHER, memory_order_release);
        return 0u;
    }
    uint32_t new_id = ++m->next_font_id;
    uint32_t slot;
    if (m->font_id_count < FONT_ID_CAP) {
        slot = m->font_id_count++;
    } else {
        slot = cold;
        if (m->font_ids[slot].font == m->last_font) {
            m->last_font = NULL;
            m->last_font_id = 0u;
        }
        if (m->font_ids[slot].attrs) CFRelease(m->font_ids[slot].attrs);
        if (m->font_ids[slot].font) CFRelease(m->font_ids[slot].font);
    }
    CFRetain(font);
    m->font_ids[slot] = (FontIdEntry){ .font = font, .attrs = NULL, .id = new_id, .last_use = ++m->font_id_clock };
    m->last_font = font;
    m->last_font_id = new_id;
    return new_id;
}

// Returns a borrowed retained CTFontRef for a live monotonic font_id, or NULL if evicted.
static CTFontRef font_for_id(UiMetal *m, uint32_t font_id) {
    if (!m || font_id == 0u) return NULL;
    if (m->last_font_id == font_id && m->last_font) return m->last_font;
    for (uint32_t i = 0; i < m->font_id_count; i++) {
        if (m->font_ids[i].id == font_id) {
            m->font_ids[i].last_use = ++m->font_id_clock;
            m->last_font = m->font_ids[i].font;
            m->last_font_id = font_id;
            return m->font_ids[i].font;
        }
    }
    return NULL;
}

// Returns a borrowed { kCTFontAttributeName: font } dictionary owned by FontIdEntry (render-thread
// only; valid until the next font_id_for_ctfont eviction or clear_font_ids). Caller does not release.
static CFDictionaryRef font_attrs_for_ctfont(UiMetal *m, CTFontRef font) {
    uint32_t fid = font_id_for_ctfont(m, font);
    if (fid == 0u) return NULL;
    for (uint32_t i = 0; i < m->font_id_count; i++) {
        if (m->font_ids[i].id == fid) {
            if (!m->font_ids[i].attrs) {
                const void *keys[1] = { kCTFontAttributeName };
                const void *vals[1] = { m->font_ids[i].font };
                m->font_ids[i].attrs = CFDictionaryCreate(NULL, keys, vals, 1,
                    &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
            }
            return m->font_ids[i].attrs;
        }
    }
    return NULL;
}

// No atlas allocation in windows without text. The private texture is cleared
// to zero on the GPU before first use and after each atlas reset so
// uninitialized 1 px gutters cannot bleed along glyph edges.
static bool ensure_glyph_atlas(UiMetal *m) {
    if (m->atlas_tex) return true;
    MTLTextureDescriptor *ad = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatR8Unorm width:ATLAS_SIZE height:ATLAS_SIZE mipmapped:NO];
    ad.usage = MTLTextureUsageShaderRead | MTLTextureUsageRenderTarget;
    ad.storageMode = MTLStorageModePrivate;
    id<MTLTexture> atlas = [m->device newTextureWithDescriptor:ad];
    MTLTextureDescriptor *fd = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatR8Unorm width:16 height:24 mipmapped:NO];
    fd.usage = MTLTextureUsageShaderRead;
    fd.storageMode = cpu_tex_storage_mode(m->device);
    id<MTLTexture> fallback = [m->device newTextureWithDescriptor:fd];
    if (!atlas || !fallback) return false;
    uint8_t box[16 * 24] = {0};
    for (uint32_t y = 1; y < 23; y++) for (uint32_t x = 1; x < 15; x++)
        if (x == 1 || x == 14 || y == 1 || y == 22 || x == 1 + y / 2) box[y * 16 + x] = 255;
    [fallback replaceRegion:MTLRegionMake2D(0, 0, 16, 24) mipmapLevel:0 withBytes:box bytesPerRow:16];
    m->atlas_tex = atlas;
    m->atlas_needs_clear = true;
    m->glyph_fallback_tex = fallback;
    return true;
}

static inline bool slot_is_gpu_idle(const UiMetal *m, uint32_t ri) {
    return m && ri < RING_COUNT && m->slot_done[ri] &&
           dispatch_group_wait(m->slot_done[ri], DISPATCH_TIME_NOW) == 0;
}

// Only marks *buf empty (discarding shared physical pages immediately) when gpu_idle is proven for
// its ring slot; otherwise drops only the ARC reference so an in-flight command buffer stays valid.
static void release_idle_buffer(id<MTLBuffer> __strong *buf, bool gpu_idle) {
    if (!buf || !*buf) return;
    if (gpu_idle) [*buf setPurgeableState:MTLPurgeableStateEmpty];
    *buf = nil;
}

// Reserves 4-byte-aligned staging bytes in the current (GPU-idle) ring slot's glyph_stage buffer.
static bool glyph_stage_reserve(UiMetal *m, uint16_t w, uint16_t h, uint32_t *out_off) {
    uint32_t ri = m->ring_ix;
    uint32_t off = (m->glyph_stage_used + 3u) & ~3u;
    size_t bytes = (size_t)w * (size_t)h;
    if (bytes > GLYPH_STAGE_MAX_BYTES || off > GLYPH_STAGE_MAX_BYTES - bytes) return false;
    size_t need = (size_t)off + bytes;
    if (!m->glyph_stage[ri] || m->glyph_stage[ri].length < need) {
        size_t cap = m->glyph_stage[ri] ? m->glyph_stage[ri].length : (size_t)GLYPH_STAGE_INIT_BYTES;
        while (cap < need) cap *= 2u;
        if (cap > GLYPH_STAGE_MAX_BYTES) cap = GLYPH_STAGE_MAX_BYTES;
        id<MTLBuffer> grown = [m->device newBufferWithLength:cap options:MTLResourceStorageModeShared];
        if (!grown || !grown.contents) return false;
        if (m->glyph_stage_dst && m->glyph_stage_used > 0u) {
            memcpy(grown.contents, m->glyph_stage_dst, m->glyph_stage_used);
        }
        release_idle_buffer(&m->glyph_stage[ri], slot_is_gpu_idle(m, ri));
        m->glyph_stage[ri] = grown;
        m->glyph_stage_dst = (uint8_t *)grown.contents;
    }
    if (!m->glyph_stage_dst) return false;
    if (m->glyph_blit_n == m->glyph_blit_cap) {
        uint32_t ncap = m->glyph_blit_cap ? m->glyph_blit_cap * 2u : 512u;
        if (ncap > GLYPH_HASH_SIZE) ncap = GLYPH_HASH_SIZE;
        if (ncap <= m->glyph_blit_cap) return false;
        GlyphBlit *grown = realloc(m->glyph_blits, (size_t)ncap * sizeof(GlyphBlit));
        if (!grown) return false;
        m->glyph_blits = grown;
        m->glyph_blit_cap = ncap;
    }
    *out_off = off;
    return true;
}

// Ensures the persistent bitmap context can hold a gw x gh glyph. Allocates its
// color space, context and backing store once; a larger glyph regrows them, smaller glyphs reuse.
static bool txb_ensure_raster_scratch(UiMetal *m, uint32_t gw, uint32_t gh) {
    if (m->txb_raster_ctx && m->txb_raster_buf && m->txb_raster_w >= gw && m->txb_raster_h >= gh) return true;
    if (!m->txb_srgb_space) {
        m->txb_srgb_space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        if (!m->txb_srgb_space) return false;
    }
    uint32_t nw = m->txb_raster_w > gw ? m->txb_raster_w : gw;
    uint32_t nh = m->txb_raster_h > gh ? m->txb_raster_h : gh;
    if (nw == 0 || nh == 0) return false;
    uint8_t *buf = malloc((size_t)nw * (size_t)nh);
    uint8_t *px = malloc((size_t)nw * (size_t)nh * 4u);
    CGContextRef ctx = (buf && px) ? CGBitmapContextCreate(px, (size_t)nw, (size_t)nh, 8, (size_t)nw * 4u, m->txb_srgb_space,
        (CGBitmapInfo)(kCGBitmapByteOrder32Little | kCGImageAlphaNoneSkipFirst)) : NULL;
    if (!ctx) { free(buf); free(px); return false; }
    if (m->txb_raster_ctx) CGContextRelease(m->txb_raster_ctx);
    free(m->txb_raster_buf);
    free(m->txb_raster_px);
    m->txb_raster_ctx = ctx;
    m->txb_raster_px = px;
    m->txb_raster_buf = buf;
    m->txb_raster_w = nw;
    m->txb_raster_h = nh;
#ifdef UI_METAL_TEST
    m->txb_raster_grows++;
#endif
    return true;
}

static inline uint32_t glyph_raster_min_per_frame(const UiMetal *m) {
#ifdef UI_METAL_TEST
    if (m->test_glyph_budget_min > 0u) return m->test_glyph_budget_min;
#endif
    (void)m;
    return GLYPH_RASTER_MIN_PER_FRAME;
}

static inline uint64_t glyph_raster_budget_ns(const UiMetal *m) {
#ifdef UI_METAL_TEST
    if (m->test_glyph_budget_ns > 0uLL) return m->test_glyph_budget_ns;
#endif
    (void)m;
    return GLYPH_RASTER_BUDGET_NS;
}

// Termy: font smoothing, which CoreText does by growing a glyph's outline: the more, the lighter the
// ink and the larger the text. Rune measured it: five steps of the ink's linear luminance, a radius
// of ppem x (0.0058 + 0.0025 x step), 0.3 pixels at most. Each step a size tells apart has its own
// masks. A person who turned smoothing off (AppleFontSmoothing 0) gets none.
static bool font_smoothing_on(void) {
    static bool on = true;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        id level = [[NSUserDefaults standardUserDefaults] objectForKey:@"AppleFontSmoothing"];
        on = ![level respondsToSelector:@selector(integerValue)] || [level integerValue] != 0;
    });
    return on;
}

static uint32_t smoothing_step(CTFontRef font, float scale, const _Float16 col[4]) {
    float a = (float)col[3];
    if (!font_smoothing_on() || !(a > 0.0f)) return 0u;
    float y = (0.2126f * (float)col[0] + 0.7152f * (float)col[1] + 0.0722f * (float)col[2]) / a;
    uint32_t step = (uint32_t)fminf(fmaxf(roundf(y * 4.0f), 0.0f), 4.0f);
    float ppem = (float)CTFontGetSize(font) * scale;
    // At the largest radius the steps draw alike and share the masks of the lowest one there.
    while (step > 0u && ppem * (0.0058f + 0.0025f * (float)(step - 1u)) >= 0.3f) step--;
    return step;
}

// Termy: the sRGB grays whose linear luminance is 0, a quarter, a half, three quarters and 1.
static const uint8_t smoothing_ink[5] = { 0u, 137u, 188u, 225u, 255u };

static bool font_has_color(UiMetal *m, CTFontRef font, uint32_t font_id) {
    if (m->color_font_id != font_id) {
        m->color_font_id = font_id;
        m->color_font = (CTFontGetSymbolicTraits(font) & kCTFontColorGlyphsTrait) != 0u;
    }
    return m->color_font;
}

// Termy: a colour glyph as a texture of its own, encoded and premultiplied, for glyph_fs to draw as
// it is. nil when it cannot be made.
static id<MTLTexture> raster_color_glyph(UiMetal *m, CTFontRef font, CGGlyph glyph, int px0, int py0, int gw, int gh, float sub_off) {
    if (!m->txb_srgb_space) m->txb_srgb_space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    size_t stride = (size_t)gw * 4u;
    uint8_t *px = calloc((size_t)gh, stride);
    CGContextRef ctx = (px && m->txb_srgb_space) ? CGBitmapContextCreate(px, (size_t)gw, (size_t)gh, 8, stride, m->txb_srgb_space,
        (CGBitmapInfo)(kCGBitmapByteOrder32Little | kCGImageAlphaPremultipliedFirst)) : NULL;
    id<MTLTexture> tex = nil;
    if (ctx) {
        float sc = m->scale;
        CGContextScaleCTM(ctx, sc, sc);
        CGPoint pos = CGPointMake((-(double)px0 + (double)sub_off) / sc, (-(double)py0) / sc);
        CTFontDrawGlyphs(font, &glyph, &pos, 1, ctx);
        CGContextFlush(ctx);
        MTLTextureDescriptor *td = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatBGRA8Unorm width:(NSUInteger)gw height:(NSUInteger)gh mipmapped:NO];
        td.usage = MTLTextureUsageShaderRead;
        td.storageMode = cpu_tex_storage_mode(m->device);
        tex = [m->device newTextureWithDescriptor:td];
        [tex replaceRegion:MTLRegionMake2D(0, 0, (NSUInteger)gw, (NSUInteger)gh) mipmapLevel:0 withBytes:px bytesPerRow:stride];
        CGContextRelease(ctx);
    }
    free(px);
    return tex;
}

static const AtlasEntry *atlas_lookup_or_raster(
    UiMetal *m, CTFontRef font, uint32_t font_id, CGGlyph glyph, uint8_t subbin, uint32_t smoothing
) {
    if (!m->atlas_tex) return NULL;
    if (font_id == 0u) return glyph_fallback(m);
    // Exact collision-free 53-bit key: smoothing step (3) | monotonic font_id (32) | CGGlyph (16) | subpixel bin (2).
    uint64_t key = ((uint64_t)smoothing << 50) | ((uint64_t)font_id << 18) | ((uint64_t)glyph << 2) | (uint64_t)(subbin & 3u);
    uint64_t h = key;
    h = (h ^ (h >> 30)) * 0xbf58476d1ce4e5b9uLL;
    h = (h ^ (h >> 27)) * 0x94d049bb133111ebuLL;
    h ^= h >> 31;
    uint32_t mask = GLYPH_HASH_SIZE - 1;
    uint32_t idx = (uint32_t)(h & mask);
    for (uint32_t probe = 0; probe < 64; probe++) {
        uint32_t slot = (idx + probe) & mask;
        if (!m->glyph_map[slot].used) {
            idx = slot;
            goto miss;
        }
        if (m->glyph_map[slot].key == key) return &m->glyph_map[slot];
    }
    // Never reset mid-frame on pressure; schedule a cooldown-gated reset at the start of a later frame so a working set larger than the cache cannot thrash every frame.
    m->atlas_overflowed = true;
    return glyph_fallback(m);

miss:;
    if (__builtin_expect(m->glyph_budget_short, 0)) return NULL;
    if (m->glyph_budget_active && m->glyph_raster_n >= glyph_raster_min_per_frame(m) &&
        m->glyph_raster_ns >= glyph_raster_budget_ns(m)) {
        m->glyph_budget_short = true;
        return NULL;
    }
    CGRect bb = CTFontGetBoundingRectsForGlyphs(font, kCTFontOrientationHorizontal, &glyph, NULL, 1);
    float sc = m->scale;
    float sub_off = (float)(subbin & 3u) * 0.25f;
    // Check before float-to-int conversion, including pathological font metrics.
    if (!isfinite(bb.origin.x) || !isfinite(bb.origin.y) ||
        !isfinite(bb.size.width) || !isfinite(bb.size.height) ||
        fabs(bb.origin.x * sc) > INT16_MAX || fabs(bb.origin.y * sc) > INT16_MAX ||
        bb.size.width * sc > GLYPH_MAX_PX - 3 || bb.size.height * sc > GLYPH_MAX_PX - 3) goto fallback;
    int px0 = (int)floorf((float)bb.origin.x * sc + sub_off) - 1;
    int py0 = (int)floorf((float)bb.origin.y * sc) - 1;
    int px1 = (int)ceilf((float)(bb.origin.x + bb.size.width) * sc + sub_off) + 1;
    int py1 = (int)ceilf((float)(bb.origin.y + bb.size.height) * sc) + 1;
    if (px0 < INT16_MIN || px0 > INT16_MAX || py1 < -INT16_MAX || py1 > INT16_MAX) goto fallback;
    int gw = px1 - px0;
    int gh = py1 - py0;
    if (gw <= 0 || gh <= 0 || bb.size.width <= 0.0 || bb.size.height <= 0.0) {
        m->glyph_map[idx] = (AtlasEntry){ .key = key, .used = true };
        return &m->glyph_map[idx];
    }
    if (gw > GLYPH_MAX_PX || gh > GLYPH_MAX_PX) goto fallback;
    if (font_has_color(m, font, font_id)) {
        size_t color_bytes = (size_t)gw * (size_t)gh * 4u;
        if (m->large_glyph_count == LARGE_GLYPH_CAP || color_bytes > LARGE_GLYPH_BYTES - m->large_glyph_bytes) {
            m->atlas_overflowed = true;
            goto fallback;
        }
        id<MTLTexture> picture = raster_color_glyph(m, font, glyph, px0, py0, gw, gh, sub_off);
        if (!picture) goto fallback;
        m->large_glyph_tex[m->large_glyph_count++] = picture;
        m->large_glyph_bytes += color_bytes;
        m->glyph_map[idx] = (AtlasEntry){
            .key = key, .w = (uint16_t)gw, .h = (uint16_t)gh, .bx = (int16_t)px0, .by = (int16_t)(-py1),
            .used = true, .texture = (uint16_t)m->large_glyph_count, .color = true,
        };
        return &m->glyph_map[idx];
    }

    bool was_large = gw > 124 || gh > 124;
    bool dedicated = was_large;
    uint16_t ax = 0, ay = 0, texture = 0;
    uint16_t next_sx = m->shelf_x, next_sy = m->shelf_y, next_sh = m->shelf_h;
    uint32_t shelf_base_h = m->shelf_h;
    if (!dedicated) {
        // Compute candidate shelf position; commit only after rasterization & staging succeed.
        // Overflow spills to the bounded dedicated cache instead of wiping live glyphs mid-frame.
        uint32_t x = m->shelf_x, y = m->shelf_y, sh = m->shelf_h;
        if (x + (uint32_t)gw + 1 >= ATLAS_SIZE) { x = 1; y += sh + 1; sh = 0; }
        if (y + (uint32_t)gh + 1 >= ATLAS_SIZE) dedicated = true;
        else {
            ax = (uint16_t)x; ay = (uint16_t)y;
            shelf_base_h = sh;
            next_sx = (uint16_t)(x + (uint32_t)gw + 1);
            next_sy = (uint16_t)y;
            next_sh = (uint16_t)MAX(sh, (uint32_t)gh);
        }
    }
    size_t bytes = (size_t)gw * (size_t)gh;
    if (dedicated) {
        if (m->large_glyph_count == LARGE_GLYPH_CAP ||
            bytes > LARGE_GLYPH_BYTES - m->large_glyph_bytes) {
            if (!was_large) m->atlas_overflowed = true;
            goto fallback;
        }
    }
    if (!txb_ensure_raster_scratch(m, (uint32_t)gw, (uint32_t)gh)) goto fallback;
    CGContextRef ctx = m->txb_raster_ctx;
    uint8_t *scratch = m->txb_raster_buf;
    size_t scratch_stride = m->txb_raster_w;
    size_t px_stride = scratch_stride * 4u;
    // Termy: black ink on white, any other on black: the coverage is how far a pixel went from one
    // to the other.
    uint8_t ink = smoothing_ink[smoothing < 5u ? smoothing : 4u];
    uint8_t paper = ink == 0u ? 255u : 0u;
    uint32_t span = ink == 0u ? 255u : ink;
    for (int y = 0; y < gh; y++) memset(m->txb_raster_px + (size_t)y * px_stride, paper, (size_t)gw * 4u);
    CGContextSaveGState(ctx);
    CGContextSetAllowsAntialiasing(ctx, true);
    CGContextSetShouldAntialias(ctx, true);
    CGContextSetAllowsFontSmoothing(ctx, true);
    CGContextSetShouldSmoothFonts(ctx, font_smoothing_on());
    CGContextSetShouldSubpixelPositionFonts(ctx, true);
    CGContextSetAllowsFontSubpixelPositioning(ctx, true);
    CGFloat gray = (CGFloat)ink / 255.0;
    CGContextSetFillColorSpace(ctx, m->txb_srgb_space);
    CGContextSetFillColor(ctx, (const CGFloat[4]){ gray, gray, gray, 1.0 });
    // The persistent bitmap can be taller than this glyph. Translate the glyph into its top
    // gh rows so packed rows match the old per-glyph context bit-for-bit.
    CGContextTranslateCTM(ctx, 0.0, (CGFloat)(m->txb_raster_h - (uint32_t)gh));
    CGContextScaleCTM(ctx, sc, sc);
    CGPoint pos = CGPointMake((-(double)px0 + (double)sub_off) / sc, (-(double)py0) / sc);
    uint64_t raster_t0 = m->glyph_budget_active ? now_ns(m) : 0uLL;
    CTFontDrawGlyphs(font, &glyph, &pos, 1, ctx);
    CGContextRestoreGState(ctx);
    CGContextFlush(ctx);
    for (int y = 0; y < gh; y++) {
        const uint8_t *from = m->txb_raster_px + (size_t)y * px_stride;
        uint8_t *to = scratch + (size_t)y * scratch_stride;
        for (int x = 0; x < gw; x++) {
            uint32_t green = from[(size_t)x * 4u + 1u];
            uint32_t went = green > paper ? green - paper : paper - green;
            to[x] = went >= span ? 255u : (uint8_t)((went * 255u + span / 2u) / span);
        }
    }
    if (m->glyph_budget_active) {
        uint64_t raster_t1 = now_ns(m);
        uint64_t dt = raster_t1 >= raster_t0 ? raster_t1 - raster_t0 : 0uLL;
        m->glyph_raster_ns += dt ? dt : 1uLL;
        m->glyph_raster_n++;
    }

    // Trim exact-zero outer rasterization padding so GlyphInst bounds match actual ink (glyph_fs
    // uses nearest sampling and treats outside-bitmap texels as 0, and atlas shelves keep a 1 px
    // cleared gutter). This trims atlas area and lets glyphs_inside_clip elide redundant clip slots
    // for glyphs sitting flush against their TextRun box.
    int trim_t = 0, trim_b = gh, trim_l = 0, trim_r = gw;
    while (trim_t < trim_b) {
        const uint8_t *row = scratch + (size_t)trim_t * scratch_stride;
        bool nz = false;
        for (int x = 0; x < gw; x++) if (row[x] != 0u) { nz = true; break; }
        if (nz) break;
        trim_t++;
    }
    if (trim_t == trim_b) {
        m->glyph_map[idx] = (AtlasEntry){ .key = key, .used = true };
        return &m->glyph_map[idx];
    }
    while (trim_b > trim_t) {
        const uint8_t *row = scratch + (size_t)(trim_b - 1) * scratch_stride;
        bool nz = false;
        for (int x = 0; x < gw; x++) if (row[x] != 0u) { nz = true; break; }
        if (nz) break;
        trim_b--;
    }
    while (trim_l < trim_r) {
        bool nz = false;
        for (int y = trim_t; y < trim_b; y++) if (scratch[(size_t)y * scratch_stride + (size_t)trim_l] != 0u) { nz = true; break; }
        if (nz) break;
        trim_l++;
    }
    while (trim_r > trim_l) {
        bool nz = false;
        for (int y = trim_t; y < trim_b; y++) if (scratch[(size_t)y * scratch_stride + (size_t)(trim_r - 1)] != 0u) { nz = true; break; }
        if (nz) break;
        trim_r--;
    }
    const uint8_t *src = scratch + (size_t)trim_t * scratch_stride + (size_t)trim_l;
    gw = trim_r - trim_l;
    gh = trim_b - trim_t;
    px0 += trim_l;
    py1 -= trim_t;
    if (px0 > INT16_MAX || py1 < -INT16_MAX) goto fallback;
    bytes = (size_t)gw * (size_t)gh;
    if (!dedicated) {
        next_sx = (uint16_t)(ax + (uint32_t)gw + 1u);
        next_sh = (uint16_t)MAX(shelf_base_h, (uint32_t)gh);
    }
    if (dedicated) {
        // Freshly allocated texture has never been sampled by any in-flight command buffer.
        // Upload directly from the persistent bitmap scratch with its row stride (avoids a 4 MiB copy).
        MTLTextureDescriptor *td = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatR8Unorm width:(NSUInteger)gw height:(NSUInteger)gh mipmapped:NO];
        td.usage = MTLTextureUsageShaderRead;
        td.storageMode = cpu_tex_storage_mode(m->device);
        id<MTLTexture> tex = [m->device newTextureWithDescriptor:td];
        if (!tex) goto fallback;
        [tex replaceRegion:MTLRegionMake2D(0, 0, (NSUInteger)gw, (NSUInteger)gh) mipmapLevel:0 withBytes:src bytesPerRow:scratch_stride];
        m->large_glyph_tex[m->large_glyph_count++] = tex;
        m->large_glyph_bytes += bytes;
        texture = (uint16_t)m->large_glyph_count;
    } else {
        // Stage into this frame's GPU-idle ring buffer and blit before the render pass so we
        // never CPU-write atlas_tex tiles while earlier command buffers are still sampling them.
        uint32_t stage_off = 0u;
        if (!glyph_stage_reserve(m, (uint16_t)gw, (uint16_t)gh, &stage_off)) {
            // Transient per-frame staging limit: skip caching GLYPH_FALLBACK so the next frame retries without wiping the atlas.
            m->glyph_stage_short = true;
            return glyph_fallback(m);
        }
        for (int y = 0; y < gh; y++) memcpy(m->raster_buf + (size_t)y * (size_t)gw, src + (size_t)y * scratch_stride, (size_t)gw);
        memcpy(m->glyph_stage_dst + stage_off, m->raster_buf, bytes);
        m->glyph_blits[m->glyph_blit_n++] = (GlyphBlit){
            .x = ax, .y = ay, .w = (uint16_t)gw, .h = (uint16_t)gh, .off = stage_off,
        };
        m->glyph_stage_used = stage_off + (uint32_t)bytes;
        m->shelf_x = next_sx;
        m->shelf_y = next_sy;
        m->shelf_h = next_sh;
    }
#ifdef UI_METAL_TEST
    m->glyph_uploads++;
#endif

    // CoreGraphics bitmap origin is bottom-left; top-left Y offset from baseline in screen-down px is -py1.
    m->glyph_map[idx] = (AtlasEntry){
        .key = key,
        .ax = ax, .ay = ay, .w = (uint16_t)gw, .h = (uint16_t)gh,
        .bx = (int16_t)px0, .by = (int16_t)(-py1),
        .used = true, .texture = texture,
    };
    return &m->glyph_map[idx];

fallback:
    m->glyph_map[idx] = *glyph_fallback(m);
    m->glyph_map[idx].key = key;
    return &m->glyph_map[idx];
}

static bool emit_glyph_inst(
    UiMetal *m,
    CTFontRef rf,
    uint32_t font_id,
    bool single_bin,
    CGGlyph glyph,
    float gx_px,
    float gy_px,
    const float shift_px[2],
    float loose,
    const _Float16 col[4],
    uint32_t clip_ix,
    float inv_atlas,
    InstanceBuffer *out_glyphs,
    uint32_t *out_count
) {
    if (!isfinite(gx_px) || !isfinite(gy_px)) return true;
    float floor_x = floorf(gx_px);
    uint8_t subbin = (uint8_t)floorf((gx_px - floor_x) * 4.0f) & 3u;
    if (single_bin) {
        subbin = 0;
        floor_x = roundf(gx_px); // Integer placement matches the unshifted raster.
    }
    const AtlasEntry *e = atlas_lookup_or_raster(m, rf, font_id, glyph, subbin, smoothing_step(rf, m->scale, col));
    if (!e || e->w == 0 || e->h == 0) return true;

    // At rest a glyph is the raster of its quarter-pixel bin on a whole pixel, and its
    // baseline is on a whole pixel: that rounding is what keeps resting text sharp.
    float snap_y = roundf(gy_px);
    if (*out_count == out_glyphs->capacity && !grow_glyphs(m, out_glyphs)) return false;
    glyph_textures(out_glyphs)[*out_count] = e->texture;
    GlyphInst *gi = &((GlyphInst *)out_glyphs->items)[(*out_count)++];
    gi->pos[0] = floor_x + (float)e->bx;
    gi->pos[1] = snap_y + (float)e->by;
    if (shift_px[0] != 0.0f || shift_px[1] != 0.0f || loose != 0.0f) {
        // A run in motion (TextRun.shift) is that same raster moved by the shift, between
        // pixels (glyph_fs), plus the share of the rest's rounding it has let go of
        // (TextRun.loose). Holding all of it, the run arrives exactly on its rest as the
        // shift reaches zero; letting all of it go, it is exactly at rect plus shift.
        gi->pos[0] += shift_px[0] + loose * (gx_px - floor_x - 0.25f * (float)subbin);
        gi->pos[1] += shift_px[1] + loose * (gy_px - snap_y);
    }
    gi->size[0] = (_Float16)e->w;
    gi->size[1] = (_Float16)e->h;
    if (m->run_stretch > 1.0f) {
        // Termy: the pen stood where it would without the stretch. A negative width tells glyph_vs.
        gi->pos[0] = m->run_origin_px + (gi->pos[0] - m->run_origin_px) * m->run_stretch;
        gi->size[0] = (_Float16)(-(float)e->w * m->run_stretch);
    }
    if (e->texture) {
        gi->uv_pos[0] = 0; gi->uv_pos[1] = 0;
        gi->uv_size[0] = 1; gi->uv_size[1] = 1;
    } else {
        gi->uv_pos[0] = (_Float16)((float)e->ax * inv_atlas);
        gi->uv_pos[1] = (_Float16)((float)e->ay * inv_atlas);
        gi->uv_size[0] = (_Float16)((float)e->w * inv_atlas);
        gi->uv_size[1] = (_Float16)((float)e->h * inv_atlas);
    }
    memcpy(&gi->color, col, sizeof(gi->color));
    if (e->color) gi->color = (blood_f16x4){ 0, 0, 0, (_Float16)-col[3] }; // Termy: its opacity alone
    gi->clip_ix = clip_ix;
    return true;
}

static inline bool decode_single_utf8(const uint8_t *s, uint32_t len, uint32_t *out_cp) {
    if (len == 1u) {
        if (s[0] >= 0x80u) return false;
        *out_cp = s[0];
        return true;
    }
    if (len == 2u) {
        if (s[0] < 0xC2u || s[0] > 0xDFu || (s[1] & 0xC0u) != 0x80u) return false;
        *out_cp = ((uint32_t)(s[0] & 0x1Fu) << 6) | (uint32_t)(s[1] & 0x3Fu);
        return true;
    }
    if (len == 3u) {
        if (s[0] < 0xE0u || s[0] > 0xEFu || (s[1] & 0xC0u) != 0x80u || (s[2] & 0xC0u) != 0x80u) return false;
        if ((s[0] == 0xE0u && s[1] < 0xA0u) || (s[0] == 0xEDu && s[1] >= 0xA0u)) return false;
        *out_cp = ((uint32_t)(s[0] & 0x0Fu) << 12) | ((uint32_t)(s[1] & 0x3Fu) << 6) | (uint32_t)(s[2] & 0x3Fu);
        return true;
    }
    if (len == 4u) {
        if (s[0] < 0xF0u || s[0] > 0xF4u || (s[1] & 0xC0u) != 0x80u ||
            (s[2] & 0xC0u) != 0x80u || (s[3] & 0xC0u) != 0x80u) return false;
        if ((s[0] == 0xF0u && s[1] < 0x90u) || (s[0] == 0xF4u && s[1] >= 0x90u)) return false;
        *out_cp = ((uint32_t)(s[0] & 0x07u) << 18) | ((uint32_t)(s[1] & 0x3Fu) << 12) |
                  ((uint32_t)(s[2] & 0x3Fu) << 6) | (uint32_t)(s[3] & 0x3Fu);
        return true;
    }
    return false;
}

// Conservative allowlist of non-combining LTR single-glyph Unicode scalars. Excludes controls,
// combining marks, joiners, variation selectors, BiDi/RTL, Indic/complex scripts, and SMP emoji
// (color emoji in 0x2100..0x2BFF are also filtered by kCTFontColorGlyphsTrait during resolution).
static inline bool is_simple_single_cp(uint32_t cp) {
    if (cp >= 0x0020u && cp <= 0x007Eu) return true;
    if (cp >= 0x00A0u && cp <= 0x02FFu) {
        return cp != 0x00ADu && cp != 0x0132u && cp != 0x0133u && cp != 0x013Fu && cp != 0x0140u &&
               !(cp >= 0x01C4u && cp <= 0x01CCu) && !(cp >= 0x01F1u && cp <= 0x01F3u) &&
               cp != 0x02DEu;
    }
    if (cp >= 0x0370u && cp <= 0x052Fu) return !(cp >= 0x0483u && cp <= 0x0489u);
    if (cp >= 0x1E00u && cp <= 0x1FFFu) return true;
    if ((cp >= 0x2010u && cp <= 0x2027u) || (cp >= 0x2030u && cp <= 0x205Eu)) return true;
    if (cp >= 0x2070u && cp <= 0x20CFu) return true;
    if (cp >= 0x2100u && cp <= 0x2BFFu) return true;
    if ((cp >= 0x2E00u && cp <= 0x3029u) || (cp >= 0x3030u && cp <= 0x3098u) ||
        (cp >= 0x309Bu && cp <= 0x30FFu)) return true;
    if (cp >= 0x3100u && cp <= 0x31FFu) return cp != 0x3164u;
    if (cp >= 0x3400u && cp <= 0x4DBFu) return true;
    if (cp >= 0x4E00u && cp <= 0x9FFFu) return true;
    if (cp >= 0xAC00u && cp <= 0xD7A3u) return true;
    if (cp >= 0xE000u && cp <= 0xF8FFu) return true;
    if (cp >= 0xF900u && cp <= 0xFAFFu) return true;
    if ((cp >= 0xFF01u && cp <= 0xFF9Du) || (cp >= 0xFFA1u && cp <= 0xFFEEu)) return true;
    if ((cp >= 0x1D400u && cp <= 0x1D7FFu) || (cp >= 0x20000u && cp <= 0x2FA1Fu)) return true;
    return false;
}

static bool cp_glyph_lookup(
    UiMetal *m,
    CTFontRef base_font,
    uint32_t base_font_id,
    bool base_has_color,
    bool shape_via_ctline,
    uint32_t cp,
    CpGlyphEntry *out_entry,
    CTFontRef *out_rf
) {
    if (!m || !base_font || base_font_id == 0u) return false;
    if (!m->cp_glyphs) {
        m->cp_glyphs = (CpGlyphEntry *)calloc((size_t)CP_GLYPH_SETS * CP_GLYPH_WAYS, sizeof(CpGlyphEntry));
        if (!m->cp_glyphs) return false;
    }
    uint64_t h = ((uint64_t)base_font_id << 32) | (uint64_t)cp;
    h = (h ^ (h >> 30)) * 0xbf58476d1ce4e5b9uLL;
    h = (h ^ (h >> 27)) * 0x94d049bb133111ebuLL;
    h ^= h >> 31;
    CpGlyphEntry *set = &m->cp_glyphs[(size_t)(h & (CP_GLYPH_SETS - 1u)) * CP_GLYPH_WAYS];
    for (uint32_t i = 0; i < CP_GLYPH_WAYS; i++) {
        CpGlyphEntry item = set[i];
        if (item.status == CP_GLYPH_EMPTY) break;
        if (item.base_font_id == base_font_id && item.codepoint == cp) {
            if (item.status == CP_GLYPH_DEFER) {
                if (i > 0u) {
                    memmove(&set[1], &set[0], (size_t)i * sizeof(CpGlyphEntry));
                    set[0] = item;
                }
                return false;
            }
            CTFontRef rf = (item.res_font_id == base_font_id) ? base_font : font_for_id(m, item.res_font_id);
            if (rf) {
                if (i > 0u) {
                    memmove(&set[1], &set[0], (size_t)i * sizeof(CpGlyphEntry));
                    set[0] = item;
                }
                *out_entry = item;
                *out_rf = rf;
                return true;
            }
            // Resolved fallback font was evicted from font_ids[]; remove stale entry and re-resolve.
            if (i + 1u < CP_GLYPH_WAYS) {
                memmove(&set[i], &set[i + 1u], (size_t)(CP_GLYPH_WAYS - 1u - i) * sizeof(CpGlyphEntry));
            }
            set[CP_GLYPH_WAYS - 1u] = (CpGlyphEntry){ 0 };
            break;
        }
    }

    UniChar u16[2] = { 0, 0 };
    CFIndex u16_n = 1;
    if (cp <= 0xFFFFu) {
        u16[0] = (UniChar)cp;
    } else {
        uint32_t v = cp - 0x10000u;
        u16[0] = (UniChar)(0xD800u | (v >> 10));
        u16[1] = (UniChar)(0xDC00u | (v & 0x3FFu));
        u16_n = 2;
    }
    CGGlyph g[2] = { 0, 0 };
    CTFontRef rf = NULL;
    CTFontRef owned_fb = NULL;
    bool rf_is_color = false;
    bool same_base = false;
    CTLineRef owned_line = NULL;
    bool has_shaped_adv = false;
    double shaped_adv = 0.0;
    bool cache_entry = true;
    if (shape_via_ctline) {
        // User-registered faces (FACE_USER+) can carry default-on morx/GSUB/GPOS rules (for example
        // old-style/proportional substitutions). Resolve each cache miss once through CTLine so we
        // keep the exact shaped glyph and advance (or cache CP_GLYPH_DEFER for multi-glyph,
        // non-zero-offset, RTL, or transformed runs) without bypassing cp_glyphs on steady frames.
        CFStringRef s = CFStringCreateWithCharactersNoCopy(NULL, u16, u16_n, kCFAllocatorNull);
        CFDictionaryRef attrs = s ? font_attrs_for_ctfont(m, base_font) : NULL;
        CFAttributedStringRef astr = (s && attrs) ? CFAttributedStringCreate(NULL, s, attrs) : NULL;
        owned_line = astr ? CTLineCreateWithAttributedString(astr) : NULL;
        if (astr) CFRelease(astr);
        if (s) CFRelease(s);
        if (!owned_line) {
            cache_entry = false;
        } else {
            if (__builtin_expect(m->trace.enabled, 0)) m->trace.cur.line_builds++;
#ifdef UI_METAL_TEST
            m->cp_ctline_builds++;
#endif
            CFArrayRef runs = CTLineGetGlyphRuns(owned_line);
            if (runs && CFArrayGetCount(runs) == 1) {
                CTRunRef ctr = (CTRunRef)CFArrayGetValueAtIndex(runs, 0);
                CTRunStatus st = CTRunGetStatus(ctr);
                if (CTRunGetGlyphCount(ctr) == 1 &&
                    (st & (kCTRunStatusRightToLeft | kCTRunStatusHasNonIdentityMatrix)) == 0) {
                    CGPoint pos = CGPointZero;
                    CTRunGetGlyphs(ctr, CFRangeMake(0, 1), &g[0]);
                    CTRunGetPositions(ctr, CFRangeMake(0, 1), &pos);
                    CFDictionaryRef rattrs = CTRunGetAttributes(ctr);
                    CTFontRef run_font = rattrs
                        ? (CTFontRef)CFDictionaryGetValue(rattrs, kCTFontAttributeName)
                        : NULL;
                    if (run_font && g[0] != 0 && pos.x == 0.0 && pos.y == 0.0) {
                        rf = run_font;
                        same_base = (rf == base_font || CFEqual(rf, base_font));
                        rf_is_color = same_base
                            ? base_has_color
                            : ((CTFontGetSymbolicTraits(rf) & kCTFontColorGlyphsTrait) != 0u);
                        shaped_adv = CTLineGetTypographicBounds(owned_line, NULL, NULL, NULL);
                        has_shaped_adv = true;
                    }
                }
            }
        }
    } else if (CTFontGetGlyphsForCharacters(base_font, u16, g, u16_n) && g[0] != 0 && (u16_n == 1 || g[1] == 0)) {
        rf = base_font;
        same_base = true;
        rf_is_color = base_has_color;
    } else {
        CFStringRef s = CFStringCreateWithCharactersNoCopy(NULL, u16, u16_n, kCFAllocatorNull);
        owned_fb = s ? CTFontCreateForString(base_font, s, CFRangeMake(0, u16_n)) : NULL;
        if (s) CFRelease(s);
        g[0] = 0; g[1] = 0;
        if (owned_fb && CTFontGetGlyphsForCharacters(owned_fb, u16, g, u16_n) && g[0] != 0 && (u16_n == 1 || g[1] == 0)) {
            rf = owned_fb;
            same_base = (rf == base_font || CFEqual(rf, base_font));
            rf_is_color = (CTFontGetSymbolicTraits(owned_fb) & kCTFontColorGlyphsTrait) != 0u;
        }
    }

    CpGlyphEntry fresh = {
        .base_font_id = base_font_id,
        .codepoint = cp,
        .status = CP_GLYPH_DEFER,
    };
    CTFontRef live_rf = NULL;
    if (rf && !rf_is_color) {
        double adv = has_shaped_adv ? shaped_adv : CTFontGetAdvancesForGlyphs(rf, kCTFontOrientationHorizontal, &g[0], NULL, 1);
        if (isfinite(adv) && adv >= 0.0) {
            uint32_t res_id = same_base ? base_font_id : font_id_for_ctfont(m, rf);
            if (res_id != 0u) {
                live_rf = same_base ? base_font : font_for_id(m, res_id);
                if (live_rf) {
                    fresh.res_font_id = res_id;
                    fresh.glyph = g[0];
                    fresh.status = CP_GLYPH_OK;
                    fresh.single_bin = (CTFontGetSize(live_rf) * m->scale > GLYPH_SINGLE_BIN_PX) ? 1u : 0u;
                    fresh.advance = (float)adv;
                } else {
                    cache_entry = false;
                }
            } else {
                cache_entry = false;
            }
        }
    }
    if (owned_fb) CFRelease(owned_fb);
    if (owned_line) CFRelease(owned_line);
    if (cache_entry) {
        memmove(&set[1], &set[0], (size_t)(CP_GLYPH_WAYS - 1u) * sizeof(CpGlyphEntry));
        set[0] = fresh;
    }
    if (fresh.status != CP_GLYPH_OK || !live_rf) return false;
    *out_entry = fresh;
    *out_rf = live_rf;
    return true;
}

static inline void single_line_origin(
    const TextRun *tr, bool trim_cap, uint8_t al, double tw,
    float asc, float desc, float cap, float *out_ox, float *out_by
) {
    float ox = tr->rect[0];
    if (al == 1u && tw < (double)tr->rect[2]) ox += (float)(((double)tr->rect[2] - tw) * 0.5);
    else if (al == 2u && tw < (double)tr->rect[2]) ox += (float)((double)tr->rect[2] - tw);
    float by = (trim_cap && cap > 0.0f)
        ? (tr->rect[1] + (tr->rect[3] + cap) * 0.5f)
        : (tr->rect[1] + (tr->rect[3] + asc - desc) * 0.5f);
    *out_ox = ox;
    *out_by = by;
}

// Returns true when handled (check *out_ok for glyph-buffer OOM), false to fall back to CTLine.
static bool try_emit_fast_single_line(
    UiMetal *m,
    const TextRun *tr,
    const uint8_t *run_text,
    uint32_t run_len,
    bool trim_cap,
    bool self_clipped_scroll,
    CTFontRef font,
    uint32_t font_id,
    bool system_mono,
    bool is_mono_traits,
    bool has_color,
    float asc,
    float desc,
    float cap,
    const float shift_px[2],
    float loose,
    const _Float16 col[4],
    InstanceBuffer *out_glyphs,
    uint32_t *out_glyph_count,
    bool *out_ok
) {
#ifdef UI_METAL_TEST
    if (m->disable_cp_fast_path) return false;
#endif
    if (tr->face == FACE_TABULAR_MONO) return false; // Preserve tnum/case feature substitutions via CTLine.
    uint8_t al = tr->align & 0x03u;
    if (trim_cap && al == 1u) return false; // Optical glyph-path centering stays on CTLine.
    if (font_id == 0u) return false;
    float sc = m->scale;
    float inv_atlas = 1.0f / (float)ATLAS_SIZE;

    uint32_t cp = 0u;
    if (run_len <= 4u && decode_single_utf8(run_text, run_len, &cp)) {
        if (!is_simple_single_cp(cp)) return false;
        CpGlyphEntry entry;
        CTFontRef rf = NULL;
        if (!cp_glyph_lookup(m, font, font_id, has_color, tr->face >= FACE_USER, cp, &entry, &rf)) return false;
        double tw = (double)entry.advance;
        if (!self_clipped_scroll && tw > (double)tr->rect[2] + 1.0 && tr->rect[2] > 20.0f) return false;
        float ox = 0.0f, by = 0.0f;
        single_line_origin(tr, trim_cap, al, tw, asc, desc, cap, &ox, &by);
        *out_ok = emit_glyph_inst(m, rf, entry.res_font_id, entry.single_bin != 0u, entry.glyph,
                                  ox * sc, by * sc, shift_px, loose, col, 0u, inv_atlas,
                                  out_glyphs, out_glyph_count);
        return true;
    }

    if (system_mono && is_mono_traits && !has_color && run_len >= 2u && run_len <= ASCII_FAST_MAX) {
        for (uint32_t i = 0; i < run_len; i++) {
            if (run_text[i] < 0x20u || run_text[i] > 0x7Eu) return false;
        }
        CGGlyph gs[ASCII_FAST_MAX];
        float xs[ASCII_FAST_MAX];
        double pen = 0.0;
        bool single_bin = false;
        for (uint32_t i = 0; i < run_len; i++) {
            CpGlyphEntry entry;
            CTFontRef rf = NULL;
            if (!cp_glyph_lookup(m, font, font_id, false, false, run_text[i], &entry, &rf) ||
                entry.res_font_id != font_id) {
                return false;
            }
            gs[i] = entry.glyph;
            xs[i] = (float)pen;
            pen += (double)entry.advance;
            single_bin = entry.single_bin != 0u;
        }
        if (!self_clipped_scroll && pen > (double)tr->rect[2] + 1.0 && tr->rect[2] > 20.0f) return false;
        float ox = 0.0f, by = 0.0f;
        single_line_origin(tr, trim_cap, al, pen, asc, desc, cap, &ox, &by);
        float gy_px = by * sc;
        for (uint32_t i = 0; i < run_len; i++) {
            if (!emit_glyph_inst(m, font, font_id, single_bin, gs[i], (ox + xs[i]) * sc, gy_px,
                                 shift_px, loose, col, 0u, inv_atlas, out_glyphs, out_glyph_count)) {
                *out_ok = false;
                return true;
            }
        }
        *out_ok = true;
        return true;
    }
    return false;
}

static bool emit_ct_line_glyphs(
    UiMetal *m,
    CTLineRef line,
    uint16_t size_milli,
    uint8_t face,
    float origin_x_pt,
    float baseline_y_pt,
    const float shift_px[2],
    float loose,
    const _Float16 col[4],
    uint32_t clip_ix,
    InstanceBuffer *out_glyphs,
    uint32_t *out_count
) {
    CFArrayRef runs = CTLineGetGlyphRuns(line);
    CFIndex nruns = runs ? CFArrayGetCount(runs) : 0;
    float sc = m->scale;
    float inv_atlas = 1.0f / (float)ATLAS_SIZE;

    for (CFIndex r = 0; r < nruns; r++) {
        CTRunRef run = (CTRunRef)CFArrayGetValueAtIndex(runs, r);
        CFIndex gn = CTRunGetGlyphCount(run);
        if (gn <= 0) continue;
        CTFontRef rf = (CTFontRef)CFDictionaryGetValue(CTRunGetAttributes(run), kCTFontAttributeName);
        CTFontRef owned_rf = NULL;
        if (!rf) {
            owned_rf = copy_font(m, size_milli, face);
            rf = owned_rf;
        }
        // No run font and no fallback face: nothing can be measured or rasterized for this run.
        if (!rf) continue;
        uint32_t font_id = font_id_for_ctfont(m, rf);
        bool single_bin = CTFontGetSize(rf) * sc > GLYPH_SINGLE_BIN_PX;

        // Long runs use the same fixed scratch as short labels. Count actual
        // rasterized glyphs, not UTF-8 bytes, when growing the destination.
        enum { BATCH = 256 };
        CGGlyph gbuf[BATCH];
        CGPoint pbuf[BATCH];
        for (CFIndex i = 0; i < gn; i++) {
            CFIndex j = i % BATCH;
            if (j == 0) {
                CFRange range = CFRangeMake(i, MIN(gn - i, BATCH));
                CTRunGetGlyphs(run, range, gbuf);
                CTRunGetPositions(run, range, pbuf);
            }
            float gx_px = (origin_x_pt + (float)pbuf[j].x) * sc;
            float gy_px = (baseline_y_pt - (float)pbuf[j].y) * sc;
            if (!emit_glyph_inst(m, rf, font_id, single_bin, gbuf[j], gx_px, gy_px,
                                 shift_px, loose, col, clip_ix, inv_atlas, out_glyphs, out_count)) {
                if (owned_rf) CFRelease(owned_rf);
                return false;
            }
        }
        if (owned_rf) CFRelease(owned_rf);
    }
    return true;
}

// Return an owned, full-width line and, when it is cacheable, the slot that keeps it. Layout and
// truncation stay separate: two views with different widths share this line, never its ellipsis.
static CTLineRef copy_label(UiMetal *m, CTFontRef font, const TextRun *run,
                            const uint8_t *text, double *width, Label **out_slot) {
    uint32_t len = run->byte_len;
    Label *slot = NULL;
    *out_slot = NULL;
    if (len <= LABEL_MAX_BYTES) {
        uint64_t h = text_hash(text, len, run->size_milli, run->face);
        Label *set = m->labels[(h ^ (h >> 32)) & (LABEL_SETS - 1)];
        slot = set;
        for (uint32_t i = 0; i < LABEL_WAYS; i++) {
            Label *item = &set[i];
            if (!item->line) { slot = item; break; }
            if (item->face == run->face && item->size == run->size_milli &&
                item->len == len && memcmp(item->bytes, text, len) == 0) {
                item->used = ++m->label_clock;
                *width = item->width;
                *out_slot = item;
                return (CTLineRef)CFRetain(item->line);
            }
            if (item->used < slot->used) slot = item;
        }
        // Own the key before touching CoreText: an allocation failure just skips the cache.
        if (slot->cap < len) {
            uint32_t cap = len < 32u ? 32u : len;
            uint8_t *grown = (uint8_t *)realloc(slot->bytes, cap);
            if (grown) { slot->bytes = grown; slot->cap = cap; } else { slot = NULL; }
        }
    }

    // The caller lends its text only until present returns. A cached CTLine
    // may keep its attributed string, so it needs a copy even on ASCII input.
    CFStringRef str = slot
        ? CFStringCreateWithBytes(NULL, text, len, kCFStringEncodingUTF8, false)
        : CFStringCreateWithBytesNoCopy(NULL, text, len, kCFStringEncodingUTF8, false, kCFAllocatorNull);
    if (!str) return NULL;
    CFDictionaryRef attrs = font_attrs_for_ctfont(m, font);
    CFAttributedStringRef astr = attrs ? CFAttributedStringCreate(NULL, str, attrs) : NULL;
    CTLineRef line = astr ? CTLineCreateWithAttributedString(astr) : NULL;
    if (line && __builtin_expect(m->trace.enabled, 0)) m->trace.cur.line_builds++;
#ifdef UI_METAL_TEST
    if (line) m->label_builds++;
#endif
    if (astr) CFRelease(astr);
    CFRelease(str);
    if (!line) return NULL;
    *width = CTLineGetTypographicBounds(line, NULL, NULL, NULL);
    if (slot) {
        if (slot->line) CFRelease(slot->line);
        if (slot->trunc) CFRelease(slot->trunc);
        slot->line = (CTLineRef)CFRetain(line);
        slot->trunc = NULL;
        slot->trunc_w = 0.0f;
        slot->trunc_width = 0.0;
        slot->width = *width;
        slot->used = ++m->label_clock;
        slot->size = run->size_milli;
        slot->face = run->face;
        slot->len = len;
        memcpy(slot->bytes, text, len);
        *out_slot = slot;
    }
    return line;
}

// Termy: a run pinned to terminal cells (PaintText.cell_w): character i starts i cells from the
// run's left edge on a whole pixel. A character the face lacks, or one CoreText must shape, goes
// through a one-character line. Written from reading this file: not compiled or run on a Mac.
static bool emit_cells(
    UiMetal *m, const TextRun *tr, const uint8_t *text, float cell_pt,
    CTFontRef font, uint32_t font_id, bool has_color, float asc, float desc,
    const float shift_px[2], float loose, const _Float16 col[4],
    InstanceBuffer *out_glyphs, uint32_t *out_glyph_count
) {
    float sc = m->scale;
    float inv_atlas = 1.0f / (float)ATLAS_SIZE;
    float by = roundf(tr->rect[1] * sc + baseline_in(asc * sc, desc * sc, tr->rect[3] * sc));
    uint32_t col_ix = 0u;
    for (uint32_t i = 0u; i < tr->byte_len; col_ix++) {
        uint32_t cp = ui_utf8_scalar_at(text, tr->byte_len, i);
        uint32_t from = i++;
        while (i < tr->byte_len && (text[i] & 0xC0u) == 0x80u) i++;
        if (cp <= 32u) continue;
        float gx = roundf((tr->rect[0] + (float)col_ix * cell_pt) * sc);
        CpGlyphEntry entry;
        CTFontRef rf = NULL;
        if (font_id != 0u && is_simple_single_cp(cp) &&
            cp_glyph_lookup(m, font, font_id, has_color, tr->face >= FACE_USER, cp, &entry, &rf)) {
            if (!emit_glyph_inst(m, rf, entry.res_font_id, entry.single_bin != 0u, entry.glyph, gx, by,
                                 shift_px, loose, col, 0u, inv_atlas, out_glyphs, out_glyph_count)) return false;
            continue;
        }
        TextRun one = *tr;
        one.byte_len = i - from;
        double w = 0.0;
        Label *slot = NULL;
        CTLineRef line = copy_label(m, font, &one, text + from, &w, &slot);
        if (!line) continue;
        bool ok = emit_ct_line_glyphs(m, line, tr->size_milli, tr->face, gx / sc, by / sc, shift_px, loose, col, 0u,
                                      out_glyphs, out_glyph_count);
        CFRelease(line);
        if (!ok) return false;
    }
    return true;
}

// `line` cut with a trailing "…" to `max_w` points: an owned line, or NULL to draw it whole. A
// cached slot keeps the cut for its last width, so a static label never re-truncates.
static CTLineRef copy_truncated(UiMetal *m, Label *slot, CTLineRef line, CTFontRef font,
                                float max_w, double *width) {
    if (slot && slot->trunc && slot->trunc_w == max_w) {
        *width = slot->trunc_width;
        return (CTLineRef)CFRetain(slot->trunc);
    }
    CFStringRef ell_s = CFStringCreateWithCString(NULL, "\xE2\x80\xA6", kCFStringEncodingUTF8);
    CFDictionaryRef ea = ell_s ? font_attrs_for_ctfont(m, font) : NULL;
    CFAttributedStringRef eas = ea ? CFAttributedStringCreate(NULL, ell_s, ea) : NULL;
    CTLineRef tok = eas ? CTLineCreateWithAttributedString(eas) : NULL;
    CTLineRef trunc = tok ? CTLineCreateTruncatedLine(line, max_w, kCTLineTruncationEnd, tok) : NULL;
    if (tok) CFRelease(tok);
    if (eas) CFRelease(eas);
    if (ell_s) CFRelease(ell_s);
    if (!trunc) return NULL;
    if (__builtin_expect(m->trace.enabled, 0)) m->trace.cur.line_builds++;
#ifdef UI_METAL_TEST
    m->label_trunc_builds++;
#endif
    *width = CTLineGetTypographicBounds(trunc, NULL, NULL, NULL);
    if (slot) {
        if (slot->trunc) CFRelease(slot->trunc);
        slot->trunc = (CTLineRef)CFRetain(trunc);
        slot->trunc_w = max_w;
        slot->trunc_width = *width;
    }
    return trunc;
}

// Banded text runs always set UI_RUN_BANDED | UI_RUN_CLIP_INDEX and encode an unclipped run
// with UI_NO_CLIP in lane 0 so lane 1 can carry the draw band. Non-banded indexed runs still
// fail closed when lane 0 is out of range.
static inline bool run_clip_is_unclipped(bool banded, uint32_t ref_ix) {
    return banded && ref_ix == UI_NO_CLIP;
}

// Matches glyph_fs (shaders.metal.inc): low 16 bits == 0xFFFF skip clip_coverage while keeping
// backdrop polarity in bits 30..31. Emitted only when every glyph quad lies strictly inside the
// run's effective clip with zero vertical feather (never as a fallback on clip-table overflow).
#define UI_GLYPH_CLIP_NONE 0xFFFFu

static inline bool clip_rect_eq(const ClipRect *a, const ClipRect *b) {
    return a->rect[0] == b->rect[0] && a->rect[1] == b->rect[1] &&
           a->rect[2] == b->rect[2] && a->rect[3] == b->rect[3] &&
           a->radii[0] == b->radii[0] && a->radii[1] == b->radii[1] &&
           a->radii[2] == b->radii[2] && a->radii[3] == b->radii[3];
}

static inline uint32_t clip_rect_hash(const ClipRect *c) {
    float norm[8] = {
        c->rect[0] == 0.0f ? 0.0f : c->rect[0], c->rect[1] == 0.0f ? 0.0f : c->rect[1],
        c->rect[2] == 0.0f ? 0.0f : c->rect[2], c->rect[3] == 0.0f ? 0.0f : c->rect[3],
        c->radii[0] == 0.0f ? 0.0f : c->radii[0], c->radii[1] == 0.0f ? 0.0f : c->radii[1],
        c->radii[2] == 0.0f ? 0.0f : c->radii[2], c->radii[3] == 0.0f ? 0.0f : c->radii[3],
    };
    uint64_t h = fnv1a_bytes((const uint8_t *)norm, sizeof(norm));
    return (uint32_t)(h ^ (h >> 32));
}

static inline bool glyphs_inside_clip(const GlyphInst *gs, uint32_t n, float sc, const ClipRect *cr) {
    if (!(sc >= 1e-4f) || !isfinite(sc)) return false;
    float x0 = cr->rect[0], y0 = cr->rect[1], w = cr->rect[2], h = cr->rect[3];
    if (!(w > 0.0f && h > 0.0f && w < 1e9f && h < 1e9f)) return false;
    float x1 = x0 + w, y1 = y0 + h;
    if (!isfinite(x0) || !isfinite(y0) || !isfinite(x1) || !isfinite(y1)) return false;
    float tl = (cr->radii[0] > 0.01f && cr->radii[0] < 1e9f) ? cr->radii[0] : 0.0f;
    float tr = (cr->radii[1] > 0.01f && cr->radii[1] < 1e9f) ? cr->radii[1] : 0.0f;
    float br = (cr->radii[2] > 0.01f && cr->radii[2] < 1e9f) ? cr->radii[2] : 0.0f;
    float bl = (cr->radii[3] > 0.01f && cr->radii[3] < 1e9f) ? cr->radii[3] : 0.0f;
    bool rounded = (tl > 0.0f || tr > 0.0f || br > 0.0f || bl > 0.0f);
    float aa = rounded ? (0.5f / fmaxf(sc, 1.0f)) : 0.0f;
    double dsc = (double)sc;
    double bx0 = ((double)x0 + (double)aa) * dsc;
    double by0 = ((double)y0 + (double)aa) * dsc;
    double bx1 = ((double)x1 - (double)aa) * dsc;
    double by1 = ((double)y1 - (double)aa) * dsc;
    for (uint32_t i = 0; i < n; i++) {
        float gx = gs[i].pos[0], gy = gs[i].pos[1];
        if (!isfinite(gx) || !isfinite(gy)) return false;
        if (gs[i].size[0] < 0) return false; // Termy: a stretched glyph spreads past its quad.
        float px0 = floorf(gx), py0 = floorf(gy);
        float grow_x = ceilf(gx - px0), grow_y = ceilf(gy - py0);
        double px1 = (double)px0 + (double)(float)gs[i].size[0] + (double)grow_x;
        double py1 = (double)py0 + (double)(float)gs[i].size[1] + (double)grow_y;
        if (!((double)px0 >= bx0 && (double)py0 >= by0 && px1 <= bx1 && py1 <= by1)) return false;
        if (rounded) {
            double qx0 = (double)px0 / dsc, qy0 = (double)py0 / dsc;
            double qx1 = px1 / dsc, qy1 = py1 / dsc;
            if (tl > 0.0f && qx0 < (double)x0 + (double)tl + (double)aa && qy0 < (double)y0 + (double)tl + (double)aa) return false;
            if (tr > 0.0f && qx1 > (double)x1 - (double)tr - (double)aa && qy0 < (double)y0 + (double)tr + (double)aa) return false;
            if (br > 0.0f && qx1 > (double)x1 - (double)br - (double)aa && qy1 > (double)y1 - (double)br - (double)aa) return false;
            if (bl > 0.0f && qx0 < (double)x0 + (double)bl + (double)aa && qy1 > (double)y1 - (double)bl - (double)aa) return false;
        }
    }
    return true;
}

// Returns a slot in 0..MAX_CLIPS-1 matching `want` (reusing `ref_ix` or a deduplicated frame slot),
// UI_GLYPH_CLIP_NONE when all glyphs already sit strictly inside `want` with zero feather, or
// MAX_CLIPS when a new clip slot is required and the clip table is full (caller must drop glyphs).
static uint32_t resolve_run_clip(
    UiMetal *m,
    const GlyphInst *gs,
    uint32_t gn,
    ClipRect want,
    const ClipRect *run_box,
    bool has_ref,
    uint32_t ref_ix,
    const ClipRect *ref_clip,
    uint32_t feather_bits,
    ClipRect *out_clips,
    uint32_t *out_clip_count
) {
    if (feather_bits == 0u && glyphs_inside_clip(gs, gn, m->scale, &want)) {
        return UI_GLYPH_CLIP_NONE;
    }
    // If the parent clip is rectangular and every glyph fits inside the run's own box, intersecting
    // with the run box is redundant (and feathering already preserves ref_clip's vertical bounds).
    if (has_ref &&
        ref_clip->rect[2] < 1e9f && ref_clip->rect[3] < 1e9f &&
        ref_clip->radii[0] <= 0.01f && ref_clip->radii[1] <= 0.01f &&
        ref_clip->radii[2] <= 0.01f && ref_clip->radii[3] <= 0.01f &&
        glyphs_inside_clip(gs, gn, m->scale, run_box)) {
        return ref_ix;
    }
    if (has_ref && clip_rect_eq(&want, ref_clip)) {
        return ref_ix;
    }
    if (!out_clips || !out_clip_count) {
        return MAX_CLIPS;
    }
    uint32_t gen = m->clip_dedup_gen;
    uint32_t mask = CLIP_DEDUP_SIZE - 1u;
    uint32_t base = clip_rect_hash(&want) & mask;
    uint32_t free_ix = base;
    bool have_free = false;
    for (uint32_t p = 0; p < 4u; p++) {
        uint32_t ix = (base + p) & mask;
        ClipDedupEntry e = m->clip_dedup[ix];
        if (e.gen != gen) {
            if (!have_free) { free_ix = ix; have_free = true; }
            continue;
        }
        if ((uint32_t)e.slot < *out_clip_count && clip_rect_eq(&out_clips[e.slot], &want)) {
            return (uint32_t)e.slot;
        }
    }
    if (*out_clip_count >= MAX_CLIPS) {
        return MAX_CLIPS;
    }
    uint32_t slot = (*out_clip_count)++;
    out_clips[slot] = want;
    m->clip_dedup[free_ix] = (ClipDedupEntry){ .gen = gen, .slot = (uint16_t)slot, ._pad = 0u };
    return slot;
}

static bool shape_runs_to_glyphs(
    UiMetal *m,
    const TextRun *runs, uint32_t run_count,
    const uint8_t *text_bytes, uint64_t text_len,
    bool want_overlay,
    int32_t want_band,
    InstanceBuffer *out_glyphs, uint32_t *out_glyph_count,
    ClipRect *out_clips, uint32_t *out_clip_count, uint32_t fb_cn
) {
    uint16_t cur_size = 0u;
    uint8_t cur_face = 0u;
    CTFontRef cur_font = NULL;
    uint32_t cur_font_id = 0u;
    bool cur_system_mono = false;
    bool cur_has_features = false;
    bool cur_is_mono = false;
    bool cur_has_color = false;
    float cur_asc = 0.0f, cur_desc = 0.0f, cur_cap = 0.0f;
    for (uint32_t i = 0; i < run_count; i++) {
        const TextRun *tr = &runs[i];
        bool is_ov = (tr->align & 0x80u) != 0;
        if (is_ov != want_overlay) continue;
        if (want_band >= 0 && (int32_t)ui_run_band(tr) != want_band) continue;
        if (__builtin_expect(m->trace.enabled, 0)) {
            if (want_overlay) m->trace.cur.ov_cand++; else m->trace.cur.base_cand++;
        }
        // size_milli == 0 encodes a non-positive/NaN/Inf point size: draw zero pixels.
        if (tr->size_milli == 0u) continue;
        if (!text_bytes || tr->byte_len == 0 || (uint64_t)tr->byte_off + (uint64_t)tr->byte_len > text_len) continue;
        if (!isfinite(tr->rect[0]) || !isfinite(tr->rect[1]) || !isfinite(tr->rect[2]) || !isfinite(tr->rect[3])) continue;
        if (!(tr->rect[2] > 1.0f) || !(tr->rect[3] > 1.0f) || tr->rgba[3] == 0) continue;

        // A run in motion is drawn TextRun.shift points from its rect, and its rect clips it there.
        float shift_x = isfinite(tr->shift[0]) ? tr->shift[0] : 0.0f;
        float shift_y = isfinite(tr->shift[1]) ? tr->shift[1] : 0.0f;
        float shift_px[2] = { shift_x * m->scale, shift_y * m->scale };
        float loose = isfinite(tr->loose) ? fminf(fmaxf(tr->loose, 0.0f), 1.0f) : 0.0f;

        bool clip_indexed = (tr->align & UI_RUN_CLIP_INDEX) != 0u;
        bool banded = clip_indexed && (tr->align & UI_RUN_BANDED) != 0u;
        ClipRect ref_clip = { { 0.0f, 0.0f, 0.0f, 0.0f }, { 0.0f, 0.0f, 0.0f, 0.0f } };
        float rclip[4] = { 0.0f, 0.0f, 0.0f, 0.0f };
        uint32_t ref_ix = MAX_CLIPS;
        bool has_clip = false;
        if (clip_indexed) {
            uint32_t raw_ix = 0u;
            memcpy(&raw_ix, &tr->clip, sizeof(raw_ix));
            if (!run_clip_is_unclipped(banded, raw_ix)) {
                if (!out_clips || raw_ix >= fb_cn || raw_ix >= MAX_CLIPS) continue;
                ref_ix = raw_ix;
                ref_clip = out_clips[ref_ix];
                if (!isfinite(ref_clip.rect[0]) || !isfinite(ref_clip.rect[1]) ||
                    !isfinite(ref_clip.rect[2]) || !isfinite(ref_clip.rect[3])) continue;
                rclip[0] = ref_clip.rect[0]; rclip[1] = ref_clip.rect[1];
                rclip[2] = ref_clip.rect[2]; rclip[3] = ref_clip.rect[3];
                has_clip = (rclip[0] != 0.0f || rclip[1] != 0.0f || rclip[2] != 0.0f || rclip[3] != 0.0f);
            }
        } else if (tr->clip[0] != 0.0f || tr->clip[1] != 0.0f || tr->clip[2] != 0.0f || tr->clip[3] != 0.0f) {
            if (!isfinite(tr->clip[0]) || !isfinite(tr->clip[1]) ||
                !isfinite(tr->clip[2]) || !isfinite(tr->clip[3])) continue;
            rclip[0] = tr->clip[0]; rclip[1] = tr->clip[1];
            rclip[2] = tr->clip[2]; rclip[3] = tr->clip[3];
            has_clip = true;
        }
        bool self_clipped_scroll = shift_x < 0.0f && has_clip && rclip[2] > 0.0f && rclip[3] > 0.0f &&
            rclip[0] >= tr->rect[0] - 0.5f &&
            (rclip[0] + rclip[2]) <= (tr->rect[0] + tr->rect[2] + 0.5f);
        float reach_w = self_clipped_scroll ? (tr->rect[2] - shift_x) : tr->rect[2];
        float cx = tr->rect[0] + shift_x, cy = tr->rect[1] + shift_y, cw = reach_w, ch = tr->rect[3];
        m->run_stretch = banded && isfinite(tr->clip[2]) && isfinite(tr->clip[3]) ? fmaxf(tr->clip[2], 1.0f) : 1.0f;
        if (m->run_stretch > 1.0f) {
            // Termy: half a texel of its first and last pixels spreads past its sides.
            float spill = ceilf(m->run_stretch * 0.5f) / m->scale;
            cx -= spill;
            cw += 2.0f * spill;
        }
        if (has_clip) {
            float x0 = fmaxf(cx, rclip[0]);
            float y0 = fmaxf(cy, rclip[1]);
            float x1 = fminf(cx + cw, rclip[0] + rclip[2]);
            float y1 = fminf(cy + ch, rclip[1] + rclip[3]);
            cx = x0; cy = y0; cw = fmaxf(0.0f, x1 - x0); ch = fmaxf(0.0f, y1 - y0);
        }
        if (!isfinite(cx) || !isfinite(cy) || !(cw > 0.5f) || !(ch > 0.5f)) continue;
        if (!out_clips || !out_clip_count) continue;
        float out_y = cy, out_h = ch;
        uint32_t feather_bits = 0u;
        // The soft edge stays on the stationary mask, not on the
        // translating face. Keep ordinary clip indices byte-identical.
        if (isfinite(tr->fade_y) && tr->fade_y > 0.0f && has_clip && rclip[2] > 0.0f && rclip[3] > 0.0f) {
            uint32_t feather = (uint32_t)lrintf(fminf(255.0f, tr->fade_y) * 64.0f) & 0x3FFFu;
            feather_bits = feather << 16;
            out_y = rclip[1];
            out_h = rclip[3];
        }
        ClipRect want_clip;
        if (clip_indexed && has_clip) {
            want_clip = ui_clip_intersect_aabb(ref_clip, cx, out_y, cw, out_h);
        } else {
            want_clip = (ClipRect){
                .rect = { cx, out_y, cw, out_h },
                .radii = { 0.0f, 0.0f, 0.0f, 0.0f },
            };
        }
        // Empty or out-of-range effective clip discards every fragment in clip_coverage.
        if (!(want_clip.rect[2] > 0.0f && want_clip.rect[3] > 0.0f &&
              want_clip.rect[2] < 1e9f && want_clip.rect[3] < 1e9f)) continue;
        uint32_t pol = (tr->align & UI_RUN_ON_LIGHT) ? 1u : ((tr->align & UI_RUN_ON_DARK) ? 2u : 0u);
        uint32_t clip_ix = 0u; // Stamped after emission via resolve_run_clip.

        float a = (float)tr->rgba[3] / 255.0f;
        _Float16 col[4] = {
            (_Float16)(srgb_to_lin(tr->rgba[0]) * a),
            (_Float16)(srgb_to_lin(tr->rgba[1]) * a),
            (_Float16)(srgb_to_lin(tr->rgba[2]) * a),
            (_Float16)a,
        };

        if (!cur_font || tr->size_milli != cur_size || tr->face != cur_face) {
            if (cur_font) CFRelease(cur_font);
            cur_font = copy_font_with_meta(m, tr->size_milli, tr->face, &cur_system_mono, &cur_has_features);
            if (!cur_font) { cur_size = 0u; cur_font_id = 0u; cur_has_features = false; continue; }
            cur_size = tr->size_milli;
            cur_face = tr->face;
            cur_font_id = font_id_for_ctfont(m, cur_font);
            CTFontSymbolicTraits traits = CTFontGetSymbolicTraits(cur_font);
            cur_is_mono = (traits & kCTFontMonoSpaceTrait) != 0u;
            cur_has_color = (traits & kCTFontColorGlyphsTrait) != 0u;
            cur_asc = (float)CTFontGetAscent(cur_font);
            cur_desc = (float)CTFontGetDescent(cur_font);
            cur_cap = (float)CTFontGetCapHeight(cur_font);
        } else if (m->font_id_count == FONT_ID_CAP && m->last_font_id != cur_font_id) {
            cur_font_id = font_id_for_ctfont(m, cur_font);
        }
        CTFontRef font = cur_font;
        uint32_t g_start = *out_glyph_count;
        // Termy: a stretched run is laid out where it lies before the stretch.
        TextRun narrow;
        if (m->run_stretch > 1.0f) {
            m->run_origin_px = roundf(tr->clip[3] * m->scale);
            shift_px[0] /= m->run_stretch;
            narrow = *tr;
            narrow.rect[0] = tr->clip[3] + (tr->rect[0] - tr->clip[3]) / m->run_stretch;
            narrow.rect[2] = tr->rect[2] / m->run_stretch;
            tr = &narrow;
        }
        if (__builtin_expect(m->trace.enabled, 0)) {
            if (want_overlay) m->trace.cur.ov_runs++; else m->trace.cur.base_runs++;
        }
        float size_pt = (float)tr->size_milli / 16.0f;
        bool ok = true;
        bool trim_cap = (tr->align & UI_RUN_TRIM_CAP) != 0u;
        if (isfinite(tr->fade_y) && tr->fade_y < 0.0f) {
            ok = emit_cells(m, tr, text_bytes + tr->byte_off, -tr->fade_y, font, cur_font_id, cur_has_color,
                            cur_asc, cur_desc, shift_px, loose, col, out_glyphs, out_glyph_count);
        } else if (!trim_cap && tr->rect[3] > size_pt * 2.2f) {
            const uint8_t *run_text = text_bytes + tr->byte_off;
            uint32_t run_len = tr->byte_len;
            double w_milli_d = round((double)tr->rect[2] * 1000.0);
            double h_milli_d = round((double)tr->rect[3] * 1000.0);
            uint64_t width_milli = w_milli_d > 1e13 ? 10000000000000ull : (uint64_t)w_milli_d;
            uint64_t height_milli = h_milli_d > 1e13 ? 10000000000000ull : (uint64_t)h_milli_d;
            CTFrameRef frame = txb_frame_cache_lookup(m, run_text, run_len, tr->size_milli, tr->face, width_milli, height_milli);
            if (!frame) {
                // The caller lends its text only until present returns. A cached CTFrame
                // keeps its attributed string, so it needs an owning copy even on ASCII input.
                CFStringRef str = CFStringCreateWithBytes(NULL, run_text, run_len,
                                                          kCFStringEncodingUTF8, false);
                if (!str) continue;
                // Match Blood layout's line box: ascent + descent + leading (1.0x metric
                // height) with no paragraph spacing. CoreText's natural line height rounds up,
                // which would drop trailing lines from an N-line box.
                CGFloat line_h = CTFontGetAscent(font) + CTFontGetDescent(font) + CTFontGetLeading(font);
                if (!(line_h > 0.0) || !isfinite(line_h)) line_h = (CGFloat)tr->size_milli / 16.0;
                CGFloat line_mult = 1.0;
                CGFloat para_space = 0.0;
                CTParagraphStyleSetting psettings[4] = {
                    { kCTParagraphStyleSpecifierLineHeightMultiple, sizeof(CGFloat), &line_mult },
                    { kCTParagraphStyleSpecifierParagraphSpacing, sizeof(CGFloat), &para_space },
                    { kCTParagraphStyleSpecifierMinimumLineHeight, sizeof(CGFloat), &line_h },
                    { kCTParagraphStyleSpecifierMaximumLineHeight, sizeof(CGFloat), &line_h },
                };
                CTParagraphStyleRef pstyle = CTParagraphStyleCreate(psettings, 4);
                const void *mkeys[2] = { kCTFontAttributeName, kCTParagraphStyleAttributeName };
                const void *mvals[2] = { font, pstyle };
                CFDictionaryRef attrs = pstyle ? CFDictionaryCreate(NULL, mkeys, mvals, 2, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks) : NULL;
                CFAttributedStringRef astr = attrs ? CFAttributedStringCreate(NULL, str, attrs) : NULL;
                if (attrs) CFRelease(attrs);
                if (pstyle) CFRelease(pstyle);
                CFRelease(str);
                if (!astr) continue;
                CTFramesetterRef fs = CTFramesetterCreateWithAttributedString(astr);
#ifdef UI_METAL_TEST
                if (fs) m->txb_frame_builds++;
#endif
                CGMutablePathRef path = fs ? CGPathCreateMutable() : NULL;
                if (path) CGPathAddRect(path, NULL, CGRectMake(0, 0, tr->rect[2], tr->rect[3]));
                frame = (fs && path) ? CTFramesetterCreateFrame(fs, CFRangeMake(0, 0), path, NULL) : NULL;
                if (frame && __builtin_expect(m->trace.enabled, 0)) {
                    m->trace.cur.line_builds++;
                    m->trace.cur.frame_builds++;
                }
                if (frame) txb_frame_cache_store(m, run_text, run_len, tr->size_milli, tr->face, width_milli, height_milli, frame);
                if (path) CGPathRelease(path);
                if (fs) CFRelease(fs);
                CFRelease(astr);
            }
            if (frame) {
                CFArrayRef lines = CTFrameGetLines(frame);
                CFIndex nlines = lines ? CFArrayGetCount(lines) : 0;
                // Every line the frame holds draws: origins come in 64-line chunks of stack
                // scratch, so a long paragraph is never cut at an arbitrary line count.
                CGPoint origins[64];
                uint8_t al = tr->align & 0x03u;
                for (CFIndex first = 0; ok && first < nlines; first += 64) {
                    CFIndex chunk = nlines - first < 64 ? nlines - first : 64;
                    CTFrameGetLineOrigins(frame, CFRangeMake(first, chunk), origins);
                    for (CFIndex li = 0; li < chunk; li++) {
                        CTLineRef ln = (CTLineRef)CFArrayGetValueAtIndex(lines, first + li);
                        float bx = tr->rect[0] + (float)origins[li].x;
                        if (al == 1u || al == 2u) {
                            bx += (float)CTLineGetPenOffsetForFlush(ln, al == 1u ? 0.5 : 1.0, (double)tr->rect[2]);
                        }
                        float by = tr->rect[1] + tr->rect[3] - (float)origins[li].y;
                        ok = emit_ct_line_glyphs(m, ln, tr->size_milli, tr->face, bx, by, shift_px, loose, col, clip_ix, out_glyphs, out_glyph_count);
                        if (!ok) break;
                    }
                }
                CFRelease(frame);
            }
        } else if (cur_has_features || !try_emit_fast_single_line(m, tr, text_bytes + tr->byte_off, tr->byte_len,
                                              trim_cap, self_clipped_scroll, font, cur_font_id,
                                              cur_system_mono, cur_is_mono, cur_has_color,
                                              cur_asc, cur_desc, cur_cap, shift_px, loose, col,
                                              out_glyphs, out_glyph_count, &ok)) {
            double tw = 0;
            Label *slot = NULL;
            CTLineRef line = copy_label(m, font, tr, text_bytes + tr->byte_off, &tw, &slot);
            if (line) {
                CTLineRef draw_line = line;
                if (!self_clipped_scroll && tw > tr->rect[2] + 1.0 && tr->rect[2] > 20.0) {
                    double cut_w = tw;
                    CTLineRef trunc = copy_truncated(m, slot, line, font, tr->rect[2], &cut_w);
                    if (trunc) { draw_line = trunc; tw = cut_w; }
                }
                uint8_t al = tr->align & 0x03u;
                float ox = 0.0f, by = 0.0f;
                single_line_origin(tr, trim_cap, al, tw, cur_asc, cur_desc, cur_cap, &ox, &by);
                if (al == 1u && tw < tr->rect[2] && trim_cap && draw_line == line && tr->byte_len <= 16u) {
                    CGRect gb = CTLineGetBoundsWithOptions(draw_line, kCTLineBoundsUseGlyphPathBounds);
                    if (gb.size.width > 0.0 && gb.size.width < tr->rect[2]) {
                        ox = tr->rect[0] + (float)((tr->rect[2] - gb.size.width) * 0.5 - gb.origin.x);
                    }
                }
                ok = emit_ct_line_glyphs(m, draw_line, tr->size_milli, tr->face, ox, by, shift_px, loose, col, clip_ix, out_glyphs, out_glyph_count);
                if (draw_line != line) CFRelease(draw_line);
                CFRelease(line);
            }
        }
        if (!ok) {
            if (cur_font) CFRelease(cur_font);
            return false;
        }
        uint32_t g_end = *out_glyph_count;
        if (g_end > g_start) {
            GlyphInst *g_items = (GlyphInst *)out_glyphs->items;
            ClipRect run_box = {
                .rect = { tr->rect[0] + shift_x, tr->rect[1] + shift_y, reach_w, tr->rect[3] },
                .radii = { 0.0f, 0.0f, 0.0f, 0.0f },
            };
            uint32_t base_slot = resolve_run_clip(m, g_items + g_start, g_end - g_start,
                want_clip, &run_box, clip_indexed && has_clip, ref_ix, &ref_clip,
                feather_bits, out_clips, out_clip_count);
            if (base_slot == MAX_CLIPS) {
                // Fail closed when this run needs a clip slot and the clip table is full.
                *out_glyph_count = g_start;
                if (__builtin_expect(m->trace.enabled, 0)) {
                    if (want_overlay) m->trace.cur.ov_runs--; else m->trace.cur.base_runs--;
                }
                continue;
            }
            uint32_t final_clip = base_slot | feather_bits | (pol << 30);
            for (uint32_t gi = g_start; gi < g_end; gi++) g_items[gi].clip_ix = final_clip;
        }
    }
    if (cur_font) CFRelease(cur_font);
    return true;
}

static uint64_t fnv1a_icon_key(uint8_t kind, uint8_t weight, uint16_t size_milli, uint16_t pw, uint16_t ph, const uint8_t *bytes, uint32_t len) {
    uint64_t h = 14695981039346656037uLL;
    h = (h ^ kind) * 1099511628211uLL;
    h = (h ^ weight) * 1099511628211uLL;
    h = (h ^ size_milli) * 1099511628211uLL;
    h = (h ^ pw) * 1099511628211uLL;
    h = (h ^ ph) * 1099511628211uLL;
    for (uint32_t i = 0; i < len; i++) {
        h = (h ^ bytes[i]) * 1099511628211uLL;
    }
    return h == 0 ? 1uLL : h;
}

// Align icon shelf origins to even texels with a 4 px zeroed gutter: _Float16 has 10 mantissa
// bits, so 2k / 2048 = k / 1024 is bit-exact across 0..2048 whereas odd texels >= 1024 round +/-1 px.
static bool icon_shelf_alloc(UiMetal *m, uint16_t w, uint16_t h, uint16_t *out_x, uint16_t *out_y) {
    uint32_t atlas_size = m->icon_atlas_size;
    if (atlas_size == 0u) return false;
    uint16_t sx = (uint16_t)((m->icon_shelf_x + 1u) & ~1u);
    uint16_t sy = (uint16_t)((m->icon_shelf_y + 1u) & ~1u);
    uint16_t sh = m->icon_shelf_h;
    if ((uint32_t)sx + (uint32_t)w + 4u > atlas_size) {
        sx = 2;
        sy = (uint16_t)(((uint32_t)sy + (uint32_t)sh + 4u + 1u) & ~1u);
        sh = 0;
    }
    if ((uint32_t)sy + (uint32_t)h + 4u > atlas_size) return false;
    *out_x = sx;
    *out_y = sy;
    m->icon_shelf_x = (uint16_t)(((uint32_t)sx + (uint32_t)w + 4u + 1u) & ~1u);
    m->icon_shelf_y = sy;
    m->icon_shelf_h = h > sh ? h : sh;
    return true;
}

_Static_assert(ICON_ATLAS_MAX_SIZE * 4u <= sizeof(((UiMetal *)0)->icon_raster_buf), "icon_raster_buf holds one full atlas row");

static void clear_icon_atlas_rect(UiMetal *m, id<MTLTexture> tex, uint32_t x, uint32_t y, uint32_t w, uint32_t h) {
    if (!tex || w == 0u || h == 0u) return;
    const uint32_t row_bytes = w * 4u;
    const uint32_t chunk_rows = (uint32_t)(sizeof(m->icon_raster_buf) / row_bytes);
    if (chunk_rows == 0u) return;
    memset(m->icon_raster_buf, 0, (size_t)chunk_rows * row_bytes);
    for (uint32_t row = 0u; row < h; row += chunk_rows) {
        uint32_t rows = (row + chunk_rows <= h) ? chunk_rows : (h - row);
        [tex replaceRegion:MTLRegionMake2D(x, y + row, w, rows)
               mipmapLevel:0
                 withBytes:m->icon_raster_buf
               bytesPerRow:row_bytes];
    }
}

static void clear_icon_atlas(UiMetal *m) {
    if (!m->icon_atlas_tex || m->icon_atlas_size == 0u) return;
    clear_icon_atlas_rect(m, m->icon_atlas_tex, 0u, 0u, m->icon_atlas_size, m->icon_atlas_size);
}

static id<MTLTexture> alloc_icon_atlas_texture(UiMetal *m, uint32_t size) {
    MTLTextureDescriptor *iad = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatBGRA8Unorm
                                                                                   width:size
                                                                                  height:size
                                                                               mipmapped:NO];
    iad.usage = MTLTextureUsageShaderRead;
    iad.storageMode = cpu_tex_storage_mode(m->device);
    return [m->device newTextureWithDescriptor:iad];
}

// Doubles the icon atlas from 1024 to 2048 without stalling in-flight frames. The caller must have
// already copied any pending icon bytes out of m->icon_raster_buf (cleared below). Existing texels
// are blitted from icon_atlas_prev into the top-left quadrant before this frame's icon uploads.
static bool grow_icon_atlas(UiMetal *m) {
    if (!m || !m->device || !m->icon_atlas_tex || m->icon_atlas_prev) return false;
    uint32_t old_size = m->icon_atlas_size;
    if (old_size == 0u || old_size >= ICON_ATLAS_MAX_SIZE) return false;
    uint32_t new_size = old_size * 2u;
    if (new_size > ICON_ATLAS_MAX_SIZE) new_size = ICON_ATLAS_MAX_SIZE;
    id<MTLTexture> next = alloc_icon_atlas_texture(m, new_size);
    if (!next) return false;
    clear_icon_atlas_rect(m, next, old_size, 0u, new_size - old_size, old_size);
    clear_icon_atlas_rect(m, next, 0u, old_size, new_size, new_size - old_size);
    m->icon_atlas_prev = m->icon_atlas_tex;
    m->icon_atlas_tex = next;
    m->icon_atlas_size = new_size;
    return true;
}

// Allocate the BGRA8 icon atlas (starting at 1024x1024 = 4 MiB, growing to 2048x2048 = 16 MiB on
// demand) and live background icon queues lazily on the first frame with icons. Per-ring upload
// staging buffers allocate lazily per slot starting at ICON_STAGE_INIT_BYTES.
static bool ensure_icon_atlas(UiMetal *m) {
    if (!m || !m->device) return false;
    if (m->icon_atlas_tex) return true;
    id<MTLTexture> tex = alloc_icon_atlas_texture(m, ICON_ATLAS_INIT_SIZE);
    if (!tex) {
        fprintf(stderr, "ui metal: no icon atlas texture\n");
        return false;
    }
    m->icon_atlas_tex = tex;
    m->icon_atlas_size = ICON_ATLAS_INIT_SIZE;
    m->icon_shelf_x = 2;
    m->icon_shelf_y = 2;
    m->icon_shelf_h = 0;
    clear_icon_atlas(m);
    if (!m->headless && !atomic_load(&m->icon_shutdown)) {
        if (!m->icon_urgent_q) {
            dispatch_queue_attr_t uattr = dispatch_queue_attr_make_with_qos_class(DISPATCH_QUEUE_SERIAL, QOS_CLASS_USER_INTERACTIVE, 0);
            m->icon_urgent_q = dispatch_queue_create("blood.ui.icons.urgent", uattr);
        }
        if (!m->icon_prewarm_q) {
            dispatch_queue_attr_t pattr = dispatch_queue_attr_make_with_qos_class(DISPATCH_QUEUE_SERIAL, QOS_CLASS_UTILITY, 0);
            m->icon_prewarm_q = dispatch_queue_create("blood.ui.icons.prewarm", pattr);
        }
    }
    return true;
}

#if TARGET_OS_IOS
static bool raster_file_icon_bgra(NSString *spec, uint16_t pw, uint16_t ph, uint8_t *dst) {
    (void)spec; (void)pw; (void)ph; (void)dst;
    return false;
}
#else
static NSImage *icon_for_spec(NSString *spec) {
    if (@available(macOS 11.0, *)) {
        if (!spec || spec.length == 0) return [[NSWorkspace sharedWorkspace] iconForContentType:UTTypeData];
        if ([spec containsString:@"/"]) {
            NSString *target = spec;
            bool is_app = [[spec lowercaseString] hasSuffix:@".app"];
            if (is_app) {
                NSString *resolved = [[NSURL fileURLWithPath:spec] URLByResolvingSymlinksInPath].path;
                if (resolved.length > 0) target = resolved;
            }
            BOOL is_dir = NO;
            if ([[NSFileManager defaultManager] fileExistsAtPath:target isDirectory:&is_dir]) {
                return [[NSWorkspace sharedWorkspace] iconForFile:target];
            }
            return is_app ? [[NSWorkspace sharedWorkspace] iconForContentType:UTTypeApplicationBundle]
                          : [[NSWorkspace sharedWorkspace] iconForContentType:UTTypeData];
        }
        if ([spec isEqualToString:@"folder"]) return [[NSWorkspace sharedWorkspace] iconForContentType:UTTypeFolder];
        UTType *ut = [UTType typeWithFilenameExtension:spec];
        return [[NSWorkspace sharedWorkspace] iconForContentType:(ut ? ut : UTTypeData)];
    }
    if (spec && [spec containsString:@"/"] && [[NSFileManager defaultManager] fileExistsAtPath:spec]) {
        return [[NSWorkspace sharedWorkspace] iconForFile:spec];
    }
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
    return [[NSWorkspace sharedWorkspace] iconForFileType:(spec && spec.length > 0 ? spec : @"public.data")];
#pragma clang diagnostic pop
}

// NSWorkspace's icon calls are safe from any thread, but the NSImages it hands out are shared
// and cache their reps when rasterized: every file-icon raster, render thread or worker, holds this.
static os_unfair_lock icon_appkit_lock = OS_UNFAIR_LOCK_INIT;

// Draws spec's file icon into dst, pw x ph premultiplied BGRA (zeroed by the caller).
static bool raster_file_icon_bgra(NSString *spec, uint16_t pw, uint16_t ph, uint8_t *dst) {
    bool drew = false;
    os_unfair_lock_lock(&icon_appkit_lock);
    @autoreleasepool {
        NSImage *img = icon_for_spec(spec);
        NSRect prop = NSMakeRect(0, 0, (CGFloat)pw, (CGFloat)ph);
        CGImageRef cg = img ? [img CGImageForProposedRect:&prop context:nil hints:nil] : NULL;
        CGColorSpaceRef cs = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        CGContextRef ctx = (cg && cs) ? CGBitmapContextCreate(
            dst, pw, ph, 8, (size_t)pw * 4u, cs,
            (CGBitmapInfo)(kCGBitmapByteOrder32Little | kCGImageAlphaPremultipliedFirst)
        ) : NULL;
        if (ctx) {
            CGContextSetInterpolationQuality(ctx, kCGInterpolationHigh);
            CGContextDrawImage(ctx, CGRectMake(0, 0, (CGFloat)pw, (CGFloat)ph), cg);
            CGContextRelease(ctx);
            drew = true;
        }
        if (cs) CGColorSpaceRelease(cs);
    }
    os_unfair_lock_unlock(&icon_appkit_lock);
    return drew;
}

#endif

// The inflight slot for key, or inflight_icon_count when none.
static uint32_t icon_inflight_ix_locked(UiMetal *m, uint64_t key) {
    uint32_t i = 0;
    while (i < m->inflight_icon_count && m->inflight_icons[i].key != key) i++;
    return i;
}

// A fresh worker's seq (never 0), or 0 when key is already on its way; an urgent ask then marks
// the running worker urgent, so a prewarm a window is now waiting on wakes it when it lands.
static uint32_t icon_mark_inflight_locked(UiMetal *m, uint64_t key, uint64_t khash, bool urgent) {
    uint32_t i = icon_inflight_ix_locked(m, key);
    if (i < m->inflight_icon_count) {
        if (urgent && !m->inflight_icons[i].urgent) {
            m->inflight_icons[i].urgent = true;
            for (uint32_t r = 0; r < m->ready_count; r++) {
                if (m->ready_icons[r].key == key && !m->ready_icons[r].urgent) {
                    m->ready_icons[r].urgent = true;
                    m->urgent_ready_promoted = true;
                }
            }
        }
        return 0;
    }
    if (i >= ICON_INFLIGHT_CAP) return 0;
    if (++m->icon_seq == 0) m->icon_seq = 1;
    m->inflight_icons[i] = (__typeof__(m->inflight_icons[0])){ .key = key, .khash = khash, .seq = m->icon_seq, .urgent = urgent };
    m->inflight_icon_count++;
    return m->icon_seq;
}

static void icon_drop_inflight_at_locked(UiMetal *m, uint32_t i) {
    m->inflight_icons[i] = m->inflight_icons[--m->inflight_icon_count];
}

static void icon_clear_inflight_locked(UiMetal *m, uint64_t key) {
    uint32_t i = icon_inflight_ix_locked(m, key);
    if (i < m->inflight_icon_count) icon_drop_inflight_at_locked(m, i);
}

// Room in this frame's staging budget for one w x h icon (no allocation; safe under icon_mu).
static bool icon_stage_fits(UiMetal *m, uint16_t w, uint16_t h) {
    size_t bytes = (size_t)w * (size_t)h * 4u;
    bool fits = m->icon_atlas_tex != nil && m->icon_upload_n < ICON_UPLOAD_CAP &&
                bytes <= ICON_STAGE_MAX_BYTES &&
                (size_t)m->icon_stage_used <= ICON_STAGE_MAX_BYTES - bytes;
    if (!fits) m->icon_stage_short = true;
    return fits;
}

// Lazily allocates or grows the current (GPU-idle) ring slot's icon_stage buffer up to ICON_STAGE_MAX_BYTES.
static bool icon_stage_reserve(UiMetal *m, uint16_t w, uint16_t h) {
    if (!icon_stage_fits(m, w, h)) return false;
    uint32_t ri = m->ring_ix;
    size_t need = (size_t)m->icon_stage_used + (size_t)w * (size_t)h * 4u;
    if (!m->icon_stage[ri] || m->icon_stage[ri].length < need) {
        size_t cap = m->icon_stage[ri] ? m->icon_stage[ri].length : (size_t)ICON_STAGE_INIT_BYTES;
        while (cap < need) cap *= 2u;
        if (cap > ICON_STAGE_MAX_BYTES) cap = ICON_STAGE_MAX_BYTES;
        id<MTLBuffer> grown = [m->device newBufferWithLength:cap options:MTLResourceStorageModeShared];
        if (!grown || !grown.contents) {
            m->icon_stage_short = true;
            return false;
        }
        if (m->icon_stage_dst && m->icon_stage_used > 0u) {
            memcpy(grown.contents, m->icon_stage_dst, m->icon_stage_used);
        }
        release_idle_buffer(&m->icon_stage[ri], slot_is_gpu_idle(m, ri));
        m->icon_stage[ri] = grown;
        m->icon_stage_dst = (uint8_t *)grown.contents;
    }
    if (!m->icon_stage_dst) {
        m->icon_stage_short = true;
        return false;
    }
    return true;
}

// Places a w x h BGRA icon on the atlas shelf and stages its texels for this frame's blit.
static bool icon_upload(UiMetal *m, uint16_t w, uint16_t h, const uint8_t *bgra, uint16_t *ax, uint16_t *ay) {
    if (!icon_stage_reserve(m, w, h)) return false;
    // Copy out before shelf growth because clear_icon_atlas_rect reuses m->icon_raster_buf as scratch.
    size_t bytes = (size_t)w * (size_t)h * 4u;
    memcpy(m->icon_stage_dst + m->icon_stage_used, bgra, bytes);
    if (!icon_shelf_alloc(m, w, h, ax, ay) && (!grow_icon_atlas(m) || !icon_shelf_alloc(m, w, h, ax, ay))) {
        atomic_store_explicit(&m->icon_atlas_full, true, memory_order_release);
        return false;
    }
    m->icon_uploads[m->icon_upload_n++] = (__typeof__(m->icon_uploads[0])){ *ax, *ay, w, h, m->icon_stage_used };
    m->icon_stage_used += (uint32_t)bytes;
    return true;
}

// The live icon_map entry for key, else NULL with *insert_ix the slot a new one takes: the first
// tombstone on the probe path, else the first free slot, else ICON_HASH_SIZE.
static AtlasEntry *icon_map_find(UiMetal *m, uint64_t key, uint32_t *insert_ix) {
    uint32_t mask = ICON_HASH_SIZE - 1u;
    uint32_t home = (uint32_t)(key ^ (key >> 32)) & mask;
    int32_t first_tomb = -1;
    *insert_ix = ICON_HASH_SIZE;
    for (uint32_t p = 0; p < 64u; p++) {
        uint32_t ix = (home + p) & mask;
        AtlasEntry *e = &m->icon_map[ix];
        if (!e->used) { *insert_ix = ix; break; }
        if (e->evicted) { if (first_tomb < 0) first_tomb = (int32_t)ix; continue; }
        if (e->key == key) return e;
    }
    if (first_tomb >= 0) *insert_ix = (uint32_t)first_tomb;
    return NULL;
}

static void enqueue_async_file_icon(UiMetal *m, uint64_t key, uint64_t khash, NSString *spec, uint16_t pw, uint16_t ph, bool urgent) {
    if (!m || m->headless || !m->icon_mu_init || atomic_load(&m->icon_shutdown) || spec.length == 0) return;
    dispatch_queue_t q = urgent ? m->icon_urgent_q : m->icon_prewarm_q;
    if (!q) return;
    pthread_mutex_lock(&m->icon_mu);
    uint32_t seq = icon_mark_inflight_locked(m, key, khash, urgent);
    pthread_mutex_unlock(&m->icon_mu);
    if (seq == 0) return;
    NSString *spec_copy = [spec copy];
    dispatch_async(q, ^{
        if (atomic_load(&m->icon_shutdown)) return;
        uint8_t *rgba = calloc((size_t)ph, (size_t)pw * 4u);
        if (rgba && !raster_file_icon_bgra(spec_copy, pw, ph, rgba)) { free(rgba); rgba = NULL; }
        void (*cb)(void *) = NULL;
        void *ctx = NULL;
        pthread_mutex_lock(&m->icon_mu);
        uint32_t ix = icon_inflight_ix_locked(m, key);
        bool live = ix < m->inflight_icon_count && m->inflight_icons[ix].seq == seq;
        if (live && rgba && !atomic_load(&m->icon_shutdown) && m->ready_count < ICON_READY_CAP) {
            bool was_urgent = m->inflight_icons[ix].urgent;
            m->ready_icons[m->ready_count].key = key;
            m->ready_icons[m->ready_count].khash = khash;
            m->ready_icons[m->ready_count].w = pw;
            m->ready_icons[m->ready_count].h = ph;
            m->ready_icons[m->ready_count].rgba = rgba;
            m->ready_icons[m->ready_count].urgent = was_urgent;
            m->ready_count++;
            if (was_urgent) { cb = m->icon_ready_cb; ctx = m->icon_ready_ctx; }
            rgba = NULL;
        } else if (live) {
            icon_drop_inflight_at_locked(m, ix);
        }
        pthread_mutex_unlock(&m->icon_mu);
        if (rgba) free(rgba);
        if (cb) cb(ctx);
    });
}

static void flush_ready_icons(UiMetal *m) {
    if (!m || m->headless || !m->icon_mu_init || !m->icon_atlas_tex) return;
    for (;;) {
        uint64_t key = 0, khash = 0;
        uint16_t pw = 0, ph = 0;
        uint8_t *rgba = NULL;
        pthread_mutex_lock(&m->icon_mu);
        // An icon this frame's staging cannot take waits in the ready list for the next frame.
        if (m->ready_count > 0 && icon_stage_fits(m, m->ready_icons[m->ready_count - 1].w, m->ready_icons[m->ready_count - 1].h)) {
            m->ready_count--;
            key = m->ready_icons[m->ready_count].key;
            khash = m->ready_icons[m->ready_count].khash;
            pw = m->ready_icons[m->ready_count].w;
            ph = m->ready_icons[m->ready_count].h;
            rgba = m->ready_icons[m->ready_count].rgba;
            m->ready_icons[m->ready_count].rgba = NULL;
            m->ready_icons[m->ready_count].urgent = false;
            icon_clear_inflight_locked(m, key);
        }
        pthread_mutex_unlock(&m->icon_mu);
        if (!rgba) break;

        uint32_t insert_ix = ICON_HASH_SIZE;
        if (!icon_map_find(m, key, &insert_ix) && insert_ix < ICON_HASH_SIZE) {
            uint16_t ax = 0, ay = 0;
            if (icon_upload(m, pw, ph, rgba, &ax, &ay)) {
                m->icon_map[insert_ix] = (AtlasEntry){
                    .key = key, .ax = ax, .ay = ay, .w = pw, .h = ph, .used = true, .evicted = false,
                };
                m->icon_key_hashes[insert_ix] = khash;
            }
        }
        free(rgba);
    }
}

uint64_t ui_metal_evict_icon(UiMetal *m, const uint8_t *key, uint64_t key_len) {
    if (!m || key_len > 4096u) return 0;
    uint64_t evicted = 0;
    if (key_len == 0) {
        for (uint32_t i = 0; i < ICON_HASH_SIZE; i++) {
            if (m->icon_map[i].used && !m->icon_map[i].evicted) {
                m->icon_map[i].evicted = true;
                m->icon_key_hashes[i] = 0;
                evicted++;
            }
        }
        if (m->icon_atlas_tex) atomic_store_explicit(&m->icon_atlas_full, true, memory_order_release);
        if (m->icon_mu_init) {
            pthread_mutex_lock(&m->icon_mu);
            for (uint32_t i = 0; i < m->ready_count; i++) {
                free(m->ready_icons[i].rgba);
                m->ready_icons[i].rgba = NULL;
                evicted++;
            }
            m->ready_count = 0;
            m->inflight_icon_count = 0;
            pthread_mutex_unlock(&m->icon_mu);
        }
        return evicted;
    }
    if (!key) return 0;
    uint64_t khash = fnv1a_bytes(key, (uint32_t)key_len);
    for (uint32_t i = 0; i < ICON_HASH_SIZE; i++) {
        if (m->icon_map[i].used && !m->icon_map[i].evicted && m->icon_key_hashes[i] == khash) {
            m->icon_map[i].evicted = true;
            m->icon_key_hashes[i] = 0;
            evicted++;
        }
    }
    if (m->icon_mu_init) {
        pthread_mutex_lock(&m->icon_mu);
        for (uint32_t i = 0; i < m->ready_count; ) {
            if (m->ready_icons[i].khash == khash) {
                free(m->ready_icons[i].rgba);
                m->ready_count--;
                m->ready_icons[i] = m->ready_icons[m->ready_count];
                m->ready_icons[m->ready_count].rgba = NULL;
                m->ready_icons[m->ready_count].urgent = false;
                evicted++;
            } else {
                i++;
            }
        }
        for (uint32_t i = 0; i < m->inflight_icon_count; ) {
            if (m->inflight_icons[i].khash == khash) icon_drop_inflight_at_locked(m, i);
            else i++;
        }
        pthread_mutex_unlock(&m->icon_mu);
    }
    return evicted;
}

void ui_metal_set_icon_ready_cb(UiMetal *m, void (*cb)(void *), void *ctx) {
    if (!m || !m->icon_mu_init) return;
    dispatch_source_t cancel_t = nil;
    pthread_mutex_lock(&m->icon_mu);
    m->icon_ready_cb = cb;
    m->icon_ready_ctx = ctx;
    atomic_store_explicit(&m->has_icon_ready_cb, cb != NULL, memory_order_release);
    if (!cb) cancel_t = atlas_wake_take_locked(m);
    pthread_mutex_unlock(&m->icon_mu);
    if (cancel_t) dispatch_source_cancel(cancel_t);
}

void ui_metal_set_shader_ready_cb(UiMetal *m, void (*cb)(void *), void *ctx) {
    if (!m || !m->pso_mu_init) return;
    pthread_mutex_lock(&m->pso_mu);
    m->shader_ready_cb = cb;
    m->shader_ready_ctx = ctx;
    pthread_mutex_unlock(&m->pso_mu);
}

// Must not be called from inside the hook itself: the render thread holds post_pass_mu around it.
void ui_metal_set_post_pass(UiMetal *m, UiMetalPostPassFn fn, void *ctx) {
    if (!m) return;
    pthread_mutex_lock(&m->post_pass_mu);
    m->post_pass_fn = fn;
    m->post_pass_ctx = fn ? ctx : NULL;
    pthread_mutex_unlock(&m->post_pass_mu);
}

static bool raster_emoji_bgra(NSString *str, uint16_t pw, uint16_t ph, uint8_t *dst) {
    if (!str || str.length == 0) return false;
    size_t bpr = (size_t)pw * 4u;
    memset(dst, 0, bpr * (size_t)ph);
    CGFloat pt = (CGFloat)ph * 0.75;
    CTFontRef ef = CTFontCreateWithName(CFSTR("AppleColorEmoji"), pt, NULL);
    if (!ef) ef = CTFontCreateUIFontForLanguage(kCTFontUIFontSystem, pt, NULL);
    if (!ef) return false;

    const void *keys[1] = { kCTFontAttributeName };
    const void *vals[1] = { ef };
    CFDictionaryRef attrs = CFDictionaryCreate(NULL, keys, vals, 1, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
    CFAttributedStringRef astr = attrs ? CFAttributedStringCreate(NULL, (__bridge CFStringRef)str, attrs) : NULL;
    CTLineRef line = astr ? CTLineCreateWithAttributedString(astr) : NULL;
    if (!line) {
        if (astr) CFRelease(astr);
        if (attrs) CFRelease(attrs);
        CFRelease(ef);
        return false;
    }

    CGRect gb = CTLineGetBoundsWithOptions(line, kCTLineBoundsUseGlyphPathBounds);
    CGFloat max_dim = (CGFloat)(pw < ph ? pw : ph) - 4.0;
    if (max_dim > 4.0 && (gb.size.width > max_dim || gb.size.height > max_dim)) {
        CGFloat fit = (CGFloat)fmin(max_dim / fmax(gb.size.width, 1.0), max_dim / fmax(gb.size.height, 1.0));
        CTFontRef scaled = CTFontCreateWithName(CFSTR("AppleColorEmoji"), floor(pt * fit), NULL);
        if (scaled) {
            CFRelease(line);
            CFRelease(astr);
            CFRelease(attrs);
            CFRelease(ef);
            ef = scaled;
            vals[0] = ef;
            attrs = CFDictionaryCreate(NULL, keys, vals, 1, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
            astr = attrs ? CFAttributedStringCreate(NULL, (__bridge CFStringRef)str, attrs) : NULL;
            line = astr ? CTLineCreateWithAttributedString(astr) : NULL;
            if (line) gb = CTLineGetBoundsWithOptions(line, kCTLineBoundsUseGlyphPathBounds);
        }
    }

    bool drew = false;
    if (line && gb.size.width > 0.0 && gb.size.height > 0.0) {
        CGColorSpaceRef cs = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        CGContextRef ctx = cs ? CGBitmapContextCreate(
            dst, pw, ph, 8, bpr, cs,
            (CGBitmapInfo)(kCGBitmapByteOrder32Little | kCGImageAlphaPremultipliedFirst)
        ) : NULL;
        if (ctx) {
            CGContextSetAllowsAntialiasing(ctx, true);
            CGContextSetShouldAntialias(ctx, true);
            CGContextSetTextMatrix(ctx, CGAffineTransformIdentity);
            CGFloat dx = ((CGFloat)pw - gb.size.width) * 0.5 - gb.origin.x;
            CGFloat dy = ((CGFloat)ph - gb.size.height) * 0.5 - gb.origin.y;
            CGContextSetTextPosition(ctx, dx, dy);
            CTLineDraw(line, ctx);
            CGContextRelease(ctx);
            drew = true;
        }
        if (cs) CGColorSpaceRelease(cs);
    }
    if (line) CFRelease(line);
    if (astr) CFRelease(astr);
    if (attrs) CFRelease(attrs);
    CFRelease(ef);
    return drew;
}

static const AtlasEntry *lookup_or_raster_icon(
    UiMetal *m,
    uint8_t kind,
    uint8_t weight,
    uint16_t size_milli,
    uint16_t pw,
    uint16_t ph,
    uint32_t dst_w,
    uint32_t dst_h,
    const uint8_t *bytes,
    uint32_t len
) {
    if (!m->icon_atlas_tex || !bytes || len == 0) return NULL;
    uint8_t key_w = weight;
    uint16_t key_sm = size_milli;
    if (kind == UI_ICON_EMOJI) {
        uint16_t side = (pw > 80u || ph > 80u) ? 128u : 80u;
        pw = side; ph = side; key_w = 0u; key_sm = 0u;
    } else if (kind == UI_ICON_FILE) {
        uint16_t side = (pw > 64u || ph > 64u) ? 128u : 64u;
        pw = side; ph = side; key_w = 0u; key_sm = 0u;
    } else {
        if (pw < 8u) pw = 8u;
        if (ph < 8u) ph = 8u;
        if (pw > 128u) pw = 128u;
        if (ph > 128u) ph = 128u;
    }

    uint64_t key = fnv1a_icon_key(kind, key_w, key_sm, pw, ph, bytes, len);
    if (kind == UI_ICON_SYMBOL && size_milli > 0u && dst_w > 0u && dst_h > 0u && (dst_w != pw || dst_h != ph)) {
        key = (key ^ (uint64_t)dst_w) * 1099511628211uLL;
        key = (key ^ (uint64_t)dst_h) * 1099511628211uLL;
        if (key == 0uLL) key = 1uLL;
    }
    uint64_t khash = fnv1a_bytes(bytes, len);
    uint32_t insert_ix = ICON_HASH_SIZE;
    AtlasEntry *hit = icon_map_find(m, key, &insert_ix);
    if (hit) return hit;
    if (insert_ix == ICON_HASH_SIZE) {
        atomic_store_explicit(&m->icon_atlas_full, true, memory_order_release);
        return NULL;
    }
    if (atomic_load_explicit(&m->icon_atlas_full, memory_order_acquire)) return NULL;

    NSString *str = [[NSString alloc] initWithBytes:bytes length:(NSUInteger)len encoding:NSUTF8StringEncoding];
    if (!str || str.length == 0) return NULL;

    // Live windows rasterize filesystem iconForFile: paths on a background queue and show a generic
    // content-type placeholder until ready, so 120 Hz frames never block on disk I/O.
    if (kind == UI_ICON_FILE && !m->headless && !m->capturing_offscreen && [str containsString:@"/"]) {
        enqueue_async_file_icon(m, key, khash, str, pw, ph, true);
        const char *ext = [[str lowercaseString] hasSuffix:@".app"] ? "app" : "dat";
        return lookup_or_raster_icon(m, UI_ICON_FILE, 0u, 0u, pw, ph, pw, ph, (const uint8_t *)ext, 3u);
    }

    if (!icon_stage_fits(m, pw, ph)) return NULL;
    size_t bpr = (size_t)pw * 4u;
    memset(m->icon_raster_buf, 0, bpr * (size_t)ph);

    if (kind == UI_ICON_EMOJI) {
        if (!raster_emoji_bgra(str, pw, ph, m->icon_raster_buf)) return NULL;
    } else if (kind == UI_ICON_SYMBOL) {
#if TARGET_OS_IOS
        UIImageSymbolWeight weights[] = { UIImageSymbolWeightRegular, UIImageSymbolWeightMedium,
                                         UIImageSymbolWeightSemibold, UIImageSymbolWeightBold };
        CGFloat pt = size_milli ? (CGFloat)size_milli / 16.0 : ph / m->scale * 0.82;
        UIImageSymbolConfiguration *cfg = [UIImageSymbolConfiguration configurationWithPointSize:pt
            weight:weights[MIN(weight & 7u, 3u)]];
        if (weight & UI_ICON_MULTICOLOR) {
            cfg = [cfg configurationByApplyingConfiguration:UIImageSymbolConfiguration.configurationPreferringMulticolor];
        }
        UIImage *img = [UIImage systemImageNamed:str withConfiguration:cfg];
#else
        NSImage *img = nil;
        if (@available(macOS 11.0, *)) {
            NSImage *base = [NSImage imageWithSystemSymbolName:str accessibilityDescription:nil];
            if (!base) return NULL;
            bool multicolor = (weight & UI_ICON_MULTICOLOR) != 0u;
            uint8_t bw = weight & 7u;
            CGFloat pt = size_milli > 0u ? ((CGFloat)size_milli / 16.0) : ((CGFloat)ph / (CGFloat)m->scale * 0.82);
            NSFontWeight nw = bw == 1u ? NSFontWeightMedium : (bw == 2u ? NSFontWeightSemibold : (bw >= 3u ? NSFontWeightBold : NSFontWeightRegular));
            NSImageSymbolConfiguration *cfg = [NSImageSymbolConfiguration configurationWithPointSize:pt weight:nw];
            if (multicolor) {
                if (@available(macOS 12.0, *)) {
                    cfg = [cfg configurationByApplyingConfiguration:[NSImageSymbolConfiguration configurationPreferringMulticolor]];
                }
            }
            img = [base imageWithSymbolConfiguration:cfg];
            if (!img) img = base;
        }
#endif
        if (!img) return NULL;

        CGColorSpaceRef cs = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        CGContextRef ctx = cs ? CGBitmapContextCreate(
            m->icon_raster_buf, pw, ph, 8, bpr, cs,
            (CGBitmapInfo)(kCGBitmapByteOrder32Little | kCGImageAlphaPremultipliedFirst)
        ) : NULL;
        if (cs) CGColorSpaceRelease(cs);
        if (!ctx) return NULL;
        CGContextSetInterpolationQuality(ctx, kCGInterpolationHigh);
#if TARGET_OS_IOS
        CGContextTranslateCTM(ctx, 0, ph);
        CGContextScaleCTM(ctx, 1, -1);
        UIGraphicsPushContext(ctx);
#else
        NSGraphicsContext *prev = [NSGraphicsContext currentContext];
        [NSGraphicsContext setCurrentContext:[NSGraphicsContext graphicsContextWithCGContext:ctx flipped:NO]];
#endif
        CGSize isz = img.size;
        CGFloat dw = (CGFloat)pw, dh = (CGFloat)ph, dx = 0.0, dy = 0.0;
        if (isz.width > 0.0 && isz.height > 0.0) {
            // When an explicitly sized SF Symbol slot clamps to 128 px in the atlas, compute the
            // scale against the real destination pixel box and pre-compensate by (pw/rw, ph/rh)
            // so GPU quad stretching preserves both point size and aspect ratio.
            const bool compensate = (kind == UI_ICON_SYMBOL && size_milli > 0u && dst_w > 0u && dst_h > 0u && (dst_w != pw || dst_h != ph));
            double rw = compensate ? (double)dst_w : (double)pw;
            double rh = compensate ? (double)dst_h : (double)ph;
            CGFloat sc = (CGFloat)fmin((rw * 0.92) / isz.width, (rh * 0.92) / isz.height);
            if (size_milli > 0u) sc = (CGFloat)fmin((double)sc, (double)m->scale);
            dw = isz.width * sc * (CGFloat)(compensate ? ((double)pw / rw) : 1.0);
            dh = isz.height * sc * (CGFloat)(compensate ? ((double)ph / rh) : 1.0);
            dx = ((CGFloat)pw - dw) * 0.5;
            dy = ((CGFloat)ph - dh) * 0.5;
        }
#if TARGET_OS_IOS
        [img drawInRect:CGRectMake(dx, dy, dw, dh)];
        UIGraphicsPopContext();
#else
        [img drawInRect:NSMakeRect(dx, dy, dw, dh) fromRect:NSZeroRect operation:NSCompositingOperationSourceOver fraction:1.0];
        [NSGraphicsContext setCurrentContext:prev];
#endif
        CGContextRelease(ctx);

        // Optically center SF Symbols by inked alpha bounds so baseline bearings never shift icons off-center.
        int min_x = (int)pw, min_y = (int)ph, max_x = -1, max_y = -1;
        for (int y = 0; y < (int)ph; y++) {
            const uint8_t *row = m->icon_raster_buf + (size_t)y * bpr;
            for (int x = 0; x < (int)pw; x++) {
                if (row[x * 4 + 3] > 16u) {
                    if (x < min_x) min_x = x;
                    if (x > max_x) max_x = x;
                    if (y < min_y) min_y = y;
                    if (y > max_y) max_y = y;
                }
            }
        }
        if (max_x >= min_x && max_y >= min_y) {
            int sx = (((int)pw - 1) - (min_x + max_x)) / 2;
            int sy = (((int)ph - 1) - (min_y + max_y)) / 2;
            if (sx != 0 || sy != 0) {
                uint8_t *tmp = calloc((size_t)ph, bpr);
                if (tmp) {
                    for (int y = min_y; y <= max_y; y++) {
                        int dy_i = y + sy;
                        if (dy_i < 0 || dy_i >= (int)ph) continue;
                        const uint8_t *src = m->icon_raster_buf + (size_t)y * bpr;
                        uint8_t *dst = tmp + (size_t)dy_i * bpr;
                        for (int x = min_x; x <= max_x; x++) {
                            int dx_i = x + sx;
                            if (dx_i < 0 || dx_i >= (int)pw) continue;
                            memcpy(dst + (size_t)dx_i * 4u, src + (size_t)x * 4u, 4u);
                        }
                    }
                    memcpy(m->icon_raster_buf, tmp, (size_t)ph * bpr);
                    free(tmp);
                }
            }
        }
    } else if (kind == UI_ICON_FILE) {
        if (!raster_file_icon_bgra(str, pw, ph, m->icon_raster_buf)) return NULL;
    } else {
        return NULL;
    }

    uint16_t ax = 0, ay = 0;
    if (!icon_upload(m, pw, ph, m->icon_raster_buf, &ax, &ay)) return NULL;
    m->icon_map[insert_ix] = (AtlasEntry){
        .key = key, .ax = ax, .ay = ay, .w = pw, .h = ph, .used = true, .evicted = false,
    };
    m->icon_key_hashes[insert_ix] = khash;
    return &m->icon_map[insert_ix];
}

static void sync_icon_uv_scale(UiMetal *m, GlyphInst *out_insts, uint32_t count, uint32_t *uv_atlas_size, float *inv_atlas) {
    if (m->icon_atlas_size == *uv_atlas_size || m->icon_atlas_size == 0u) return;
    float ratio = (float)(*uv_atlas_size) / (float)m->icon_atlas_size;
    for (uint32_t k = 0u; k < count; k++) {
        out_insts[k].uv_pos[0] = (_Float16)((float)out_insts[k].uv_pos[0] * ratio);
        out_insts[k].uv_pos[1] = (_Float16)((float)out_insts[k].uv_pos[1] * ratio);
        out_insts[k].uv_size[0] = (_Float16)((float)out_insts[k].uv_size[0] * ratio);
        out_insts[k].uv_size[1] = (_Float16)((float)out_insts[k].uv_size[1] * ratio);
    }
    *uv_atlas_size = m->icon_atlas_size;
    *inv_atlas = 1.0f / (float)m->icon_atlas_size;
}

#if !TARGET_OS_IOS
static void prewarm_icon_entry(
    UiMetal *m,
    const uint8_t *ptr, uint32_t len,
    GlyphInst *out_insts, uint32_t out_count,
    uint32_t *uv_atlas_size, float *inv_atlas
) {
    if (m->headless) {
        (void)lookup_or_raster_icon(m, UI_ICON_FILE, 0u, 0u, 64u, 64u, 64u, 64u, ptr, len);
        sync_icon_uv_scale(m, out_insts, out_count, uv_atlas_size, inv_atlas);
    } else {
        uint64_t key = fnv1a_icon_key(UI_ICON_FILE, 0u, 0u, 64u, 64u, ptr, len);
        uint64_t khash = fnv1a_bytes(ptr, len);
        // Re-asked every frame: one the atlas already holds goes back to disk never.
        uint32_t unused_ix;
        if (icon_map_find(m, key, &unused_ix)) return;
        NSString *str = [[NSString alloc] initWithBytes:ptr length:(NSUInteger)len encoding:NSUTF8StringEncoding];
        if (str.length > 0) enqueue_async_file_icon(m, key, khash, str, 64u, 64u, false);
    }
}

static void shape_icons_prewarm(
    UiMetal *m,
    const IconRun *icons, uint32_t icon_count,
    const uint8_t *text_bytes, uint64_t text_len,
    GlyphInst *out_insts, uint32_t out_count,
    uint32_t *uv_atlas_size
) {
    if (*uv_atlas_size == 0u || !text_bytes) return;
    float inv_atlas = 1.0f / (float)(*uv_atlas_size);
    for (uint32_t i = 0; i < icon_count; i++) {
        const IconRun *ir = &icons[i];
        if ((ir->kind & (uint8_t)UI_ICON_KIND_MASK) != UI_ICON_PREWARM) continue;
        if (ir->byte_len == 0 || ir->byte_len > 4096u ||
            (uint64_t)ir->byte_off > text_len || (uint64_t)ir->byte_len > text_len - (uint64_t)ir->byte_off) {
            continue;
        }
        prewarm_icon_entry(m, text_bytes + ir->byte_off, ir->byte_len, out_insts, out_count, uv_atlas_size, &inv_atlas);
    }
}
#endif

static void shape_icons_to_insts(
    UiMetal *m,
    const IconRun *icons, uint32_t icon_count,
    const uint8_t *text_bytes, uint64_t text_len,
    bool want_overlay,
    int32_t want_band,
    GlyphInst *out_insts, uint32_t *out_count,
    ClipRect *out_clips, uint32_t *out_clip_count, uint32_t fb_cn,
    uint32_t *uv_atlas_size
) {
    if (*uv_atlas_size == 0u) return;
    float inv_atlas = 1.0f / (float)(*uv_atlas_size);
    for (uint32_t i = 0; i < icon_count; i++) {
        const IconRun *ir = &icons[i];
        bool is_ov = (ir->kind & UI_ICON_OVERLAY) != 0u;
        bool clip_indexed = (ir->kind & UI_ICON_CLIP_INDEX) != 0u;
        uint8_t base_kind = ir->kind & (uint8_t)UI_ICON_KIND_MASK;
        uint8_t icon_weight = ir->weight & (uint8_t)(UI_ICON_WEIGHT_MASK | UI_ICON_MULTICOLOR);
        if (ir->byte_len == 0 || ir->byte_len > 4096u || !text_bytes ||
            (uint64_t)ir->byte_off > text_len || (uint64_t)ir->byte_len > text_len - (uint64_t)ir->byte_off) {
            continue;
        }
        const uint8_t *ptr = text_bytes + ir->byte_off;
        uint32_t len = ir->byte_len;

#if TARGET_OS_IOS
        if (base_kind == UI_ICON_FILE || base_kind == UI_ICON_PREWARM) continue;
#else
        if (base_kind == UI_ICON_PREWARM) {
            if (!want_overlay && want_band < 0) {
                prewarm_icon_entry(m, ptr, len, out_insts, *out_count, uv_atlas_size, &inv_atlas);
            }
            continue;
        }
#endif

        if (is_ov != want_overlay) continue;
        if (want_band >= 0 && (int32_t)ui_icon_band(ir) != want_band) continue;
        if (!(ir->rect[2] > 0.5f) || !(ir->rect[3] > 0.5f)) continue;
        bool monochrome_symbol = (base_kind == UI_ICON_SYMBOL) && ((icon_weight & UI_ICON_MULTICOLOR) == 0u);
        // Alpha 0 is faded out for every kind; a full-color color of all zeros would draw it opaque.
        if (ir->rgba[3] == 0u) continue;

        uint32_t clip_ix = UI_NO_CLIP;
        if (clip_indexed) {
            uint32_t ref_ix = 0u;
            memcpy(&ref_ix, &ir->clip, sizeof(ref_ix));
            if (!out_clips || !clip_ok(ref_ix, fb_cn) || ref_ix == UI_NO_CLIP) continue;
            const ClipRect *ref = &out_clips[ref_ix];
            if (!isfinite(ref->rect[0]) || !isfinite(ref->rect[1]) ||
                !isfinite(ref->rect[2]) || !isfinite(ref->rect[3])) continue;
            if (ref->rect[0] != 0.0f || ref->rect[1] != 0.0f ||
                ref->rect[2] != 0.0f || ref->rect[3] != 0.0f) {
                if (!(ref->rect[2] > 0.0f) || !(ref->rect[3] > 0.0f)) continue;
                clip_ix = ref_ix;
            }
        } else if (ir->clip[0] != 0.0f || ir->clip[1] != 0.0f || ir->clip[2] != 0.0f || ir->clip[3] != 0.0f) {
            if (!isfinite(ir->clip[0]) || !isfinite(ir->clip[1]) ||
                !isfinite(ir->clip[2]) || !isfinite(ir->clip[3]) ||
                !(ir->clip[2] > 0.0f) || !(ir->clip[3] > 0.0f)) continue;
            // A clipped icon requires a clip slot; fail closed (drop) when the clip table is full.
            if (!out_clips || !out_clip_count || *out_clip_count >= MAX_CLIPS) continue;
            clip_ix = (*out_clip_count)++;
            out_clips[clip_ix] = (ClipRect){
                .rect = { ir->clip[0], ir->clip[1], ir->clip[2], ir->clip[3] },
                .radii = { 0.0f, 0.0f, 0.0f, 0.0f },
            };
        }

        float quad_wf = fmaxf(0.0f, fminf(65504.0f, ir->rect[2] * m->scale));
        float quad_hf = fmaxf(0.0f, fminf(65504.0f, ir->rect[3] * m->scale));
        float raw_wf = roundf(quad_wf);
        float raw_hf = roundf(quad_hf);
        uint32_t dst_w = (uint32_t)fmaxf(1.0f, raw_wf);
        uint32_t dst_h = (uint32_t)fmaxf(1.0f, raw_hf);
        uint16_t pw = (uint16_t)fminf(128.0f, fmaxf(8.0f, raw_wf));
        uint16_t ph = (uint16_t)fminf(128.0f, fmaxf(8.0f, raw_hf));
        const AtlasEntry *e = lookup_or_raster_icon(m, base_kind, icon_weight, ir->size_milli, pw, ph, dst_w, dst_h, ptr, len);
        sync_icon_uv_scale(m, out_insts, *out_count, uv_atlas_size, &inv_atlas);
        if (!e || e->w == 0u || e->h == 0u) continue;

        GlyphInst *inst = &out_insts[(*out_count)++];
        inst->pos[0] = roundf(ir->rect[0] * m->scale);
        inst->pos[1] = roundf(ir->rect[1] * m->scale);
        inst->size[0] = (_Float16)quad_wf;
        inst->size[1] = (_Float16)quad_hf;
        inst->uv_pos[0] = (_Float16)((float)e->ax * inv_atlas);
        inst->uv_pos[1] = (_Float16)((float)e->ay * inv_atlas);
        inst->uv_size[0] = (_Float16)((float)e->w * inv_atlas);
        inst->uv_size[1] = (_Float16)((float)e->h * inv_atlas);
        if (monochrome_symbol) {
            float a = (float)ir->rgba[3] / 255.0f;
            inst->color = (blood_f16x4){
                (_Float16)(srgb_to_lin(ir->rgba[0]) * a),
                (_Float16)(srgb_to_lin(ir->rgba[1]) * a),
                (_Float16)(srgb_to_lin(ir->rgba[2]) * a),
                (_Float16)a,
            };
        } else if (ir->rgba[3] > 0u && ir->rgba[3] < 255u) {
            inst->color = (blood_f16x4){ 0, 0, 0, (_Float16)(-((float)ir->rgba[3] / 255.0f)) };
        } else {
            inst->color = (blood_f16x4){ 0, 0, 0, 0 };
        }
        inst->clip_ix = clip_ix;
    }
}

static uint32_t clamp_tex_dim(uint32_t pt, float scale) {
    if (!isfinite(scale) || scale <= 0.0f) return 1u;
    double px = round((double)pt * (double)scale);
    if (!(px >= 1.0)) return 1u;
    if (px > 16384.0) return 16384u;
    return (uint32_t)px;
}

static inline void offscreen_target_dims(UiMetal *m, uint32_t *out_w, uint32_t *out_h) {
    uint32_t pw = clamp_tex_dim(m->width_pt, m->scale);
    uint32_t ph = clamp_tex_dim(m->height_pt, m->scale);
#ifdef UI_METAL_TEST
    if (m->test_offscreen_w > 0u && m->test_offscreen_h > 0u) {
        pw = m->test_offscreen_w;
        ph = m->test_offscreen_h;
    }
#endif
    *out_w = pw;
    *out_h = ph;
}

static void create_offscreen_texture(UiMetal *m) {
    @autoreleasepool {
        uint32_t pw, ph;
        offscreen_target_dims(m, &pw, &ph);
        MTLTextureDescriptor *td = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:UI_TARGET_FORMAT width:pw height:ph mipmapped:NO];
        td.usage = MTLTextureUsageRenderTarget | MTLTextureUsageShaderRead;
        td.storageMode = cpu_tex_storage_mode(m->device);
        m->offscreen_tex = [m->device newTextureWithDescriptor:td];
    }
}

static void release_windowed_offscreen(UiMetal *m, bool gpu_idle) {
    if (!m || m->headless) return;
    atomic_store(&m->offscreen_fresh, false);
    if (m->offscreen_tex) {
        if (gpu_idle) [m->offscreen_tex setPurgeableState:MTLPurgeableStateEmpty];
        m->offscreen_tex = nil;
    }
}

static bool ensure_offscreen_texture(UiMetal *m) {
    uint32_t pw, ph;
    offscreen_target_dims(m, &pw, &ph);
    if (m->offscreen_tex && m->offscreen_tex.width == pw && m->offscreen_tex.height == ph) return true;
    create_offscreen_texture(m);
    atomic_store(&m->offscreen_fresh, false);
    return m->offscreen_tex != nil;
}

// The blur ping-pong targets at half-point resolution (a quarter of a Retina display's pixels).
static bool ensure_blur_textures(UiMetal *m) {
    uint32_t w = m->width_pt > 1 ? (m->width_pt / 2u) : 1u;
    uint32_t h = m->height_pt > 1 ? (m->height_pt / 2u) : 1u;
    m->blur_idle_frames = 0u;
    if (m->blur_tex_a && m->blur_tex_b && m->blur_w == w && m->blur_h == h) return true;
    MTLTextureDescriptor *td = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:UI_TARGET_FORMAT width:w height:h mipmapped:NO];
    td.usage = MTLTextureUsageRenderTarget | MTLTextureUsageShaderRead;
    td.storageMode = MTLStorageModePrivate;
    m->blur_tex_a = [m->device newTextureWithDescriptor:td];
    m->blur_tex_b = [m->device newTextureWithDescriptor:td];
    m->blur_w = w;
    m->blur_h = h;
    return m->blur_tex_a && m->blur_tex_b;
}

static void copy_shader_diag(const char *raw, char *dst, size_t cap) {
    if (!dst || cap == 0) return;
    if (!raw || !raw[0]) {
        strlcpy(dst, "unknown shader compile error", cap);
        return;
    }
    const char *hit = strstr(raw, ": error:");
    const char *start = raw;
    if (hit) {
        const char *ls = hit;
        while (ls > raw && ls[-1] != '\n' && ls[-1] != '\r') ls--;
        start = ls;
    }
    size_t w = 0;
    for (const char *p = start; *p && w + 1 < cap; p++) {
        if (*p == '\n' || *p == '\r') {
            if (hit) break;
            if (w > 0 && dst[w - 1] != ' ') dst[w++] = ' ';
        } else if (*p == '\t') {
            dst[w++] = ' ';
        } else {
            dst[w++] = *p;
        }
    }
    dst[w] = '\0';
}

static id<MTLLibrary> source_library(id<MTLDevice> dev, const char *msl_src, size_t len, char *err_buf, size_t err_cap) {
    if (!msl_src || len == 0) {
        copy_shader_diag("empty shader source", err_buf, err_cap);
        return nil;
    }
    NSString *src = [[NSString alloc] initWithBytes:msl_src length:len encoding:NSUTF8StringEncoding];
    if (!src) {
        copy_shader_diag("invalid UTF-8 shader source", err_buf, err_cap);
        return nil;
    }
    NSError *err = nil;
    MTLCompileOptions *opts = [[MTLCompileOptions alloc] init];
    if (@available(macOS 15.0, iOS 18.0, *)) {
        opts.mathMode = MTLMathModeSafe;
    } else {
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
        opts.fastMathEnabled = NO;
#pragma clang diagnostic pop
    }
    id<MTLLibrary> lib = [dev newLibraryWithSource:src options:opts error:&err];
    if (!lib) copy_shader_diag(err.localizedDescription.UTF8String, err_buf, err_cap);
    return lib;
}

// Startup, first use and live reload share the same entry points and blend contracts.
static bool build_pipeline(UiMetalPipelines *p, UiPipeline pass, char *diag, size_t cap) {
    static NSString *const names[PIPE_COUNT][2] = {
        [PIPE_QUAD]   = { @"quad_vs", @"quad_fs" },
        [PIPE_TRI]    = { @"tri_vs", @"tri_fs" },
        [PIPE_GLYPH]  = { @"glyph_vs", @"glyph_fs" },
        [PIPE_ICON]   = { @"glyph_vs", @"icon_fs" },
        [PIPE_STROKE] = { @"stroke_vs", @"stroke_fs" },
        [PIPE_IMAGE]  = { @"image_vs", @"image_fs" },
        [PIPE_BLUR]   = { @"vs_fullscreen", @"fs_blur" },
        [PIPE_FROST]  = { @"vs_frosted", @"fs_frosted" },
    };
    MTLRenderPipelineDescriptor *pd = [MTLRenderPipelineDescriptor new];
    pd.vertexFunction = [p->library newFunctionWithName:names[pass][0]];
    pd.fragmentFunction = [p->library newFunctionWithName:names[pass][1]];
    if (!pd.vertexFunction || !pd.fragmentFunction) {
        copy_shader_diag("missing required Metal shader entrypoint", diag, cap);
        return false;
    }

    MTLRenderPipelineColorAttachmentDescriptor *color = pd.colorAttachments[0];
    color.pixelFormat = UI_TARGET_FORMAT;
    if (pass != PIPE_BLUR) {
        // Premultiplied source-over except for the dual-source mask of vibrancy
        // quads (punch a hole) and the alpha of a frosted composite.
        MTLBlendFactor dst = pass == PIPE_QUAD ? MTLBlendFactorOneMinusSource1Alpha : MTLBlendFactorOneMinusSourceAlpha;
        color.blendingEnabled = YES;
        color.sourceRGBBlendFactor = MTLBlendFactorOne;
        color.sourceAlphaBlendFactor = pass == PIPE_FROST ? MTLBlendFactorSource1Alpha : MTLBlendFactorOne;
        color.destinationRGBBlendFactor = dst;
        color.destinationAlphaBlendFactor = dst;
    }
    NSError *err = nil;
    p->state[pass] = [p->library.device newRenderPipelineStateWithDescriptor:pd error:&err];
    if (!p->state[pass]) copy_shader_diag(err.localizedDescription.UTF8String, diag, cap);
    return p->state[pass] != nil;
}

// No file or driver-cache prerequisite. A source edit made before regeneration, or
// a device that rejects the offline library, takes the same MSL path as live reload.
static bool open_ui_pipelines(UiMetal *m, char *diag, size_t cap) {
    UiMetalPipelines *p = &m->pipelines;
#if TARGET_OS_OSX
    unsigned char digest[CC_SHA256_DIGEST_LENGTH];
    _Static_assert(sizeof(ui_metallib_source_hash) == sizeof(digest) + 1, "Metal source digest size");
    CC_SHA256(ui_shaders_msl, sizeof(ui_shaders_msl) - 1, digest);
    if (memcmp(digest, ui_metallib_source_hash, sizeof(digest)) == 0) {
        // Static bytes outlive the library; the empty destructor avoids a copy.
        dispatch_data_t data = dispatch_data_create(ui_metallib, sizeof(ui_metallib), NULL, ^{});
        if (data) p->library = [m->device newLibraryWithData:data error:NULL];
        if (p->library && build_pipeline(p, PIPE_QUAD, diag, cap)) {
#ifdef UI_METAL_TEST
            m->used_metallib = true;
#endif
            return true;
        }
    }
#endif
    p->library = source_library(m->device, ui_shaders_msl, sizeof(ui_shaders_msl) - 1, diag, cap);
    return p->library && build_pipeline(p, PIPE_QUAD, diag, cap);
}

// Reload validates all eight stages, including effects the current window hasn't used.
static bool build_ui_pipelines(id<MTLDevice> dev, const char *src, size_t len,
                               UiMetalPipelines *out, char *diag, size_t cap) {
    out->library = source_library(dev, src, len, diag, cap);
    if (!out->library) return false;
    for (UiPipeline i = 0; i < PIPE_COUNT; i++) {
        if (!build_pipeline(out, i, diag, cap)) return false;
    }
    return true;
}

static bool frame_pipelines(UiMetal *m, const UiLastFrame *f, bool frost, UiMetalPipelines *out) {
    const bool needed[PIPE_COUNT] = {
        [PIPE_TRI] = f->base_t_count || f->ov_t_count,
        [PIPE_GLYPH] = f->base_g_count || f->ov_g_count,
        [PIPE_ICON] = f->base_ic_count || f->ov_ic_count,
        [PIPE_STROKE] = f->base_s_count || f->ov_s_count,
        [PIPE_IMAGE] = f->base_i_count || f->ov_i_count,
        [PIPE_BLUR] = frost,
        [PIPE_FROST] = frost,
    };
    pthread_mutex_lock(&m->pso_mu);
    *out = m->pipelines;
    uint64_t generation = m->shader_reload_gen;
    pthread_mutex_unlock(&m->pso_mu);

    bool added = false;
    for (UiPipeline i = 0; i < PIPE_COUNT; i++) {
        if (!needed[i] || out->state[i]) continue;
        char diag[512];
        if (!build_pipeline(out, i, diag, sizeof(diag))) {
            fprintf(stderr, "ui metal PSO error: %s\n", diag);
            return false;
        }
        added = true;
    }
    if (added) {
        // The UI thread is the only lazy builder. A reload that finished while
        // Metal compiled owns the next frame; never publish over that library.
        pthread_mutex_lock(&m->pso_mu);
        if (m->shader_reload_gen == generation) m->pipelines = *out;
        pthread_mutex_unlock(&m->pso_mu);
    }
    return true;
}

static void apply_compiled_ui_pipelines_locked(
    UiMetal *m,
    bool ok,
    const UiMetalPipelines *cand,
    uint32_t elapsed_ms,
    const char *err_msg
) {
    if (ok && cand) {
        m->pipelines = *cand;
        atomic_store(&m->offscreen_fresh, false);
        m->shader_reload_state = 2u;
        m->shader_reload_ms = elapsed_ms;
        snprintf(m->shader_reload_msg, sizeof(m->shader_reload_msg), "Shaders reloaded (%u ms)", elapsed_ms);
    } else {
        m->shader_reload_state = 3u;
        m->shader_reload_ms = elapsed_ms;
        strlcpy(m->shader_reload_msg, err_msg && err_msg[0] ? err_msg : "shader compile error", sizeof(m->shader_reload_msg));
    }
    m->shader_reload_gen++;
}

// Windowed callers must invoke on the main thread (matches AppKit/CoreAnimation layer ownership).
void ui_metal_set_overlay_layer(UiMetal *m, void *ca_metal_layer_or_null) {
    if (!m || m->headless) return;
    CAMetalLayer *ov = ca_metal_layer_or_null ? (__bridge CAMetalLayer *)ca_metal_layer_or_null : nil;
    CAMetalLayer *prev = m->overlay_layer;
    if (ov == prev) return;
    m->overlay_layer = ov;
    // Mark a newly attached layer dirty because we cannot clear CAMetalLayer.contents on detach/attach;
    // if the caller reuses a layer and the first frame has no painted overlay primitives, clear it once.
    m->overlay_dirty = (ov != nil);
    if (prev && m->overlay_allocated) {
        // Shrink to a valid 1x1 size (CGSizeZero is ignored) so CoreAnimation
        // discards the hidden overlay's cached full-window IOSurface drawables without blocking on
        // nextDrawable. Any drawable already submitted stays retained by its command buffer.
        // Avoid setting prev.contents = nil: on macOS that detaches CAMetalLayer's
        // internal CAImageQueue so subsequent nextDrawable/present calls stop compositing.
        [CATransaction begin];
        [CATransaction setDisableActions:YES];
        prev.drawableSize = CGSizeMake(1.0, 1.0);
        [CATransaction commit];
    }
    m->overlay_allocated = false;
    if (ov) {
        ov.device = m->device;
        ov.pixelFormat = UI_TARGET_FORMAT;
        ov.framebufferOnly = YES;
        ov.opaque = NO;
        CGColorSpaceRef srgb = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        if (srgb) { ov.colorspace = srgb; CGColorSpaceRelease(srgb); }
        ov.contentsScale = m->scale;
        ov.drawableSize = m->layer ? m->layer.drawableSize : CGSizeMake(m->width_pt * m->scale, m->height_pt * m->scale);
        // Valid values are 2 or 3 (1 throws NSInvalidArgumentException). Double buffering cuts
        // one full-window drawable while the overlay layer is active above sibling views.
        ov.maximumDrawableCount = 2;
    }
}

bool ui_metal_register_material(
    UiMetal *m, uint32_t slot,
    const char *msl_src, size_t msl_len,
    const char *fn_name, size_t fn_len,
    char *err_buf, size_t err_cap
) {
    if (err_buf && err_cap > 0) err_buf[0] = '\0';
    if (!m || !m->device || !m->pso_mu_init || slot == 0u || slot > UI_MAX_MATERIALS) {
        copy_shader_diag("invalid material slot or renderer unavailable", err_buf, err_cap);
        return false;
    }
    if (!msl_src || msl_len == 0) {
        pthread_mutex_lock(&m->pso_mu);
        m->materials.state[slot - 1u] = nil;
        bool any = false;
        for (uint32_t i = 0; i < UI_MAX_MATERIALS; i++) {
            if (m->materials.state[i]) { any = true; break; }
        }
        m->materials.any = any;
        atomic_store(&m->offscreen_fresh, false);
        pthread_mutex_unlock(&m->pso_mu);
        return true;
    }
    if (msl_len > (8u << 20)) {
        copy_shader_diag("material shader source exceeds 8 MiB limit", err_buf, err_cap);
        return false;
    }
    if (!fn_name || fn_len == 0 || fn_len > 1024u) {
        copy_shader_diag("invalid material fragment function name", err_buf, err_cap);
        return false;
    }
    @autoreleasepool {
        NSString *entry = [[NSString alloc] initWithBytes:fn_name length:fn_len encoding:NSUTF8StringEncoding];
        if (!entry) {
            copy_shader_diag("invalid UTF-8 material function name", err_buf, err_cap);
            return false;
        }
        bool standalone = memmem(msl_src, msl_len, "struct QuadInst", 15) != NULL;
        id<MTLLibrary> lib = nil;
        if (standalone) {
            lib = source_library(m->device, msl_src, msl_len, err_buf, err_cap);
        } else {
            size_t base_len = sizeof(ui_shaders_msl) - 1;
            size_t total = base_len + 1 + msl_len;
            char *joined = malloc(total);
            if (!joined) {
                copy_shader_diag("out of memory compiling material shader", err_buf, err_cap);
                return false;
            }
            memcpy(joined, ui_shaders_msl, base_len);
            joined[base_len] = '\n';
            memcpy(joined + base_len + 1, msl_src, msl_len);
            lib = source_library(m->device, joined, total, err_buf, err_cap);
            free(joined);
        }
        if (!lib) return false;

        id<MTLFunction> frag = [lib newFunctionWithName:entry];
        if (!frag) {
            copy_shader_diag("material fragment entrypoint not found", err_buf, err_cap);
            return false;
        }
        id<MTLFunction> vert = [lib newFunctionWithName:@"quad_vs"];
        if (!vert) {
            pthread_mutex_lock(&m->pso_mu);
            id<MTLLibrary> base_lib = m->pipelines.library;
            pthread_mutex_unlock(&m->pso_mu);
            if (base_lib) vert = [base_lib newFunctionWithName:@"quad_vs"];
        }
        if (!vert) {
            copy_shader_diag("missing quad_vs vertex entrypoint for material", err_buf, err_cap);
            return false;
        }
        MTLRenderPipelineDescriptor *pd = [MTLRenderPipelineDescriptor new];
        pd.vertexFunction = vert;
        pd.fragmentFunction = frag;
        MTLRenderPipelineColorAttachmentDescriptor *color = pd.colorAttachments[0];
        color.pixelFormat = UI_TARGET_FORMAT;
        color.blendingEnabled = YES;
        color.sourceRGBBlendFactor = MTLBlendFactorOne;
        color.sourceAlphaBlendFactor = MTLBlendFactorOne;
        color.destinationRGBBlendFactor = MTLBlendFactorOneMinusSource1Alpha;
        color.destinationAlphaBlendFactor = MTLBlendFactorOneMinusSource1Alpha;
        NSError *err = nil;
        id<MTLRenderPipelineState> pso = [m->device newRenderPipelineStateWithDescriptor:pd error:&err];
        if (!pso) {
            copy_shader_diag(err.localizedDescription.UTF8String, err_buf, err_cap);
            return false;
        }
        pthread_mutex_lock(&m->pso_mu);
        m->materials.state[slot - 1u] = pso;
        m->materials.any = true;
        atomic_store(&m->offscreen_fresh, false);
        pthread_mutex_unlock(&m->pso_mu);
        return true;
    }
}

static inline uint32_t quad_material_slot(uint32_t kind) {
    if (kind > UI_QUAD_MATERIAL_BASE && kind <= UI_QUAD_MATERIAL_BASE + UI_MAX_MATERIALS) {
        return kind - UI_QUAD_MATERIAL_BASE;
    }
    return 0u;
}

static void draw_quads_range(
    id<MTLRenderCommandEncoder> enc,
    const QuadInst *quads,
    id<MTLBuffer> quad_buf,
    id<MTLBuffer> clip_buf,
    const FrameUniforms *u,
    id<MTLRenderPipelineState> default_pso,
    const UiMaterialPipelines *mats,
    uint32_t start,
    uint32_t count
) {
    if (count == 0u) return;
    [enc setVertexBuffer:quad_buf offset:0 atIndex:0];
    [enc setVertexBytes:u length:sizeof(*u) atIndex:1];
    [enc setFragmentBuffer:quad_buf offset:0 atIndex:0];
    [enc setFragmentBytes:u length:sizeof(*u) atIndex:1];
    [enc setFragmentBuffer:clip_buf offset:0 atIndex:2];
    if (!mats || !mats->any) {
        [enc setRenderPipelineState:default_pso];
        [enc drawPrimitives:MTLPrimitiveTypeTriangle vertexStart:0 vertexCount:6 instanceCount:count baseInstance:start];
        return;
    }
    id<MTLRenderPipelineState> bound = nil;
    uint32_t run_start = start;
    uint32_t limit = start + count;
    while (run_start < limit) {
        uint32_t s0 = quad_material_slot(quads[run_start].kind);
        id<MTLRenderPipelineState> pso = (s0 > 0u && mats->state[s0 - 1u]) ? mats->state[s0 - 1u] : default_pso;
        uint32_t run_end = run_start + 1u;
        while (run_end < limit) {
            uint32_t sn = quad_material_slot(quads[run_end].kind);
            id<MTLRenderPipelineState> npso = (sn > 0u && mats->state[sn - 1u]) ? mats->state[sn - 1u] : default_pso;
            if (npso != pso) break;
            run_end++;
        }
        if (pso != bound) {
            [enc setRenderPipelineState:pso];
            bound = pso;
        }
        [enc drawPrimitives:MTLPrimitiveTypeTriangle vertexStart:0 vertexCount:6 instanceCount:run_end - run_start baseInstance:run_start];
        run_start = run_end;
    }
}
bool ui_metal_reload_shaders_from_source(UiMetal *m, const char *msl_src, size_t len, char *err_buf, size_t err_cap) {
    if (err_buf && err_cap > 0) err_buf[0] = '\0';
    if (!m || !m->device || !m->pso_mu_init) {
        copy_shader_diag("renderer unavailable", err_buf, err_cap);
        return false;
    }
    pthread_mutex_lock(&m->pso_mu);
    uint64_t my_seq = ++m->shader_reload_req_seq;
    m->shader_reload_state = 1u;
    pthread_mutex_unlock(&m->pso_mu);
    char diag[512] = { 0 };
    UiMetalPipelines cand = {0};
    uint64_t t0 = now_ns(m);
    bool ok = false;
    @autoreleasepool {
        ok = build_ui_pipelines(m->device, msl_src, len, &cand, diag, sizeof(diag));
    }
    uint32_t elapsed_ms = (uint32_t)((now_ns(m) - t0) / 1000000uLL);
    if (!ok && err_buf && err_cap > 0) strlcpy(err_buf, diag, err_cap);
    void (*cb)(void *) = NULL;
    void *ctx = NULL;
    pthread_mutex_lock(&m->pso_mu);
    if (!atomic_load(&m->shader_shutdown) && my_seq == m->shader_reload_req_seq) {
        apply_compiled_ui_pipelines_locked(m, ok, &cand, elapsed_ms, diag);
        cb = m->shader_ready_cb;
        ctx = m->shader_ready_ctx;
    }
    pthread_mutex_unlock(&m->pso_mu);
    if (cb) cb(ctx);
    return ok;
}

bool ui_metal_reload_shaders_async(UiMetal *m, const uint8_t *msl_src, uint64_t len) {
    if (!m || !m->device || !m->pso_mu_init || !msl_src || len == 0 || len > (8u << 20)) return false;
    if (atomic_load(&m->shader_shutdown)) return false;
    NSData *payload = [NSData dataWithBytes:msl_src length:(NSUInteger)len];
    if (!payload) return false;

    pthread_mutex_lock(&m->pso_mu);
    if (atomic_load(&m->shader_shutdown)) {
        pthread_mutex_unlock(&m->pso_mu);
        return false;
    }
    if (!m->shader_reload_q) {
        dispatch_queue_attr_t qattr = dispatch_queue_attr_make_with_qos_class(DISPATCH_QUEUE_SERIAL, QOS_CLASS_USER_INITIATED, 0);
        m->shader_reload_q = dispatch_queue_create("blood.ui.shader-reload", qattr);
    }
    dispatch_queue_t rq = m->shader_reload_q;
    uint64_t my_seq = ++m->shader_reload_req_seq;
    m->shader_reload_state = 1u;
    pthread_mutex_unlock(&m->pso_mu);
    if (!rq) return false;

    id<MTLDevice> dev = m->device;
    dispatch_async(rq, ^{
        @autoreleasepool {
            if (atomic_load(&m->shader_shutdown)) return;
            pthread_mutex_lock(&m->pso_mu);
            bool superseded = (my_seq < m->shader_reload_req_seq);
            pthread_mutex_unlock(&m->pso_mu);
            if (superseded) return;

            char diag[512] = { 0 };
            UiMetalPipelines cand = {0};
            uint64_t t0 = now_ns(m);
            bool ok = build_ui_pipelines(dev, (const char *)payload.bytes, payload.length, &cand, diag, sizeof(diag));
            uint32_t elapsed_ms = (uint32_t)((now_ns(m) - t0) / 1000000uLL);

            void (*cb)(void *) = NULL;
            void *ctx = NULL;
            pthread_mutex_lock(&m->pso_mu);
            if (!atomic_load(&m->shader_shutdown) && my_seq == m->shader_reload_req_seq) {
                apply_compiled_ui_pipelines_locked(m, ok, &cand, elapsed_ms, diag);
                cb = m->shader_ready_cb;
                ctx = m->shader_ready_ctx;
            }
            pthread_mutex_unlock(&m->pso_mu);
            if (cb) cb(ctx);
        }
    });
    return true;
}

uint64_t ui_metal_shader_reload_status(UiMetal *m, uint8_t *msg_out, uint64_t msg_cap) {
    if (!m || !m->pso_mu_init) return 0;
    pthread_mutex_lock(&m->pso_mu);
    uint32_t gen = (uint32_t)(m->shader_reload_gen & 0xFFFFFFFFuLL);
    uint64_t st  = (uint64_t)(m->shader_reload_state & 0xFu);
    uint64_t ms  = (uint64_t)(m->shader_reload_ms > 0xFFFFu ? 0xFFFFu : m->shader_reload_ms);
    size_t n = strlen(m->shader_reload_msg);
    if (n > 0xFFFu) n = 0xFFFu;
    if (msg_out && msg_cap > 0) {
        if (n > (size_t)msg_cap) n = (size_t)msg_cap;
        if (n > 0) memcpy(msg_out, m->shader_reload_msg, n);
    } else {
        n = 0;
    }
    pthread_mutex_unlock(&m->pso_mu);
    return (uint64_t)gen | (st << 32) | (ms << 36) | ((uint64_t)n << 52);
}

// One separable blur direction: src into dst with taps step apart (in uv units).
static bool encode_blur_pass(id<MTLRenderPipelineState> blur_pso, id<MTLCommandBuffer> cb, id<MTLTexture> src, id<MTLTexture> dst, float step_x, float step_y) {
    MTLRenderPassDescriptor *bp = [MTLRenderPassDescriptor renderPassDescriptor];
    bp.colorAttachments[0].texture = dst;
    bp.colorAttachments[0].loadAction = MTLLoadActionDontCare;
    bp.colorAttachments[0].storeAction = MTLStoreActionStore;
    id<MTLRenderCommandEncoder> be = [cb renderCommandEncoderWithDescriptor:bp];
    if (!be) return false;
    float step[2] = { step_x, step_y };
    [be setRenderPipelineState:blur_pso];
    [be setFragmentTexture:src atIndex:0];
    [be setFragmentBytes:step length:sizeof(step) atIndex:0];
    [be drawPrimitives:MTLPrimitiveTypeTriangle vertexStart:0 vertexCount:3];
    [be endEncoding];
    return true;
}

// On an Apple Silicon Mac with one built-in GPU, enumeration avoids the cost
// of default device selection. Keep the OS choice on multi-GPU machines,
// for headless/external devices, and on platforms without MTLCopyAllDevices.
static id<MTLDevice> ui_default_device(void) {
#if TARGET_OS_OSX && defined(__arm64__)
    @autoreleasepool {
        NSArray<id<MTLDevice>> *devices = MTLCopyAllDevices();
        if (devices.count == 1) {
            id<MTLDevice> only = devices.firstObject;
            if (!only.isHeadless && !only.isRemovable) return only;
        }
    }
#endif
    return MTLCreateSystemDefaultDevice();
}

UiMetal *ui_metal_create(void *ca_metal_layer_or_null, uint32_t width_pt, uint32_t height_pt, float scale, bool headless) {
    UiMetal *m = calloc(1, sizeof(UiMetal));
    if (!m) return NULL;
    if (mach_timebase_info(&m->tb) != KERN_SUCCESS || m->tb.numer == 0 || m->tb.denom == 0) {
        m->tb.numer = 1;
        m->tb.denom = 1;
    }
    trace_init(&m->trace);
    m->width_pt = width_pt;
    m->height_pt = height_pt;
    m->scale = (isfinite(scale) && scale > 0.0f) ? scale : 2.0f;
    m->headless = headless;
    m->shelf_x = 1; m->shelf_y = 1; m->shelf_h = 0;
    m->icon_shelf_x = 2; m->icon_shelf_y = 2; m->icon_shelf_h = 0;
    atomic_init(&m->offscreen_fresh, false);
    atomic_init(&m->atlas_reset_bits, 0u);
    atomic_init(&m->icon_atlas_full, false);
    atomic_init(&m->icon_shutdown, false);
    atomic_init(&m->has_icon_ready_cb, false);
    atomic_init(&m->shader_shutdown, false);
    if (pthread_mutex_init(&m->icon_mu, NULL) != 0) { free(m); return NULL; }
    if (pthread_mutex_init(&m->post_pass_mu, NULL) != 0) { pthread_mutex_destroy(&m->icon_mu); free(m); return NULL; }
    if (pthread_mutex_init(&m->pso_mu, NULL) != 0) {
        pthread_mutex_destroy(&m->post_pass_mu);
        pthread_mutex_destroy(&m->icon_mu);
        free(m);
        return NULL;
    }
    m->icon_mu_init = true;
    m->pso_mu_init = true;

    m->device = ui_default_device();
    if (!m->device) { ui_metal_destroy(m); return NULL; }
    m->queue = [m->device newCommandQueue];
    m->inflight = dispatch_semaphore_create(RING_COUNT);
    if (!m->queue || !m->inflight) {
        fprintf(stderr, "ui metal: no command queue or frame semaphore\n");
        ui_metal_destroy(m);
        return NULL;
    }

    for (uint32_t i = 0; i < RING_COUNT; i++) {
        m->gpu_done[i] = dispatch_group_create();
        m->slot_done[i] = dispatch_group_create();
        if (!m->gpu_done[i] || !m->slot_done[i]) { ui_metal_destroy(m); return NULL; }
    }
    m->async_state = [UiMetalAsyncState new];
    if (!m->async_state) { ui_metal_destroy(m); return NULL; }
    atomic_init(&m->async_state->fail_bits, 0u);
    char init_diag[512] = { 0 };
    if (!open_ui_pipelines(m, init_diag, sizeof(init_diag))) {
        fprintf(stderr, "ui metal PSO error: %s\n", init_diag[0] ? init_diag : "unknown");
        ui_metal_destroy(m);
        return NULL;
    }

    if (headless) {
        // offscreen_tex is allocated lazily on the first headless render or capture.
    } else if (ca_metal_layer_or_null) {
        m->layer = (__bridge CAMetalLayer *)ca_metal_layer_or_null;
        m->layer.device = m->device;
        m->layer.pixelFormat = UI_TARGET_FORMAT;
        // Framebuffer-only until a frame first frosts: the blur reads the drawable, and a drawable
        // still framebuffer-only skips its frost (ui_metal_render) rather than fault.
        m->layer.framebufferOnly = YES;
        m->layer.opaque = NO;
        // Tag sRGB consistently with srgb_to_lin, shell_mac.m content_bg, uploaded sRGB images,
        // and Linux wgpu so WindowServer performs the exact sRGB -> display gamut transform.
        CGColorSpaceRef srgb = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        if (srgb) { m->layer.colorspace = srgb; CGColorSpaceRelease(srgb); }
        m->layer.contentsScale = m->scale;
        m->layer.drawableSize = CGSizeMake(width_pt * m->scale, height_pt * m->scale);
        // Keep 3 on the main layer to match RING_COUNT for stall-free 120 Hz ProMotion triple buffering.
        m->layer.maximumDrawableCount = 3;
    } else {
        // A windowed renderer without a drawable layer can never present a frame.
        fprintf(stderr, "ui metal: windowed renderer without a CAMetalLayer\n");
        ui_metal_destroy(m);
        return NULL;
    }
    return m;
}

void ui_metal_resize(UiMetal *m, uint32_t width_pt, uint32_t height_pt, float scale) {
    if (!m) return;
    float next_scale = (isfinite(scale) && scale > 0.0f) ? scale : m->scale;
    if (width_pt == m->width_pt && height_pt == m->height_pt && next_scale == m->scale) return;
    if (next_scale != m->scale) {
        // A glyph raster is keyed by size, weight, glyph and subpixel bin, never by the backing
        // scale, so 1x texels would be drawn half size on a 2x display: rebuild the atlas on the
        // next frame, through the same GPU-idle gate an exhausted atlas uses.
        atomic_fetch_or_explicit(&m->atlas_reset_bits, ATLAS_RESET_OTHER, memory_order_release);
        if (m->icon_atlas_tex) atomic_store_explicit(&m->icon_atlas_full, true, memory_order_release);
        m->scale = next_scale;
        txb_frame_cache_clear(m);
    }
    m->width_pt = width_pt;
    m->height_pt = height_pt;
    atomic_store(&m->offscreen_fresh, false);
    m->last_frame.valid = false;
    m->offscreen_tex = nil;
    m->blur_tex_a = nil;
    m->blur_tex_b = nil;
    m->blur_w = 0u;
    m->blur_h = 0u;
    m->blur_idle_frames = 0u;
    if (!m->headless) {
        if (m->layer) {
            m->layer.contentsScale = m->scale;
            m->layer.drawableSize = CGSizeMake(width_pt * m->scale, height_pt * m->scale);
        }
        if (m->overlay_layer) {
            m->overlay_layer.contentsScale = m->scale;
            m->overlay_layer.drawableSize = CGSizeMake(width_pt * m->scale, height_pt * m->scale);
        }
    }
}

// The texture image id `img` names: an uploaded image, or IMAGE_EXTERNAL and a bound external slot.
static id<MTLTexture> image_texture(UiMetal *m, uint32_t img, uint32_t *premul) {
    *premul = 0u;
    if ((img & UI_IMAGE_EXTERNAL) != 0u) {
        uint32_t slot = img & ~UI_IMAGE_EXTERNAL;
        if (slot < 1 || slot > UI_MAX_EXTERNAL) return nil;
        *premul = m->ext_premul[slot - 1] ? 1u : 0u;
        return m->externals[slot - 1];
    }
    return (img >= 1 && img <= MAX_IMAGES) ? m->images[img - 1] : nil;
}

// Draws `count` image instances from `first` in `buf`, one draw per run of instances naming the
// same image; an instance whose image is not uploaded, or whose external slot is unbound, draws nothing.
static void draw_images(UiMetal *m, id<MTLRenderPipelineState> image_pso, id<MTLRenderCommandEncoder> enc, id<MTLBuffer> buf, const ImageInst *insts, uint32_t first, uint32_t count, id<MTLBuffer> clips_buf, const FrameUniforms *u) {
    if (count == 0) return;
    [enc setRenderPipelineState:image_pso];
    [enc setVertexBuffer:buf offset:0 atIndex:0];
    [enc setVertexBytes:u length:sizeof(*u) atIndex:1];
    [enc setFragmentBuffer:buf offset:0 atIndex:0];
    [enc setFragmentBuffer:clips_buf offset:0 atIndex:2];
    [enc setFragmentBytes:u length:sizeof(*u) atIndex:3];
    uint32_t i = first;
    uint32_t end = first + count;
    while (i < end) {
        uint32_t img = insts[i].image;
        uint32_t j = i + 1;
        while (j < end && insts[j].image == img) j++;
        uint32_t premul = 0u;
        id<MTLTexture> tex = image_texture(m, img, &premul);
        if (tex) {
            if (img >= 1u && img <= MAX_IMAGES) {
                uint32_t slot = img - 1u;
                uint8_t ak = m->image_active[slot];
                if (ak < RING_COUNT && m->image_ring[slot][ak] == tex) {
                    if (m->replay_pending) {
                        m->image_ring_mask[slot][ak] |= IMAGE_RING_REPLAY_BIT;
                    } else if (m->encode_ri < RING_COUNT) {
                        m->image_ring_mask[slot][ak] |= (uint8_t)(1u << m->encode_ri);
                    }
                }
            }
            [enc setFragmentTexture:tex atIndex:0];
            [enc setFragmentBytes:&premul length:sizeof(premul) atIndex:1];
            [enc drawPrimitives:MTLPrimitiveTypeTriangle vertexStart:0 vertexCount:6 instanceCount:j - i baseInstance:i];
        }
        i = j;
    }
}

static void draw_tris(UiMetal *m, id<MTLRenderPipelineState> tri_pso, id<MTLRenderCommandEncoder> enc, uint32_t ri, uint32_t start, uint32_t count, const FrameUniforms *u) {
    if (count == 0) return;
    [enc setRenderPipelineState:tri_pso];
    [enc setVertexBuffer:m->slots[ri].tris.buffer offset:0 atIndex:0];
    [enc setVertexBytes:u length:sizeof(*u) atIndex:1];
    [enc setFragmentBuffer:m->slots[ri].tris.buffer offset:0 atIndex:0];
    [enc setFragmentBytes:u length:sizeof(*u) atIndex:1];
    [enc setFragmentBuffer:m->slots[ri].clips.buffer offset:0 atIndex:2];
    [enc drawPrimitives:MTLPrimitiveTypeTriangle vertexStart:0 vertexCount:6 instanceCount:count baseInstance:start];
}

static void draw_strokes(UiMetal *m, id<MTLRenderPipelineState> stroke_pso, id<MTLRenderCommandEncoder> enc, uint32_t ri, uint32_t start, uint32_t count, const FrameUniforms *u) {
    if (count == 0) return;
    [enc setRenderPipelineState:stroke_pso];
    [enc setVertexBuffer:m->slots[ri].strokes.buffer offset:0 atIndex:0];
    [enc setVertexBytes:u length:sizeof(*u) atIndex:1];
    [enc setFragmentBuffer:m->slots[ri].strokes.buffer offset:0 atIndex:0];
    [enc setFragmentBytes:u length:sizeof(*u) atIndex:1];
    [enc setFragmentBuffer:m->slots[ri].clips.buffer offset:0 atIndex:2];
    [enc drawPrimitives:MTLPrimitiveTypeTriangle vertexStart:0 vertexCount:6 instanceCount:count baseInstance:start];
}

uint64_t ui_metal_render(
    UiMetal *m,
    const QuadInst *quads, uint32_t quad_count,
    const TextRun *runs, uint32_t run_count,
    const uint8_t *text_bytes, uint64_t text_len,
    const StrokeInst *strokes, uint32_t stroke_count,
    const ImageInst *images, uint32_t image_count,
    bool sync_transaction,
    float sidebar_w_pt
) {
    return ui_metal_render_frame(
        m, quads, quad_count, NULL, 0, NULL, 0, runs, run_count, text_bytes, text_len,
        strokes, stroke_count, images, image_count, NULL, 0,
        sidebar_w_pt, sync_transaction ? UI_METAL_FRAME_SYNC : 0u
    );
}

static void draw_icons_range(
    UiMetal *m,
    id<MTLRenderPipelineState> icon_pso,
    id<MTLRenderCommandEncoder> enc,
    uint32_t ri,
    uint32_t start,
    uint32_t count,
    const FrameUniforms *u
) {
    if (count == 0u || !m->icon_atlas_tex) return;
    [enc setRenderPipelineState:icon_pso];
    [enc setVertexBuffer:m->slots[ri].icons.buffer offset:0 atIndex:0];
    [enc setVertexBytes:u length:sizeof(*u) atIndex:1];
    [enc setFragmentBytes:u length:sizeof(*u) atIndex:1];
    [enc setFragmentTexture:m->icon_atlas_tex atIndex:0];
    [enc setFragmentBuffer:m->slots[ri].clips.buffer offset:0 atIndex:2];
    [enc drawPrimitives:MTLPrimitiveTypeTriangle vertexStart:0 vertexCount:6 instanceCount:count baseInstance:start];
}

static void draw_glyphs_range(
    UiMetal *m,
    id<MTLRenderPipelineState> glyph_pso,
    id<MTLRenderCommandEncoder> enc,
    uint32_t ri,
    uint32_t start,
    uint32_t count,
    const FrameUniforms *u
) {
    if (count == 0u || !m->atlas_tex) return;
    [enc setRenderPipelineState:glyph_pso];
    [enc setVertexBuffer:m->slots[ri].glyphs.buffer offset:0 atIndex:0];
    [enc setVertexBytes:u length:sizeof(*u) atIndex:1];
    [enc setFragmentBytes:u length:sizeof(*u) atIndex:1];
    [enc setFragmentBuffer:m->slots[ri].clips.buffer offset:0 atIndex:2];
    draw_glyphs(m, enc, ri, start, count);
}

static void draw_layer(
    UiMetal *m,
    id<MTLRenderCommandEncoder> enc,
    uint32_t ri,
    const FrameUniforms *u,
    const UiMetalPipelines *psos,
    const UiMaterialPipelines *mats,
    uint32_t q_start, uint32_t q_count,
    uint32_t t_start, uint32_t t_count,
    uint32_t i_start, uint32_t i_count,
    uint32_t s_start, uint32_t s_count,
    uint32_t ic_start, uint32_t ic_count,
    uint32_t g_start, uint32_t g_count,
    uint32_t max_band,
    const uint32_t band_mask[UI_BAND_MASK_WORDS],
    const UiLayerBands *bands
) {
    const InstanceSlot *slot = &m->slots[ri];
    const QuadInst *qdst = slot->quads.items;
    const TriInst *tdst = slot->tris.items;
    const ImageInst *idst = slot->images.items;
    const StrokeInst *sdst = slot->strokes.items;
    if (max_band == 0u) {
        draw_quads_range(enc, qdst, slot->quads.buffer, slot->clips.buffer, u, psos->state[PIPE_QUAD], mats, q_start, q_count);
        draw_tris(m, psos->state[PIPE_TRI], enc, ri, t_start, t_count, u);
        draw_images(m, psos->state[PIPE_IMAGE], enc, slot->images.buffer, idst, i_start, i_count, slot->clips.buffer, u);
        draw_strokes(m, psos->state[PIPE_STROKE], enc, ri, s_start, s_count, u);
        draw_icons_range(m, psos->state[PIPE_ICON], enc, ri, ic_start, ic_count, u);
        draw_glyphs_range(m, psos->state[PIPE_GLYPH], enc, ri, g_start, g_count, u);
        return;
    }
    uint32_t qi = q_start, qe = q_start + q_count;
    uint32_t ti = t_start, te = t_start + t_count;
    uint32_t ii = i_start, ie = i_start + i_count;
    uint32_t si = s_start, se = s_start + s_count;
    for (uint32_t b = ui_band_mask_next(band_mask, 0u); b <= UI_MAX_DRAW_BAND; b = ui_band_mask_next(band_mask, b + 1u)) {
        if (qi < qe) {
            uint32_t q_end = ui_quad_band_end(qdst, qi, qe, b);
            if (q_end > qi) {
                draw_quads_range(enc, qdst, slot->quads.buffer, slot->clips.buffer, u, psos->state[PIPE_QUAD], mats, qi, q_end - qi);
                qi = q_end;
            }
        }
        if (ti < te) {
            uint32_t t_end = ui_tri_band_end(tdst, ti, te, b);
            if (t_end > ti) {
                draw_tris(m, psos->state[PIPE_TRI], enc, ri, ti, t_end - ti, u);
                ti = t_end;
            }
        }
        if (ii < ie) {
            uint32_t i_end = ui_image_band_end(idst, ii, ie, b);
            if (i_end > ii) {
                draw_images(m, psos->state[PIPE_IMAGE], enc, slot->images.buffer, idst, ii, i_end - ii, slot->clips.buffer, u);
                ii = i_end;
            }
        }
        if (si < se) {
            uint32_t s_end = ui_stroke_band_end(sdst, si, se, b);
            if (s_end > si) {
                draw_strokes(m, psos->state[PIPE_STROKE], enc, ri, si, s_end - si, u);
                si = s_end;
            }
        }
        if (bands->icons.count[b] > 0u) {
            draw_icons_range(m, psos->state[PIPE_ICON], enc, ri, bands->icons.start[b], bands->icons.count[b], u);
        }
        if (bands->glyphs.count[b] > 0u) {
            draw_glyphs_range(m, psos->state[PIPE_GLYPH], enc, ri, bands->glyphs.start[b], bands->glyphs.count[b], u);
        }
    }
}

// Bind the active render-target pixel dimensions for frag_pt, since live CAMetalLayer
// drawableSize can differ by 1-2 px from round(viewport_pt * scale) under sync_metal_scale.
static inline void bind_target_px(id<MTLRenderCommandEncoder> enc, id<MTLTexture> tex) {
    float px[2] = { (float)(tex ? tex.width : 1u), (float)(tex ? tex.height : 1u) };
    [enc setFragmentBytes:px length:sizeof(px) atIndex:4];
}

static bool encode_frame_passes(
    UiMetal *m,
    id<MTLCommandBuffer> cb,
    id<MTLTexture> target_tex,
    id<MTLTexture> overlay_tex,
    bool skip_overlay,
    const UiLastFrame *f,
    bool post_pass_on
) {
    uint32_t ri = f->ri;
    if (!target_tex) return false;
    FrameUniforms u = f->uniforms;

    UiMetalPipelines psos = {0};
    UiMaterialPipelines mats = {0};
    bool split_overlay = overlay_tex != nil;
    // Skip cross-view blur when the overlay renders into its own transparent layer above sibling NSViews.
    bool frost = !split_overlay && !skip_overlay && f->frost_n && !target_tex.framebufferOnly;
    if (!frame_pipelines(m, f, frost, &psos)) return false;
    if (m->pso_mu_init) {
        pthread_mutex_lock(&m->pso_mu);
        mats = m->materials;
        pthread_mutex_unlock(&m->pso_mu);
    }

    MTLRenderPassDescriptor *rpd = [MTLRenderPassDescriptor renderPassDescriptor];
    rpd.colorAttachments[0].texture = target_tex;
    rpd.colorAttachments[0].loadAction = MTLLoadActionClear;
    rpd.colorAttachments[0].storeAction = MTLStoreActionStore;
    // Clear to alpha=0 so macOS NSVisualEffectView vibrancy shines through sidebar!
    rpd.colorAttachments[0].clearColor = MTLClearColorMake(0.0, 0.0, 0.0, 0.0);

    id<MTLRenderCommandEncoder> enc = [cb renderCommandEncoderWithDescriptor:rpd];
    if (!enc) return false;
    bind_target_px(enc, target_tex);

    draw_layer(
        m, enc, ri, &u, &psos, &mats,
        0u, f->base_q_end,
        0u, f->base_t_count,
        0u, f->base_i_count,
        0u, f->base_s_count,
        0u, f->base_ic_count,
        0u, f->base_g_count,
        f->base_max_band, f->base_band_mask, &m->slots[ri].base_bands
    );
    if (frost && ensure_blur_textures(m)) {
        // Close the base pass, blur it at half-point resolution (three spacings, both directions),
        // then reopen the target and lay the blur inside each frosted quad before the overlay draws.
        [enc endEncoding];
        enc = nil;
        float sx = 1.0f / (float)m->blur_w;
        float sy = 1.0f / (float)m->blur_h;
        bool blurred = encode_blur_pass(psos.state[PIPE_BLUR], cb, target_tex, m->blur_tex_a, 1.5f * sx, 0.0f)
            && encode_blur_pass(psos.state[PIPE_BLUR], cb, m->blur_tex_a, m->blur_tex_b, 0.0f, 1.5f * sy)
            && encode_blur_pass(psos.state[PIPE_BLUR], cb, m->blur_tex_b, m->blur_tex_a, 3.2f * sx, 0.0f)
            && encode_blur_pass(psos.state[PIPE_BLUR], cb, m->blur_tex_a, m->blur_tex_b, 0.0f, 3.2f * sy)
            && encode_blur_pass(psos.state[PIPE_BLUR], cb, m->blur_tex_b, m->blur_tex_a, 6.0f * sx, 0.0f)
            && encode_blur_pass(psos.state[PIPE_BLUR], cb, m->blur_tex_a, m->blur_tex_b, 0.0f, 6.0f * sy);
        MTLRenderPassDescriptor *op = [MTLRenderPassDescriptor renderPassDescriptor];
        op.colorAttachments[0].texture = target_tex;
        op.colorAttachments[0].loadAction = MTLLoadActionLoad;
        op.colorAttachments[0].storeAction = MTLStoreActionStore;
        enc = [cb renderCommandEncoderWithDescriptor:op];
        if (!enc) return false;
        bind_target_px(enc, target_tex);
        if (blurred && m->slots[ri].quads.buffer && m->slots[ri].clips.buffer) {
            [enc setRenderPipelineState:psos.state[PIPE_FROST]];
            [enc setFragmentTexture:m->blur_tex_b atIndex:0];
            [enc setFragmentBuffer:m->slots[ri].quads.buffer offset:0 atIndex:1];
            [enc setFragmentBuffer:m->slots[ri].clips.buffer offset:0 atIndex:2];
            for (uint32_t i = 0; i < f->frost_n; i++) {
                uint32_t quad_ix = f->frost_quad[i];
                [enc setVertexBytes:&f->frost[i] length:sizeof(f->frost[i]) atIndex:0];
                [enc setFragmentBytes:&f->frost[i] length:sizeof(f->frost[i]) atIndex:0];
                [enc setFragmentBytes:&quad_ix length:sizeof(quad_ix) atIndex:3];
                [enc drawPrimitives:MTLPrimitiveTypeTriangle vertexStart:0 vertexCount:6];
            }
        }
    }
    if (split_overlay) {
        [enc endEncoding];
        enc = nil;
        MTLRenderPassDescriptor *orpd = [MTLRenderPassDescriptor renderPassDescriptor];
        orpd.colorAttachments[0].texture = overlay_tex;
        orpd.colorAttachments[0].loadAction = MTLLoadActionClear;
        orpd.colorAttachments[0].storeAction = MTLStoreActionStore;
        orpd.colorAttachments[0].clearColor = MTLClearColorMake(0.0, 0.0, 0.0, 0.0);
        enc = [cb renderCommandEncoderWithDescriptor:orpd];
        if (!enc) return false;
        bind_target_px(enc, overlay_tex);
    }
    if (!skip_overlay) {
        draw_layer(
            m, enc, ri, &u, &psos, &mats,
            f->ov_q_start, f->ov_q_count,
            f->base_t_count, f->ov_t_count,
            f->base_i_count, f->ov_i_count,
            f->ov_s_start, f->ov_s_count,
            f->ov_ic_start, f->ov_ic_count,
            f->ov_g_start, f->ov_g_count,
            f->ov_max_band, f->ov_band_mask, &m->slots[ri].ov_bands
        );
    }
    [enc endEncoding];

    pthread_mutex_lock(&m->post_pass_mu);
    if (post_pass_on && m->post_pass_fn && target_tex) {
        m->post_pass_fn(
            m->post_pass_ctx,
            (__bridge void *)m->device,
            (__bridge void *)cb,
            (__bridge void *)target_tex,
            m->width_pt,
            m->height_pt,
            m->scale
        );
    }
    pthread_mutex_unlock(&m->post_pass_mu);
#if !TARGET_OS_IOS
    if (target_tex == m->offscreen_tex && !m->device.hasUnifiedMemory) {
        id<MTLBlitCommandEncoder> sblit = [cb blitCommandEncoder];
        if (sblit) {
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
            [sblit synchronizeResource:target_tex];
#pragma clang diagnostic pop
            [sblit endEncoding];
        }
    }
#endif
    return true;
}

// Zero selects the latest submission. A reused slot is proof its previous
// ticket finished: a group is never entered until the prior leave.
uint64_t ui_metal_gpu_fence(UiMetal *m, uint64_t ticket) {
    if (!m) return 0;
    if (!ticket) ticket = m->gpu_serial;
    for (uint32_t i = 0; i < RING_COUNT; i++) {
        if (m->gpu_ticket[i] == ticket)
            return dispatch_group_wait(m->gpu_done[i], DISPATCH_TIME_NOW) == 0 ? 0 : ticket;
    }
    return 0;
}

static inline uint64_t atlas_reset_remaining_ns(const UiMetal *m) {
    if (m->last_atlas_reset_ns == 0uLL) return 0uLL;
    uint64_t now = now_ns(m);
    if (now <= m->last_atlas_reset_ns) return ATLAS_RESET_COOLDOWN_NS;
    uint64_t elapsed = now - m->last_atlas_reset_ns;
    return elapsed >= ATLAS_RESET_COOLDOWN_NS ? 0uLL : (ATLAS_RESET_COOLDOWN_NS - elapsed);
}

static inline bool atlas_reset_ready(const UiMetal *m) {
    return atlas_reset_remaining_ns(m) == 0uLL;
}

static inline uint64_t metal_frame_wait_ns(const UiMetal *m) {
#ifdef UI_METAL_TEST
    if (m && m->test_frame_wait_ns > 0uLL) return m->test_frame_wait_ns;
#else
    (void)m;
#endif
    return FRAME_WAIT_NS;
}

// A dropped onscreen frame can leave glyphs or icons staged that the next frame must rebuild;
// keep one retry wake armed (with bounded backoff) instead of stranding the window blank.
static void finish_onscreen_drop(UiMetal *m, bool use_offscreen) {
    m->glyph_budget_active = false;
    if (use_offscreen || !m->icon_mu_init) return;
    bool need_reset = atomic_load_explicit(&m->atlas_reset_bits, memory_order_acquire) != 0u ||
                      atomic_load_explicit(&m->icon_atlas_full, memory_order_acquire) ||
                      m->glyph_blit_n > 0u || m->icon_upload_n > 0u || m->icon_atlas_prev != nil;
    bool has_urgent_ready = false;
    pthread_mutex_lock(&m->icon_mu);
    for (uint32_t i = 0; i < m->ready_count; i++) {
        if (m->ready_icons[i].urgent) { has_urgent_ready = true; break; }
    }
    pthread_mutex_unlock(&m->icon_mu);
    bool has_immediate = m->immediate_wake_needed || need_reset || has_urgent_ready ||
                         m->icon_stage_short || m->glyph_stage_short || m->glyph_budget_short;
    uint64_t rem_ns = m->atlas_overflowed ? atlas_reset_remaining_ns(m) : 0uLL;
    if (m->atlas_overflowed && rem_ns == 0uLL) has_immediate = true;
    if (has_immediate) {
        m->immediate_wake_needed = true;
        uint8_t shift = m->drop_retry_shift < 4u ? m->drop_retry_shift : 4u;
        uint64_t base_ns = ATLAS_DROP_RETRY_BASE_NS;
        uint64_t max_ns = ATLAS_DROP_RETRY_MAX_NS;
#ifdef UI_METAL_TEST
        if (m->test_drop_retry_base_ns > 0uLL) {
            base_ns = m->test_drop_retry_base_ns;
            max_ns = base_ns <= (UINT64_MAX >> 4) ? (base_ns << 4) : UINT64_MAX;
        }
#endif
        uint64_t delay_ns = base_ns <= (UINT64_MAX >> shift) ? (base_ns << shift) : UINT64_MAX;
        if (delay_ns > max_ns) delay_ns = max_ns;
        if (atlas_wake_schedule(m, delay_ns) && m->drop_retry_shift < 4u) {
            m->drop_retry_shift++;
        }
    } else if (m->atlas_overflowed && rem_ns > 0uLL) {
        (void)atlas_wake_schedule(m, rem_ns);
    }
}

#ifdef UI_METAL_TEST
bool ui_metal_test_sim_onscreen_drop(UiMetal *m, bool budget_short, bool overflow) {
    if (!m) return false;
    m->glyph_budget_short = budget_short;
    m->atlas_overflowed = overflow;
    finish_onscreen_drop(m, false);
    return ui_metal_test_atlas_wake_armed(m);
}
void ui_metal_test_set_drop_retry_base_ns(UiMetal *m, uint64_t base_ns) {
    if (m) m->test_drop_retry_base_ns = base_ns;
}
void ui_metal_test_mark_icon_atlas_full(UiMetal *m) {
    if (m) atomic_store_explicit(&m->icon_atlas_full, true, memory_order_release);
}
bool ui_metal_test_icon_atlas_full(UiMetal *m) {
    return m ? atomic_load_explicit(&m->icon_atlas_full, memory_order_acquire) : false;
}
void ui_metal_test_mark_async_icon_grow_fail(UiMetal *m) {
    if (m && m->async_state) {
        atomic_fetch_or_explicit(&m->async_state->fail_bits, UI_ASYNC_FAIL_ICON_GROW, memory_order_release);
    }
}
void ui_metal_test_queue_ready_icon(UiMetal *m, uint64_t key, bool urgent) {
    if (!m || !m->icon_mu_init) return;
    pthread_mutex_lock(&m->icon_mu);
    if (m->ready_count < ICON_READY_CAP) {
        uint8_t *rgba = calloc(1u, 4u);
        if (rgba) {
            m->ready_icons[m->ready_count] = (__typeof__(m->ready_icons[0])){
                .key = key, .khash = 0u, .w = 1u, .h = 1u, .rgba = rgba, .urgent = urgent,
            };
            m->ready_count++;
        }
    }
    pthread_mutex_unlock(&m->icon_mu);
}
bool ui_metal_test_promote_ready_icon(UiMetal *m, uint64_t key) {
    if (!m || !m->icon_mu_init) return false;
    pthread_mutex_lock(&m->icon_mu);
    m->urgent_ready_promoted = false;
    (void)icon_mark_inflight_locked(m, key, 0u, false);
    (void)icon_mark_inflight_locked(m, key, 0u, true);
    bool promoted = m->urgent_ready_promoted;
    pthread_mutex_unlock(&m->icon_mu);
    return promoted;
}
uint8_t ui_metal_test_drop_retry_shift(UiMetal *m) { return m ? m->drop_retry_shift : 0u; }
bool ui_metal_test_immediate_wake_needed(UiMetal *m) { return m ? m->immediate_wake_needed : false; }
void ui_metal_test_set_frame_wait_ns(UiMetal *m, uint64_t ns) {
    if (m) m->test_frame_wait_ns = ns;
}
bool ui_metal_test_has_async_icon_grow_fail(UiMetal *m) {
    if (!m || !m->async_state) return false;
    return (atomic_load_explicit(&m->async_state->fail_bits, memory_order_acquire) & UI_ASYNC_FAIL_ICON_GROW) != 0u;
}
bool ui_metal_test_take_inflight(UiMetal *m) {
    if (!m || !m->inflight) return false;
    return dispatch_semaphore_wait(m->inflight, DISPATCH_TIME_NOW) == 0;
}
void ui_metal_test_release_inflight(UiMetal *m) {
    if (m && m->inflight) dispatch_semaphore_signal(m->inflight);
}
#endif

// Deliver the icon-ready wake for a windowed atlas reset (glyph or icon) so an idle window repaints.
// Windowed only: copies icon_ready_cb under icon_mu, then invokes it outside icon_mu after the
// caller released its inflight permits. Leaves immediate_wake_needed latched until a clean
// onscreen commit clears it, so a dropped follow-up frame or missing callback is never stranded.
static void wake_for_icon_atlas_reset(UiMetal *m) {
    if (!m || m->headless || !m->immediate_wake_needed || !m->icon_mu_init) return;
    pthread_mutex_lock(&m->icon_mu);
    void (*cb)(void *) = m->icon_ready_cb;
    void *ctx = m->icon_ready_ctx;
    pthread_mutex_unlock(&m->icon_mu);
    if (!cb) return;
    cb(ctx);
}

// Restore UI_ASYNC_FAIL_ICON_GROW if draining all RING_COUNT permits timed out after
// consume_async_failures already cleared fail_bits, so a subsequent ensure_offscreen_rendered
// still sees it; when wake_window is true on a non-headless renderer (windowed offscreen),
// latch immediate_wake_needed and wake after all held permits have been signaled.
static void recover_icon_grow_drain_timeout(UiMetal *m, uint32_t async_fail, bool wake_window) {
    bool want_reset = (async_fail & UI_ASYNC_FAIL_ICON_GROW) != 0u &&
                      atomic_load_explicit(&m->icon_atlas_full, memory_order_acquire);
    if (!want_reset) return;
    if (m->async_state) {
        atomic_fetch_or_explicit(&m->async_state->fail_bits, UI_ASYNC_FAIL_ICON_GROW, memory_order_release);
    }
    if (wake_window && !m->headless) {
        m->immediate_wake_needed = true;
        wake_for_icon_atlas_reset(m);
    }
}

// Only after taking an in-flight permit. A failed encode keeps the slot free;
// pending blits still mark the atlas for reset before its next use.
static uint64_t drop_frame(UiMetal *m, bool wake_icon_reset) {
    if (m->icon_atlas_prev) {
        m->last_frame.valid = false;
        atomic_store(&m->offscreen_fresh, false);
    }
    m->icon_stage_dst = NULL;
    m->glyph_stage_dst = NULL;
    m->dropped_frames++;
    finish_onscreen_drop(m, m->frame_offscreen);
    dispatch_semaphore_signal(m->inflight);
    if (wake_icon_reset) wake_for_icon_atlas_reset(m);
    return 0;
}

static uint32_t consume_async_failures(UiMetal *m) {
    if (!m || !m->async_state) return 0u;
    if (__builtin_expect(atomic_load_explicit(&m->async_state->fail_bits, memory_order_acquire) == 0u, 1)) {
        return 0u;
    }
    uint32_t failed = atomic_exchange_explicit(&m->async_state->fail_bits, 0u, memory_order_acquire);
    if ((failed & UI_ASYNC_FAIL_ICON_GROW) != 0u) {
        atomic_store_explicit(&m->icon_atlas_full, true, memory_order_release);
        m->last_frame.valid = false;
        atomic_store(&m->offscreen_fresh, false);
    }
    if ((failed & UI_ASYNC_FAIL_OVERLAY_CLEAR) != 0u && m->overlay_layer) {
        m->overlay_dirty = true;
    }
    if ((failed & UI_ASYNC_FAIL_ATLAS_CLEAR) != 0u) {
        atomic_fetch_or_explicit(&m->atlas_reset_bits, ATLAS_RESET_OTHER, memory_order_release);
        m->last_frame.valid = false;
        atomic_store(&m->offscreen_fresh, false);
    }
    return failed;
}

// Caller must have drained all RING_COUNT in-flight permits before wiping icon_atlas_tex.
static void reset_icon_atlas_idle(UiMetal *m) {
    if (!m->headless) m->immediate_wake_needed = true;
    m->icon_atlas_prev = nil;
    memset(m->icon_map, 0, sizeof(m->icon_map));
    memset(m->icon_key_hashes, 0, sizeof(m->icon_key_hashes));
    m->icon_shelf_x = 2; m->icon_shelf_y = 2; m->icon_shelf_h = 0;
    clear_icon_atlas(m);
    m->icon_upload_n = 0;
    m->icon_stage_used = 0;
    if (m->icon_mu_init) {
        pthread_mutex_lock(&m->icon_mu);
        for (uint32_t i = 0; i < m->ready_count; i++) {
            free(m->ready_icons[i].rgba);
            m->ready_icons[i].rgba = NULL;
        }
        m->ready_count = 0;
        m->inflight_icon_count = 0;
        pthread_mutex_unlock(&m->icon_mu);
    }
    m->last_frame.valid = false;
    atomic_store(&m->offscreen_fresh, false);
}

#ifdef UI_METAL_TEST
void ui_metal_test_reset_icon_atlas_idle(UiMetal *m) {
    if (m) reset_icon_atlas_idle(m);
}
#endif

// The host only borrows the input slices. Every submitted instance belongs
// to this frame's ring slot.
uint64_t ui_metal_render_frame(
    UiMetal *m,
    const QuadInst *quads, uint32_t quad_count,
    const TriInst *tris, uint32_t tri_count,
    const IconRun *icons, uint32_t icon_count,
    const TextRun *runs, uint32_t run_count,
    const uint8_t *text_bytes, uint64_t text_len,
    const StrokeInst *strokes, uint32_t stroke_count,
    const ImageInst *images, uint32_t image_count,
    const ClipRect *clips, uint32_t clip_count,
    float sidebar_w_pt,
    uint32_t flags
) {
    bool sync_transaction = (flags & UI_METAL_FRAME_SYNC) != 0u;
    bool offscreen_only = (flags & UI_METAL_FRAME_OFFSCREEN) != 0u;
    bool no_glyph_budget = (flags & UI_METAL_FRAME_NO_GLYPH_BUDGET) != 0u;
    if (!m) return 0;
    // Without a queue and its permits every frame would wait forever for a signal nothing sends.
    if (!m->queue || !m->inflight) return 0;
    @autoreleasepool {
        bool use_offscreen = m->headless || offscreen_only;
        bool atlas_reset = false;
        m->frame_offscreen = use_offscreen;
        const bool tracing = __builtin_expect(m->trace.enabled, 0);
        UiMetalTraceFrame tf = { 0 };
        uint64_t t_tr0 = 0uLL, t_tr_p = 0uLL, t_tr_up = 0uLL, t_tr_ic = 0uLL, t_tr_dr = 0uLL;
        if (tracing) {
            t_tr0 = now_ns(m);
            memset(&m->trace.cur, 0, sizeof(m->trace.cur));
        }
        // Recover from any failed async icon-atlas growth or overlay clear before taking a permit,
        // so resetting an unpopulated atlas can drain all RING_COUNT permits without deadlocking.
        uint32_t async_fail = consume_async_failures(m);
        // Icons or glyphs staged by a frame that never committed name unwritten atlas texels: start over.
        if (m->icon_upload_n > 0 || m->icon_atlas_prev) atomic_store_explicit(&m->icon_atlas_full, true, memory_order_release);
        if (m->glyph_blit_n > 0) atomic_fetch_or_explicit(&m->atlas_reset_bits, ATLAS_RESET_OTHER, memory_order_release);
        if (m->atlas_overflowed && atlas_reset_ready(m)) {
            m->atlas_overflowed = false;
            atomic_fetch_or_explicit(&m->atlas_reset_bits, ATLAS_RESET_OVERFLOW, memory_order_release);
        }
        if (atomic_load_explicit(&m->atlas_reset_bits, memory_order_acquire) != 0u ||
            atomic_load_explicit(&m->icon_atlas_full, memory_order_acquire)) {
            // Start an exhausted atlas over only with the GPU idle: take every permit, so no
            // submitted frame is still reading the texels this frame is about to overwrite. If the
            // GPU does not idle within FRAME_WAIT_NS, leave the atlas exhausted and drop this frame
            // rather than overwrite texels a live frame still samples.
            dispatch_time_t idle_by = dispatch_time(DISPATCH_TIME_NOW, (int64_t)metal_frame_wait_ns(m));
            uint32_t held = 0;
            while (held < RING_COUNT && dispatch_semaphore_wait(m->inflight, idle_by) == 0) held++;
            for (uint32_t i = 0; i < held; i++) dispatch_semaphore_signal(m->inflight);
            if (held < RING_COUNT) {
                m->dropped_frames++;
                if (tracing) trace_finish_drop(m, use_offscreen, sync_transaction, t_tr0, t_tr0, 0uLL, TRACE_PH_PERMIT, 0u, &tf);
                finish_onscreen_drop(m, use_offscreen);
                recover_icon_grow_drain_timeout(m, async_fail, use_offscreen);
                return 0;
            }
            (void)consume_async_failures(m);
            // Clear the reasons before resetting so a concurrent replace_face / eviction cannot be lost.
            uint32_t atlas_reasons = atomic_exchange_explicit(&m->atlas_reset_bits, 0u, memory_order_acq_rel);
            if (atlas_reasons != 0u) {
                m->atlas_overflowed = false;
                if (!m->headless) m->immediate_wake_needed = true;
                if (!m->headless && use_offscreen) atlas_reset = true;
                if (atlas_reasons == ATLAS_RESET_OVERFLOW) {
                    uint64_t rt = now_ns(m);
                    m->last_atlas_reset_ns = rt ? rt : 1uLL;
                }
                memset(m->glyph_map, 0, sizeof(m->glyph_map));
                m->shelf_x = 1; m->shelf_y = 1; m->shelf_h = 0;
                if (m->atlas_tex) m->atlas_needs_clear = true;
                clear_font_ids(m);
                txb_frame_cache_clear(m);
                m->glyph_blit_n = 0;
                m->glyph_stage_used = 0;
                for (uint32_t i = 0; i < m->large_glyph_count; i++) m->large_glyph_tex[i] = nil;
                m->large_glyph_count = 0;
                m->large_glyph_bytes = 0;
                m->glyph_limit_reported = false;
                m->last_frame.valid = false;
                atomic_store(&m->offscreen_fresh, false);
            }
            if (atomic_exchange_explicit(&m->icon_atlas_full, false, memory_order_acq_rel)) {
                reset_icon_atlas_idle(m);
                if (!m->headless && use_offscreen) atlas_reset = true;
            }
        }
        // Three frames may be in flight; the fourth upload waits here for one to finish, but only
        // for FRAME_WAIT_NS: a GPU that has not completed a frame since then must not wedge the
        // render thread, so the frame is dropped and counted instead.
        if (dispatch_semaphore_wait(m->inflight, dispatch_time(DISPATCH_TIME_NOW, (int64_t)FRAME_WAIT_NS)) != 0) {
            m->dropped_frames++;
            if (tracing) trace_finish_drop(m, use_offscreen, sync_transaction, t_tr0, t_tr0, 0uLL, TRACE_PH_PERMIT, 0u, &tf);
            finish_onscreen_drop(m, use_offscreen);
            if (atlas_reset) wake_for_icon_atlas_reset(m);
            return 0;
        }
        if (tracing) {
            t_tr_p = now_ns(m);
            tf.ph[TRACE_PH_PERMIT] = trace_ns_to_us(trace_ns_diff(t_tr_p, t_tr0));
        }
        // The slot advances only after this frame's command buffer is committed: a frame that bails
        // out below hands its permit back, so its slot is free again, while advancing here wrapped a
        // fourth frame onto a slot the GPU was still reading.
        uint32_t ri = m->ring_ix;
        InstanceSlot *slot = &m->slots[ri];
        bool sidebar = use_offscreen && isfinite(sidebar_w_pt) && sidebar_w_pt > 0.0f;
        uint32_t sn = strokes ? stroke_count : 0u;
        uint32_t fb_cn = clips ? MIN(clip_count, MAX_CLIPS) : 0u;
        // Each shaped run appends at most one clip. Even unclipped strokes
        // and triangles require a bound clip buffer for their fragment shader.
        uint64_t clip_slots = (uint64_t)fb_cn + icon_count + run_count;
        if (!clip_slots && (quad_count || sidebar || image_count || tri_count || sn)) clip_slots = 1;
        if (!reserve_instances(m, &slot->quads, (uint64_t)quad_count + sidebar, sizeof(QuadInst), 1024) ||
            !reserve_instances(m, &slot->tris, tri_count, sizeof(TriInst), 256) ||
            !reserve_instances(m, &slot->icons, icon_count, sizeof(GlyphInst), 64) ||
            !reserve_instances(m, &slot->clips, MIN(clip_slots, MAX_CLIPS), sizeof(ClipRect), 64) ||
            !reserve_instances(m, &slot->strokes, sn, sizeof(StrokeInst), 256) ||
            !reserve_instances(m, &slot->images, image_count, sizeof(ImageInst), 64) ||
            (runs && run_count && !ensure_glyph_atlas(m))) {
            fprintf(stderr, "ui metal: could not allocate frame storage\n");
            m->dropped_quads += quad_count;
            if (tracing) trace_finish_drop(m, use_offscreen, sync_transaction, t_tr0, t_tr_p, 0uLL, TRACE_PH_UPLOAD, 0u, &tf);
            return drop_frame(m, atlas_reset);
        }
        if (tracing) { uint64_t t = now_ns(m); t_tr_up += trace_ns_diff(t, t_tr_p); t_tr_p = t; }
        if (icon_count > 0 && icons && !m->icon_atlas_tex) {
            (void)ensure_icon_atlas(m);
        }
        m->icon_stage_dst = (m->icon_atlas_tex && m->icon_stage[ri]) ? (uint8_t *)m->icon_stage[ri].contents : NULL;
        m->icon_stage_used = 0;
        m->icon_upload_n = 0;
        m->icon_stage_short = false;
        m->urgent_ready_promoted = false;
        m->glyph_stage_dst = m->glyph_stage[ri] ? (uint8_t *)m->glyph_stage[ri].contents : NULL;
        m->glyph_stage_used = 0;
        m->glyph_blit_n = 0;
        m->glyph_stage_short = false;
        m->glyph_budget_short = false;
        m->glyph_raster_n = 0u;
        m->glyph_raster_ns = 0uLL;
        bool can_wake = atomic_load_explicit(&m->has_icon_ready_cb, memory_order_acquire);
#ifdef UI_METAL_TEST
        m->glyph_budget_active = (!use_offscreen && !sync_transaction && !no_glyph_budget && can_wake) || m->test_glyph_budget_force;
#else
        m->glyph_budget_active = !use_offscreen && !sync_transaction && !no_glyph_budget && can_wake;
#endif
        flush_ready_icons(m);
        if (tracing) { uint64_t t = now_ns(m); t_tr_ic += trace_ns_diff(t, t_tr_p); t_tr_p = t; }

        QuadInst *qdst = slot->quads.items;
        TriInst *tdst = slot->tris.items;
        GlyphInst *icdst = slot->icons.items;
        ClipRect *cdst = slot->clips.items;
        if (fb_cn == 0u && clip_slots > 0u && cdst) memset(cdst, 0, sizeof(ClipRect));
        StrokeInst *sdst = slot->strokes.items;
        ImageInst *idst = slot->images.items;
        uint32_t qn = 0;
        if (sidebar) {
            // In headless offscreen PNG mode, emulate dark frosted NSVisualEffectView behind sidebar.
            QuadInst bg;
            memset(&bg, 0, sizeof(bg));
            bg.rect[0] = 0.0f; bg.rect[1] = 0.0f; bg.rect[2] = sidebar_w_pt; bg.rect[3] = (float)m->height_pt;
            bg.fill[0] = (_Float16)srgb_to_lin(24);
            bg.fill[1] = (_Float16)srgb_to_lin(24);
            bg.fill[2] = (_Float16)srgb_to_lin(26);
            bg.fill[3] = (_Float16)1.0f;
            qdst[qn++] = bg;
        }
        // Partition quads into band-ordered base window and modal overlay.
        uint32_t part_base_q = 0u, base_q_max_band = 0u, ov_q_count = 0u, ov_q_max_band = 0u;
        uint32_t base_q_mask[UI_BAND_MASK_WORDS];
        uint32_t ov_q_mask[UI_BAND_MASK_WORDS];
        uint32_t q_cap = (slot->quads.capacity > qn) ? (slot->quads.capacity - qn) : 0u;
        ui_partition_quads_banded(quads, quad_count, fb_cn, qdst ? qdst + qn : NULL, q_cap,
                                  &part_base_q, &base_q_max_band, base_q_mask,
                                  &ov_q_count, &ov_q_max_band, ov_q_mask);
        if (qn > 0u) ui_band_mask_set(base_q_mask, 0u);
        uint32_t base_q_end = qn + part_base_q;
        uint32_t ov_q_start = base_q_end;
        qn = ov_q_start + ov_q_count;

        // Overlay quads flagged QUAD_FROST frost what the base layer drew under them (border.w the opacity).
        FrostUniforms frost[MAX_FROSTED];
        uint32_t frost_quad[MAX_FROSTED];
        uint32_t frost_n = 0;
        for (uint32_t i = ov_q_start; i < ov_q_start + ov_q_count && frost_n < MAX_FROSTED; i++) {
            const QuadInst *q = &qdst[i];
            float fa = (float)q->border[3];
            if ((q->flags & QUAD_FROST) == 0u || q->kind == 1u || (q->kind == 0u && (float)q->fill[3] >= 0.996f) || !(fa > 0.004f) || !(q->rect[2] >= 1.0f) || !(q->rect[3] >= 1.0f)) continue;
            frost_quad[frost_n] = i;
            frost[frost_n++] = (FrostUniforms){
                .rect = { q->rect[0], q->rect[1], q->rect[2], q->rect[3] },
                .viewport_pt = { (float)m->width_pt, (float)m->height_pt },
                .radius = (float)q->radii[0],
                .alpha = fminf(fa, 1.0f),
                .scale = m->scale,
                .squircle = q->flags & 1u,
                .pad = { 0.0f, 0.0f },
            };
        }
        // The blur or a custom post-pass may read the drawable back, so ensure a shader may read it. A
        // hook set after this check waits for the next frame, whose drawable is readable.
        pthread_mutex_lock(&m->post_pass_mu);
        bool post_pass_on = m->post_pass_fn != NULL;
        pthread_mutex_unlock(&m->post_pass_mu);
        if (((frost_n > 0 && !m->overlay_layer) || post_pass_on) && !use_offscreen && m->layer.framebufferOnly) m->layer.framebufferOnly = NO;

        // The frame's own clips take slots 0..fb_cn, the ones StrokeInst/TriInst meta[0] name; the
        // clips shaped below for IconRuns and TextRuns follow them, so neither overwrites the other.
        if (fb_cn > 0u) memcpy(cdst, clips, (size_t)fb_cn * sizeof(ClipRect));

        // Partition images, triangles, and canvas strokes into band-ordered base and overlay
        // layers before shaping icons/runs so each layer's full band mask and max_band are known.
        uint32_t base_i_count = 0u, base_i_max_band = 0u, ov_i_count = 0u, ov_i_max_band = 0u;
        uint32_t base_i_mask[UI_BAND_MASK_WORDS];
        uint32_t ov_i_mask[UI_BAND_MASK_WORDS];
        ui_partition_images_banded(images, image_count, fb_cn, idst, slot->images.capacity,
                                   &base_i_count, &base_i_max_band, base_i_mask,
                                   &ov_i_count, &ov_i_max_band, ov_i_mask);

        uint32_t base_t_count = 0u, base_t_max_band = 0u, ov_t_count = 0u, ov_t_max_band = 0u;
        uint32_t base_t_mask[UI_BAND_MASK_WORDS];
        uint32_t ov_t_mask[UI_BAND_MASK_WORDS];
        ui_partition_tris_banded(tris, tri_count, fb_cn, tdst, slot->tris.capacity,
                                 &base_t_count, &base_t_max_band, base_t_mask,
                                 &ov_t_count, &ov_t_max_band, ov_t_mask);

        // paint_live emits base strokes before overlay strokes, each naming one of the frame's
        // clips; when all strokes sit in band 0, copy in one memcpy, otherwise partition by band.
        uint32_t base_s_count = 0u, base_s_max_band = 0u, ov_s_start = 0u, ov_s_count = 0u, ov_s_max_band = 0u;
        uint32_t base_s_mask[UI_BAND_MASK_WORDS] = { 0 };
        uint32_t ov_s_mask[UI_BAND_MASK_WORDS] = { 0 };
        if (sn > 0u) {
            bool unbanded = true;
            for (uint32_t i = 0u; i < sn; i++) {
                if ((strokes[i].meta[2] & UI_STROKE_BAND_MASK) != 0u) { unbanded = false; break; }
            }
            if (unbanded && strokes_direct(strokes, sn, stroke_count, slot->strokes.capacity, fb_cn, &base_s_count)) {
                memcpy(sdst, strokes, (size_t)sn * sizeof(StrokeInst));
                ov_s_start = base_s_count;
                ov_s_count = sn - base_s_count;
                if (base_s_count > 0u) ui_band_mask_set(base_s_mask, 0u);
                if (ov_s_count > 0u) ui_band_mask_set(ov_s_mask, 0u);
            } else {
                ui_partition_strokes_banded(strokes, sn, fb_cn, sdst, slot->strokes.capacity,
                                            &base_s_count, &base_s_max_band, base_s_mask,
                                            &ov_s_count, &ov_s_max_band, ov_s_mask);
                ov_s_start = base_s_count;
            }
        }

        // Pre-scan icons and text runs for band occupancy per layer so unbanded frames keep the
        // single-pass fast path without touching per-band range tables.
        uint32_t base_ic_mask[UI_BAND_MASK_WORDS] = { 0 };
        uint32_t ov_ic_mask[UI_BAND_MASK_WORDS] = { 0 };
        uint32_t base_ic_max_band = 0u, ov_ic_max_band = 0u;
#if !TARGET_OS_IOS
        bool has_icon_prewarm = false;
#endif
        if (icon_count > 0u && icons && text_bytes && m->icon_atlas_tex) {
            for (uint32_t i = 0u; i < icon_count; i++) {
                const IconRun *ir = &icons[i];
                uint8_t base_kind = ir->kind & (uint8_t)UI_ICON_KIND_MASK;
                if (base_kind == UI_ICON_PREWARM) {
#if !TARGET_OS_IOS
                    has_icon_prewarm = true;
#endif
                    continue;
                }
#if TARGET_OS_IOS
                if (base_kind == UI_ICON_FILE) continue;
#endif
                if (ir->byte_len == 0u || ir->rgba[3] == 0u) continue;
                uint32_t b = ui_icon_band(ir);
                if ((ir->kind & UI_ICON_OVERLAY) != 0u) {
                    ui_band_mask_set(ov_ic_mask, b);
                    if (b > ov_ic_max_band) ov_ic_max_band = b;
                } else {
                    ui_band_mask_set(base_ic_mask, b);
                    if (b > base_ic_max_band) base_ic_max_band = b;
                }
            }
        }

        uint32_t base_g_mask[UI_BAND_MASK_WORDS] = { 0 };
        uint32_t ov_g_mask[UI_BAND_MASK_WORDS] = { 0 };
        uint32_t base_g_max_band = 0u, ov_g_max_band = 0u;
        if (runs && run_count > 0u && text_bytes) {
            for (uint32_t i = 0u; i < run_count; i++) {
                const TextRun *tr = &runs[i];
                if (tr->size_milli == 0u || tr->byte_len == 0u || tr->rgba[3] == 0u) continue;
                uint32_t b = ui_run_band(tr);
                if ((tr->align & 0x80u) != 0u) {
                    ui_band_mask_set(ov_g_mask, b);
                    if (b > ov_g_max_band) ov_g_max_band = b;
                } else {
                    ui_band_mask_set(base_g_mask, b);
                    if (b > base_g_max_band) base_g_max_band = b;
                }
            }
        }

        uint32_t base_band_mask[UI_BAND_MASK_WORDS];
        uint32_t ov_band_mask[UI_BAND_MASK_WORDS];
        memcpy(base_band_mask, base_q_mask, sizeof(base_band_mask));
        ui_band_mask_or(base_band_mask, base_t_mask);
        ui_band_mask_or(base_band_mask, base_i_mask);
        ui_band_mask_or(base_band_mask, base_s_mask);
        ui_band_mask_or(base_band_mask, base_ic_mask);
        ui_band_mask_or(base_band_mask, base_g_mask);

        memcpy(ov_band_mask, ov_q_mask, sizeof(ov_band_mask));
        ui_band_mask_or(ov_band_mask, ov_t_mask);
        ui_band_mask_or(ov_band_mask, ov_i_mask);
        ui_band_mask_or(ov_band_mask, ov_s_mask);
        ui_band_mask_or(ov_band_mask, ov_ic_mask);
        ui_band_mask_or(ov_band_mask, ov_g_mask);

        uint32_t base_max_band = ui_max32(
            ui_max32(ui_max32(base_q_max_band, base_t_max_band), ui_max32(base_i_max_band, base_s_max_band)),
            ui_max32(base_ic_max_band, base_g_max_band)
        );
        uint32_t ov_max_band = ui_max32(
            ui_max32(ui_max32(ov_q_max_band, ov_t_max_band), ui_max32(ov_i_max_band, ov_s_max_band)),
            ui_max32(ov_ic_max_band, ov_g_max_band)
        );

        // Shape IconRuns + TextRuns into 32-byte GlyphInst instances: base layer first, overlay second.
        uint32_t ic_n = 0, gn = 0, cn = fb_cn;
        m->clip_dedup_gen++;
        if (m->clip_dedup_gen == 0u) {
            memset(m->clip_dedup, 0, sizeof(m->clip_dedup));
            m->clip_dedup_gen = 1u;
        }
        if (tracing) { uint64_t t = now_ns(m); t_tr_up += trace_ns_diff(t, t_tr_p); t_tr_p = t; }
        m->capturing_offscreen = offscreen_only;
        uint32_t icon_uv_size = m->icon_atlas_size;
        if (base_max_band == 0u) {
            if (icon_count > 0 && icons && m->icon_atlas_tex) {
                shape_icons_to_insts(m, icons, icon_count, text_bytes, text_len, false, -1, icdst, &ic_n, cdst, &cn, fb_cn, &icon_uv_size);
            }
        } else {
#if !TARGET_OS_IOS
            if (has_icon_prewarm) {
                shape_icons_prewarm(m, icons, icon_count, text_bytes, text_len, icdst, ic_n, &icon_uv_size);
            }
#endif
            for (uint32_t b = ui_band_mask_next(base_band_mask, 0u); b <= UI_MAX_DRAW_BAND; b = ui_band_mask_next(base_band_mask, b + 1u)) {
                uint32_t s = ic_n;
                if (ui_band_mask_has(base_ic_mask, b)) {
                    shape_icons_to_insts(m, icons, icon_count, text_bytes, text_len, false, (int32_t)b, icdst, &ic_n, cdst, &cn, fb_cn, &icon_uv_size);
                }
                slot->base_bands.icons.start[b] = s;
                slot->base_bands.icons.count[b] = ic_n - s;
            }
        }
        uint32_t base_ic_count = ic_n;
        uint32_t ov_ic_start = ic_n;
        if (ov_max_band == 0u) {
            if (icon_count > 0 && icons && m->icon_atlas_tex) {
                shape_icons_to_insts(m, icons, icon_count, text_bytes, text_len, true, -1, icdst, &ic_n, cdst, &cn, fb_cn, &icon_uv_size);
            }
        } else {
            for (uint32_t b = ui_band_mask_next(ov_band_mask, 0u); b <= UI_MAX_DRAW_BAND; b = ui_band_mask_next(ov_band_mask, b + 1u)) {
                uint32_t s = ic_n;
                if (ui_band_mask_has(ov_ic_mask, b)) {
                    shape_icons_to_insts(m, icons, icon_count, text_bytes, text_len, true, (int32_t)b, icdst, &ic_n, cdst, &cn, fb_cn, &icon_uv_size);
                }
                slot->ov_bands.icons.start[b] = s;
                slot->ov_bands.icons.count[b] = ic_n - s;
            }
        }
        m->capturing_offscreen = false;
        uint32_t ov_ic_count = ic_n - ov_ic_start;
        if (tracing) {
            uint64_t t = now_ns(m);
            t_tr_ic += trace_ns_diff(t, t_tr_p);
            tf.ph[TRACE_PH_ICON] = trace_ns_to_us(t_tr_ic);
            t_tr_p = t;
        }

        if (base_max_band == 0u) {
            if (runs && run_count && !shape_runs_to_glyphs(m, runs, run_count, text_bytes, text_len, false, -1,
                                                          &slot->glyphs, &gn, cdst, &cn, fb_cn)) {
                if (tracing) { tf.ph[TRACE_PH_UPLOAD] = trace_ns_to_us(t_tr_up); trace_finish_drop(m, use_offscreen, sync_transaction, t_tr0, t_tr_p, 0uLL, TRACE_PH_GLYPH, gn, &tf); }
                return drop_frame(m, atlas_reset);
            }
        } else {
            for (uint32_t b = ui_band_mask_next(base_band_mask, 0u); b <= UI_MAX_DRAW_BAND; b = ui_band_mask_next(base_band_mask, b + 1u)) {
                uint32_t s = gn;
                if (ui_band_mask_has(base_g_mask, b) &&
                    !shape_runs_to_glyphs(m, runs, run_count, text_bytes, text_len, false, (int32_t)b,
                                          &slot->glyphs, &gn, cdst, &cn, fb_cn)) {
                    if (tracing) { tf.ph[TRACE_PH_UPLOAD] = trace_ns_to_us(t_tr_up); trace_finish_drop(m, use_offscreen, sync_transaction, t_tr0, t_tr_p, 0uLL, TRACE_PH_GLYPH, gn, &tf); }
                    return drop_frame(m, atlas_reset);
                }
                slot->base_bands.glyphs.start[b] = s;
                slot->base_bands.glyphs.count[b] = gn - s;
            }
        }
        uint32_t base_g_count = gn;
        uint32_t ov_g_start = gn;
        if (ov_max_band == 0u) {
            if (runs && run_count && !shape_runs_to_glyphs(m, runs, run_count, text_bytes, text_len, true, -1,
                                                          &slot->glyphs, &gn, cdst, &cn, fb_cn)) {
                if (tracing) { tf.ph[TRACE_PH_UPLOAD] = trace_ns_to_us(t_tr_up); trace_finish_drop(m, use_offscreen, sync_transaction, t_tr0, t_tr_p, 0uLL, TRACE_PH_GLYPH, gn, &tf); }
                return drop_frame(m, atlas_reset);
            }
        } else {
            for (uint32_t b = ui_band_mask_next(ov_band_mask, 0u); b <= UI_MAX_DRAW_BAND; b = ui_band_mask_next(ov_band_mask, b + 1u)) {
                uint32_t s = gn;
                if (ui_band_mask_has(ov_g_mask, b) &&
                    !shape_runs_to_glyphs(m, runs, run_count, text_bytes, text_len, true, (int32_t)b,
                                          &slot->glyphs, &gn, cdst, &cn, fb_cn)) {
                    if (tracing) { tf.ph[TRACE_PH_UPLOAD] = trace_ns_to_us(t_tr_up); trace_finish_drop(m, use_offscreen, sync_transaction, t_tr0, t_tr_p, 0uLL, TRACE_PH_GLYPH, gn, &tf); }
                    return drop_frame(m, atlas_reset);
                }
                slot->ov_bands.glyphs.start[b] = s;
                slot->ov_bands.glyphs.count[b] = gn - s;
            }
        }
        uint32_t ov_g_count = gn - ov_g_start;
        m->glyph_budget_active = false;
#ifdef UI_METAL_TEST
        m->last_clip_count = cn;
#endif
        if (tracing) {
            uint64_t t = now_ns(m);
            tf.ph[TRACE_PH_GLYPH] = trace_ns_to_us(trace_ns_diff(t, t_tr_p));
            t_tr_p = t;
        }

        // Measure pure Metal encode + submit latency (matches ui target <= 50 us).
        uint64_t t_sub0 = now_ns(m);
        if (tracing) {
            t_tr_up += trace_ns_diff(t_sub0, t_tr_p);
            tf.ph[TRACE_PH_UPLOAD] = trace_ns_to_us(t_tr_up);
        }
        id<CAMetalDrawable> drawable = nil;
        id<CAMetalDrawable> ov_drawable = nil;
        id<MTLTexture> target_tex = nil;
        id<MTLTexture> overlay_tex = nil;
        bool skip_overlay_on_base = false;
        bool has_overlay = (ov_q_count | ov_t_count | ov_ic_count | ov_g_count | ov_s_count | ov_i_count) != 0u;
        if (use_offscreen) {
            if (!ensure_offscreen_texture(m)) {
                if (tracing) trace_finish_drop(m, use_offscreen, sync_transaction, t_tr0, t_sub0, 0uLL, TRACE_PH_DRAWABLE, gn, &tf);
                return drop_frame(m, atlas_reset);
            }
            target_tex = m->offscreen_tex;
        } else {
            m->layer.presentsWithTransaction = sync_transaction ? YES : NO;
            drawable = [m->layer nextDrawable];
            if (!drawable) {
                if (tracing) trace_finish_drop(m, use_offscreen, sync_transaction, t_tr0, t_sub0, 0uLL, TRACE_PH_DRAWABLE, gn, &tf);
                return drop_frame(m, atlas_reset);
            }
            target_tex = drawable.texture;
            if (m->overlay_layer) {
                // Acquire an overlay drawable only when visible overlay primitives exist or once
                // to clear previously drawn content so stale pixels never freeze if clipped away.
                // Never fall back to the base layer underneath sibling NSViews when nextDrawable returns nil.
                if (has_overlay || m->overlay_dirty) {
                    m->overlay_layer.presentsWithTransaction = sync_transaction ? YES : NO;
                    uint64_t t_ov0 = tracing ? now_ns(m) : 0uLL;
                    ov_drawable = [m->overlay_layer nextDrawable];
                    if (tracing) tf.ph[TRACE_PH_OV_DRAWABLE] = trace_ns_to_us(trace_ns_diff(now_ns(m), t_ov0));
                    if (ov_drawable) {
                        m->overlay_allocated = true;
                        overlay_tex = ov_drawable.texture;
                    } else {
                        skip_overlay_on_base = true;
                    }
                } else {
                    skip_overlay_on_base = true;
                }
            }
        }
        if (tracing) {
            t_tr_dr = now_ns(m);
            tf.ph[TRACE_PH_DRAWABLE] = trace_ns_to_us(trace_ns_diff(t_tr_dr, t_sub0));
        }

        FrameUniforms u = { { (float)m->width_pt, (float)m->height_pt }, m->scale, m->frame_ix++ };

        id<MTLCommandBuffer> cb = [m->queue commandBuffer];
        if (!cb) {
            // Nothing will run this frame, so no completion handler will ever fire: return the
            // permit here or the fourth frame waits forever on a semaphore nothing signals.
            if (tracing) trace_finish_drop(m, use_offscreen, sync_transaction, t_tr0, t_tr_dr, 0uLL, TRACE_PH_ENCODE, gn, &tf);
            return drop_frame(m, atlas_reset);
        }
        bool atlas_cleared = false;
        if (m->atlas_needs_clear && m->atlas_tex) {
            MTLRenderPassDescriptor *cpd = [MTLRenderPassDescriptor renderPassDescriptor];
            cpd.colorAttachments[0].texture = m->atlas_tex;
            cpd.colorAttachments[0].loadAction = MTLLoadActionClear;
            cpd.colorAttachments[0].storeAction = MTLStoreActionStore;
            cpd.colorAttachments[0].clearColor = MTLClearColorMake(0.0, 0.0, 0.0, 0.0);
            id<MTLRenderCommandEncoder> cenc = [cb renderCommandEncoderWithDescriptor:cpd];
            if (!cenc) {
                if (tracing) trace_finish_drop(m, use_offscreen, sync_transaction, t_tr0, t_tr_dr, 0uLL, TRACE_PH_ENCODE, gn, &tf);
                return drop_frame(m, atlas_reset);
            }
            [cenc endEncoding];
            atlas_cleared = true;
        }
        if (m->icon_atlas_prev || m->icon_upload_n > 0 || m->glyph_blit_n > 0) {
            id<MTLBlitCommandEncoder> blit = [cb blitCommandEncoder];
            if (!blit) {
                if (tracing) trace_finish_drop(m, use_offscreen, sync_transaction, t_tr0, t_tr_dr, 0uLL, TRACE_PH_ENCODE, gn, &tf);
                return drop_frame(m, atlas_reset);
            }
            if (m->icon_atlas_prev && m->icon_atlas_tex) {
                NSUInteger ps = m->icon_atlas_prev.width;
                [blit copyFromTexture:m->icon_atlas_prev sourceSlice:0 sourceLevel:0
                         sourceOrigin:MTLOriginMake(0, 0, 0) sourceSize:MTLSizeMake(ps, ps, 1)
                            toTexture:m->icon_atlas_tex destinationSlice:0 destinationLevel:0
                    destinationOrigin:MTLOriginMake(0, 0, 0)];
            }
            if (m->icon_atlas_tex && m->icon_stage[ri]) {
                for (uint32_t i = 0; i < m->icon_upload_n; i++) {
                    NSUInteger w = m->icon_uploads[i].w, h = m->icon_uploads[i].h;
                    [blit copyFromBuffer:m->icon_stage[ri] sourceOffset:m->icon_uploads[i].off sourceBytesPerRow:w * 4u
                         sourceBytesPerImage:w * h * 4u sourceSize:MTLSizeMake(w, h, 1) toTexture:m->icon_atlas_tex
                            destinationSlice:0 destinationLevel:0
                           destinationOrigin:MTLOriginMake(m->icon_uploads[i].x, m->icon_uploads[i].y, 0)];
                }
            }
            for (uint32_t i = 0; i < m->glyph_blit_n; i++) {
                NSUInteger w = m->glyph_blits[i].w, h = m->glyph_blits[i].h;
                [blit copyFromBuffer:m->glyph_stage[ri] sourceOffset:m->glyph_blits[i].off sourceBytesPerRow:w
                     sourceBytesPerImage:w * h sourceSize:MTLSizeMake(w, h, 1) toTexture:m->atlas_tex
                        destinationSlice:0 destinationLevel:0
                       destinationOrigin:MTLOriginMake(m->glyph_blits[i].x, m->glyph_blits[i].y, 0)];
            }
            [blit endEncoding];
        }
        m->icon_stage_dst = NULL;
        m->glyph_stage_dst = NULL;
        UiLastFrame lf = {
            .valid = true,
            .ri = ri,
            .base_q_end = base_q_end,
            .ov_q_start = ov_q_start,
            .ov_q_count = ov_q_count,
            .base_t_count = base_t_count,
            .ov_t_count = ov_t_count,
            .base_i_count = base_i_count,
            .ov_i_count = ov_i_count,
            .base_max_band = base_max_band,
            .ov_max_band = ov_max_band,
            .base_s_count = base_s_count,
            .ov_s_start = ov_s_start,
            .ov_s_count = ov_s_count,
            .base_ic_count = base_ic_count,
            .ov_ic_start = ov_ic_start,
            .ov_ic_count = ov_ic_count,
            .base_g_count = base_g_count,
            .ov_g_start = ov_g_start,
            .ov_g_count = ov_g_count,
            .frost_n = frost_n,
            .uniforms = u,
        };
        if (base_max_band > 0u) memcpy(lf.base_band_mask, base_band_mask, sizeof(lf.base_band_mask));
        if (ov_max_band > 0u) memcpy(lf.ov_band_mask, ov_band_mask, sizeof(lf.ov_band_mask));
        if (frost_n > 0) {
            memcpy(lf.frost, frost, (size_t)frost_n * sizeof(FrostUniforms));
            memcpy(lf.frost_quad, frost_quad, (size_t)frost_n * sizeof(uint32_t));
        }
        m->encode_ri = ri;
        m->encode_pending = true;
        if (!encode_frame_passes(m, cb, target_tex, overlay_tex, skip_overlay_on_base, &lf, post_pass_on)) {
            m->encode_pending = false;
            if (tracing) trace_finish_drop(m, use_offscreen, sync_transaction, t_tr0, t_tr_dr, 0uLL, TRACE_PH_ENCODE, gn, &tf);
            return drop_frame(m, atlas_reset);
        }
        // Holding an inflight permit guarantees one unused group. Don't
        // assume callbacks arrive in ring order, even on a single queue.
        dispatch_group_t gpu_done = nil;
        for (uint32_t i = 0; i < RING_COUNT; i++) {
            if (dispatch_group_wait(m->gpu_done[i], DISPATCH_TIME_NOW) != 0) continue;
            gpu_done = m->gpu_done[i];
            m->gpu_ticket[i] = ++m->gpu_serial;
            dispatch_group_enter(gpu_done);
            break;
        }
        if (!gpu_done) {
            m->encode_pending = false;
            if (tracing) trace_finish_drop(m, use_offscreen, sync_transaction, t_tr0, t_tr_dr, 0uLL, TRACE_PH_ENCODE, gn, &tf);
            return drop_frame(m, atlas_reset);
        }
        // This command buffer commits below, and its icon + glyph blits (and any atlas copy) with it.
        // Purge unused staging buffers only when slot ri's own prior command buffer has completed.
        bool slot_idle = slot_is_gpu_idle(m, ri);
        if (m->icon_upload_n > 0u) {
            m->icon_idle_frames = 0u;
        } else if (m->icon_idle_frames < IDLE_RELEASE_FRAMES) {
            m->icon_idle_frames++;
        } else {
            release_idle_buffer(&m->icon_stage[ri], slot_idle);
        }
        if (m->glyph_blit_n > 0u) {
            m->glyph_idle_frames = 0u;
        } else if (m->glyph_idle_frames < IDLE_RELEASE_FRAMES) {
            m->glyph_idle_frames++;
        } else {
            release_idle_buffer(&m->glyph_stage[ri], slot_idle);
        }
        if (frost_n > 0u && !overlay_tex && !skip_overlay_on_base && !target_tex.framebufferOnly) {
            m->blur_idle_frames = 0u;
        } else if (m->blur_tex_a || m->blur_tex_b) {
            if (m->blur_idle_frames < IDLE_RELEASE_FRAMES) {
                m->blur_idle_frames++;
            } else {
                m->blur_tex_a = nil;
                m->blur_tex_b = nil;
                m->blur_w = 0u;
                m->blur_h = 0u;
            }
        }
        uint32_t cb_flags = 0u;
        if (m->icon_atlas_prev) cb_flags |= UI_ASYNC_FAIL_ICON_GROW;
        if (ov_drawable && !has_overlay && m->overlay_dirty) cb_flags |= UI_ASYNC_FAIL_OVERLAY_CLEAR;
        if (atlas_cleared) {
            cb_flags |= UI_ASYNC_FAIL_ATLAS_CLEAR;
            m->atlas_needs_clear = false;
        }
        m->icon_atlas_prev = nil;
        m->icon_upload_n = 0;
        m->glyph_blit_n = 0;
        m->last_frame = lf;

        // The permit this frame took comes back exactly when the GPU finishes the command buffer.
        // The block holds only signals and async_state, never m: a destroy racing the GPU may free
        // m before this handler runs. No early returns occur between enter and [cb commit].
        dispatch_semaphore_t sem = m->inflight;
        dispatch_semaphore_t done_sem = use_offscreen ? dispatch_semaphore_create(0) : nil;
        dispatch_group_t slot_done = m->slot_done[ri];
        UiMetalAsyncState *astate = m->async_state;
        dispatch_group_enter(slot_done);
        m->encode_pending = false;
        [cb addCompletedHandler:^(id<MTLCommandBuffer> _Nonnull done) {
            if (done.status != MTLCommandBufferStatusCompleted) {
                if (cb_flags != 0u && astate) {
                    atomic_fetch_or_explicit(&astate->fail_bits, cb_flags, memory_order_release);
                }
                NSError *cerr = done.error;
                fprintf(stderr, "ui metal: command buffer failed (status=%lu): %s\n",
                        (unsigned long)done.status, cerr ? cerr.localizedDescription.UTF8String : "unknown");
            }
            dispatch_group_leave(slot_done);
            dispatch_group_leave(gpu_done);
            if (done_sem) dispatch_semaphore_signal(done_sem);
            dispatch_semaphore_signal(sem);
        }];

        if (!use_offscreen) {
            release_windowed_offscreen(m, false);
            if (sync_transaction) {
                [cb commit];
                uint64_t t_sc0 = tracing ? now_ns(m) : 0uLL;
                [cb waitUntilScheduled];
                if (tracing) tf.ph[TRACE_PH_SCHED] = trace_ns_to_us(trace_ns_diff(now_ns(m), t_sc0));
                [drawable present];
                if (ov_drawable) [ov_drawable present];
            } else {
                [cb presentDrawable:drawable];
                if (ov_drawable) [cb presentDrawable:ov_drawable];
                [cb commit];
            }
        } else {
            [cb commit];
        }
        if (ov_drawable) m->overlay_dirty = has_overlay;
        m->ring_ix = (ri + 1) % RING_COUNT;
        uint64_t t_sub1 = now_ns(m);
        if (tracing) tf.ph[TRACE_PH_ENCODE] = trace_ns_to_us(trace_ns_diff(t_sub1, t_tr_dr));
        if (use_offscreen) {
            bool completed = false;
            if (done_sem) {
                if (dispatch_semaphore_wait(done_sem, dispatch_time(DISPATCH_TIME_NOW, (int64_t)FRAME_WAIT_NS)) == 0) {
                    completed = cb.status == MTLCommandBufferStatusCompleted;
                } else {
                    fprintf(stderr, "ui metal: offscreen frame timed out waiting for GPU\n");
                }
            } else {
                [cb waitUntilCompleted];
                completed = cb.status == MTLCommandBufferStatusCompleted;
            }
            atomic_store(&m->offscreen_fresh, completed);
            if (tracing) {
                uint64_t te = now_ns(m);
                tf.ph[TRACE_PH_OFFSCREEN] = trace_ns_to_us(trace_ns_diff(te, t_sub1));
                tf.ph[TRACE_PH_PRESENT] = trace_ns_to_us(trace_ns_diff(te, t_tr0));
                tf.emitted_glyphs = gn;
                trace_record_frame(m, true, !completed, sync_transaction, &tf);
            }
            // The completion handler still owns the in-flight permit. A caller
            // timing a headless frame must not count a timeout as a receipt.
            if (!completed) {
                m->dropped_frames++;
                if (atlas_reset) wake_for_icon_atlas_reset(m);
                return 0;
            }
            if (atlas_reset) wake_for_icon_atlas_reset(m);
        } else if (m->icon_mu_init) {
            m->drop_retry_shift = 0u;
            uint64_t rem_ns = m->atlas_overflowed ? atlas_reset_remaining_ns(m) : 0uLL;
            bool wake_now = m->icon_stage_short || m->urgent_ready_promoted || m->glyph_stage_short ||
                            m->glyph_budget_short || (m->atlas_overflowed && rem_ns == 0uLL);
            m->immediate_wake_needed = wake_now;
            // Only a committed frame proves the atlas reset survived: cancel any armed retry
            // wake unless a future overflow cooldown will need it.
            if (!(m->atlas_overflowed && rem_ns > 0uLL)) atlas_wake_cancel(m);
            if (wake_now) {
                // Icons or glyphs skipped this frame, or an atlas reset is cooldown-ready: make sure an idle window comes soon.
                pthread_mutex_lock(&m->icon_mu);
                void (*wake)(void *) = m->icon_ready_cb;
                void *wake_ctx = m->icon_ready_ctx;
                pthread_mutex_unlock(&m->icon_mu);
                if (wake) wake(wake_ctx);
            }
            if (m->atlas_overflowed && rem_ns > 0uLL) {
                (void)atlas_wake_schedule(m, rem_ns);
            }
        }
#ifdef UI_METAL_TEST
        m->last_emitted_glyphs = gn;
#endif
        if (tracing && !use_offscreen) {
            tf.ph[TRACE_PH_PRESENT] = trace_ns_to_us(trace_ns_diff(t_sub1, t_tr0));
            tf.emitted_glyphs = gn;
            trace_record_frame(m, false, false, sync_transaction, &tf);
        }
        return (t_sub1 - t_sub0) / 1000uLL;
    }
}

uint64_t ui_metal_dropped_frames(UiMetal *m) { return m ? m->dropped_frames : 0; }
uint64_t ui_metal_dropped_quads(UiMetal *m) { return m ? m->dropped_quads : 0; }

// Flat fills and text compress faster and smaller without PNG row prediction.
// Let ImageIO choose its usual filters for images and shaded surfaces.
static bool flat_ui_frame(const UiMetal *m) {
    const UiLastFrame *f = &m->last_frame;
    if (!f->valid || f->base_i_count || f->ov_i_count || f->base_ic_count || f->ov_ic_count || f->frost_n) return false;
    const QuadInst *quads = m->slots[f->ri].quads.items;
    for (uint32_t i = 0; i < f->base_q_end + f->ov_q_count; i++) {
        if (quads[i].kind != 0 || quads[i].shadow[3] > 0) return false;
    }
    return true;
}

bool ui_metal_save_png(UiMetal *m, const char *path) {
    if (!m || !m->offscreen_tex || !path) return false;
    @autoreleasepool {
        NSUInteger w = m->offscreen_tex.width;
        NSUInteger h = m->offscreen_tex.height;
        if (w == 0 || h == 0 || (size_t)w > SIZE_MAX / 4u) return false;
        size_t bpr = (size_t)w * 4u;
        if ((size_t)h > SIZE_MAX / bpr) return false;
        size_t total = bpr * (size_t)h;
        uint8_t *px = malloc(total);
        if (!px) return false;
        [m->offscreen_tex getBytes:px bytesPerRow:bpr fromRegion:MTLRegionMake2D(0, 0, w, h) mipmapLevel:0];

        // Termy: the target holds encoded colour, premultiplied. PNG wants it straight.
        for (size_t i = 0; i < total; i += 4u) {
            uint8_t bl = px[i + 0u];
            uint8_t gr = px[i + 1u];
            uint8_t r  = px[i + 2u];
            uint8_t al = px[i + 3u];
            if (al == 0u) {
                px[i + 0u] = 0u; px[i + 1u] = 0u; px[i + 2u] = 0u; px[i + 3u] = 0u;
            } else if (al == 255u) {
                px[i + 0u] = r; px[i + 1u] = gr; px[i + 2u] = bl; px[i + 3u] = 255u;
            } else {
                px[i + 0u] = straight_u8(r, al);
                px[i + 1u] = straight_u8(gr, al);
                px[i + 2u] = straight_u8(bl, al);
                px[i + 3u] = al;
            }
        }

        CGColorSpaceRef cs = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        CGDataProviderRef prov = CGDataProviderCreateWithData(NULL, px, total, NULL);
        CGImageRef img = (cs && prov) ? CGImageCreate(
            w, h, 8, 32, bpr, cs,
            (CGBitmapInfo)(kCGBitmapByteOrder32Big | kCGImageAlphaLast),
            prov, NULL, false, kCGRenderingIntentDefault
        ) : NULL;
        CFStringRef png_uti = CFSTR("public.png");
        if (@available(macOS 11.0, *)) {
            png_uti = (__bridge CFStringRef)UTTypePNG.identifier;
        }
        CFURLRef url = CFURLCreateFromFileSystemRepresentation(NULL, (const UInt8 *)path, (CFIndex)strlen(path), false);
        CGImageDestinationRef dst = url ? CGImageDestinationCreateWithURL(url, png_uti, 1, NULL) : NULL;
        bool ok = false;
        if (dst && img) {
            NSDictionary *props = flat_ui_frame(m) ? @{
                (__bridge NSString *)kCGImagePropertyPNGDictionary: @{
                    (__bridge NSString *)kCGImagePropertyPNGCompressionFilter: @(IMAGEIO_PNG_FILTER_NONE)
                }
            } : nil;
            CGImageDestinationAddImage(dst, img, (__bridge CFDictionaryRef)props);
            ok = CGImageDestinationFinalize(dst);
        }
        if (dst) CFRelease(dst);
        if (url) CFRelease(url);
        if (img) CGImageRelease(img);
        if (prov) CGDataProviderRelease(prov);
        if (cs) CGColorSpaceRelease(cs);
        free(px);
        release_windowed_offscreen(m, atomic_load(&m->offscreen_fresh));
        return ok;
    }
}

static bool ensure_offscreen_rendered(UiMetal *m) {
    if (!m) return false;
    uint32_t async_fail = consume_async_failures(m);
    if (atomic_load(&m->offscreen_fresh)) return m->offscreen_tex != nil;
    bool want_reset = (async_fail & UI_ASYNC_FAIL_ICON_GROW) != 0u &&
                      atomic_load_explicit(&m->icon_atlas_full, memory_order_acquire);
    if ((!m->last_frame.valid && !want_reset) || !m->queue || !m->inflight) return false;
    dispatch_time_t idle_by = dispatch_time(DISPATCH_TIME_NOW, (int64_t)metal_frame_wait_ns(m));
    uint32_t held = 0;
    while (held < RING_COUNT && dispatch_semaphore_wait(m->inflight, idle_by) == 0) held++;
    if (held < RING_COUNT) {
        for (uint32_t i = 0; i < held; i++) dispatch_semaphore_signal(m->inflight);
        recover_icon_grow_drain_timeout(m, async_fail, true);
        fprintf(stderr, "ui metal: offscreen replay timed out waiting for GPU idle\n");
        return false;
    }
    async_fail |= consume_async_failures(m);
    bool atlas_reset = false;
    if ((async_fail & UI_ASYNC_FAIL_ICON_GROW) != 0u &&
        atomic_exchange_explicit(&m->icon_atlas_full, false, memory_order_acq_rel)) {
        reset_icon_atlas_idle(m);
        atlas_reset = true;
    }
    bool handed_permit_to_cb = false;
    @autoreleasepool {
        if (m->last_frame.valid && ensure_offscreen_texture(m)) {
            id<MTLCommandBuffer> cb = [m->queue commandBuffer];
            pthread_mutex_lock(&m->post_pass_mu);
            bool post_on = m->post_pass_fn != NULL;
            pthread_mutex_unlock(&m->post_pass_mu);
            m->encode_ri = RING_COUNT;
            m->replay_pending = true;
            if (cb && encode_frame_passes(m, cb, m->offscreen_tex, nil, false, &m->last_frame, post_on)) {
                // Hand one permit to cb's completion handler so if it times out, the ring slot stays
                // accounted for until the GPU finishes; ui_metal_render_frame already advanced ring_ix.
                dispatch_semaphore_t sem = m->inflight;
                dispatch_semaphore_t done_sem = dispatch_semaphore_create(0);
                handed_permit_to_cb = true;
                [cb addCompletedHandler:^(id<MTLCommandBuffer> _Nonnull done) {
                    if (done.status != MTLCommandBufferStatusCompleted) {
                        NSError *cerr = done.error;
                        fprintf(stderr, "ui metal: offscreen replay failed (status=%lu): %s\n",
                                (unsigned long)done.status, cerr ? cerr.localizedDescription.UTF8String : "unknown");
                    }
                    if (done_sem) dispatch_semaphore_signal(done_sem);
                    dispatch_semaphore_signal(sem);
                }];
                [cb commit];
                bool completed = false;
                if (done_sem) {
                    if (dispatch_semaphore_wait(done_sem, dispatch_time(DISPATCH_TIME_NOW, (int64_t)FRAME_WAIT_NS)) == 0) {
                        completed = cb.status == MTLCommandBufferStatusCompleted;
                    } else {
                        fprintf(stderr, "ui metal: offscreen replay command buffer timed out\n");
                    }
                } else {
                    [cb waitUntilCompleted];
                    completed = cb.status == MTLCommandBufferStatusCompleted;
                }
                if (!completed) clear_image_ring(m);
                atomic_store(&m->offscreen_fresh, completed);
            }
            m->replay_pending = false;
        }
    }
    uint32_t ret = handed_permit_to_cb ? (RING_COUNT - 1u) : RING_COUNT;
    for (uint32_t i = 0; i < ret; i++) dispatch_semaphore_signal(m->inflight);
    bool fresh = atomic_load(&m->offscreen_fresh) && m->offscreen_tex != nil;
    if (!fresh) release_windowed_offscreen(m, false);
    if (!m->headless && atlas_reset) wake_for_icon_atlas_reset(m);
    return fresh;
}

bool ui_metal_screenshot(UiMetal *m, const char *path) {
    if (!m || !path || !path[0]) return false;
    if (!ensure_offscreen_rendered(m)) {
        release_windowed_offscreen(m, false);
        return false;
    }
    bool ok = ui_metal_save_png(m, path);
    release_windowed_offscreen(m, true);
    return ok;
}

uint64_t ui_metal_read_pixels(UiMetal *m, uint8_t *dst, uint64_t dst_cap) {
    if (!m) return 0uLL;
    uint32_t def_w, def_h;
    offscreen_target_dims(m, &def_w, &def_h);
    if (dst_cap == 0uLL) {
        uint32_t pw = m->offscreen_tex ? (uint32_t)m->offscreen_tex.width : def_w;
        uint32_t ph = m->offscreen_tex ? (uint32_t)m->offscreen_tex.height : def_h;
        return ((uint64_t)pw << 32) | (uint64_t)ph;
    }
    uint32_t exp_w = (m->offscreen_tex && atomic_load(&m->offscreen_fresh)) ? (uint32_t)m->offscreen_tex.width : def_w;
    uint32_t exp_h = (m->offscreen_tex && atomic_load(&m->offscreen_fresh)) ? (uint32_t)m->offscreen_tex.height : def_h;
    uint64_t exp_bpr = (uint64_t)exp_w * 4uLL;
    if (!dst || exp_w == 0u || exp_h == 0u || (uint64_t)exp_h > UINT64_MAX / exp_bpr) return 0uLL;
    uint64_t exp_total = exp_bpr * (uint64_t)exp_h;
    if (dst_cap < exp_total || exp_total > (uint64_t)SIZE_MAX) return 0uLL;
    if (!ensure_offscreen_rendered(m)) return 0uLL;
    NSUInteger w = m->offscreen_tex.width;
    NSUInteger h = m->offscreen_tex.height;
    if (w == 0 || h == 0 || (uint64_t)w > UINT64_MAX / 4uLL) return 0uLL;
    uint64_t bpr = (uint64_t)w * 4uLL;
    if ((uint64_t)h > UINT64_MAX / bpr) return 0uLL;
    uint64_t total = bpr * (uint64_t)h;
    if (dst_cap < total || total > (uint64_t)SIZE_MAX) {
        release_windowed_offscreen(m, true);
        return 0uLL;
    }
    [m->offscreen_tex getBytes:dst bytesPerRow:(NSUInteger)bpr fromRegion:MTLRegionMake2D(0, 0, w, h) mipmapLevel:0];
    release_windowed_offscreen(m, true);
    return total;
}

void ui_metal_destroy(UiMetal *m) {
    if (!m) return;
    ui_metal_set_post_pass(m, NULL, NULL);
    atomic_store_explicit(&m->icon_shutdown, true, memory_order_release);
    atomic_store(&m->shader_shutdown, true);
    if (m->pso_mu_init) {
        pthread_mutex_lock(&m->pso_mu);
        m->shader_ready_cb = NULL;
        m->shader_ready_ctx = NULL;
        dispatch_queue_t rq = m->shader_reload_q;
        m->shader_reload_q = nil;
        pthread_mutex_unlock(&m->pso_mu);
        if (rq) dispatch_sync(rq, ^{});
    }
    dispatch_source_t wt = nil;
    dispatch_group_t wg = nil;
    dispatch_queue_t wq = nil;
    if (m->icon_mu_init) {
        pthread_mutex_lock(&m->icon_mu);
        m->icon_ready_cb = NULL;
        m->icon_ready_ctx = NULL;
        atomic_store_explicit(&m->has_icon_ready_cb, false, memory_order_release);
        wt = atlas_wake_take_locked(m);
        wg = m->atlas_wake_grp;
        m->atlas_wake_grp = nil;
        wq = m->atlas_wake_q;
        m->atlas_wake_q = nil;
        pthread_mutex_unlock(&m->icon_mu);
    }
    if (wt) dispatch_source_cancel(wt);
    if (wg) dispatch_group_wait(wg, DISPATCH_TIME_FOREVER);
    if (wq) dispatch_sync(wq, ^{});
    if (m->icon_urgent_q) { dispatch_sync(m->icon_urgent_q, ^{}); m->icon_urgent_q = nil; }
    if (m->icon_prewarm_q) { dispatch_sync(m->icon_prewarm_q, ^{}); m->icon_prewarm_q = nil; }
    // Drain in-flight GPU work up to FRAME_WAIT_NS, returning only the permits we actually acquired.
    // Completion blocks retain only the semaphore (never m), so if a stalled GPU leaves permits out,
    // libdispatch keeps the semaphore alive until those late blocks signal it back to RING_COUNT.
    if (m->inflight) {
        dispatch_time_t drain_by = dispatch_time(DISPATCH_TIME_NOW, (int64_t)FRAME_WAIT_NS);
        uint32_t held = 0;
        for (uint32_t i = 0; i < RING_COUNT; i++) dispatch_semaphore_wait(m->inflight, drain_by) == 0 ? (void)(held++) : (void)(i = RING_COUNT);
        for (uint32_t i = 0; i < held; i++) dispatch_semaphore_signal(m->inflight);
        if (held < RING_COUNT) {
            fprintf(stderr, "ui metal: destroy timed out with %u GPU frame(s) still in flight\n", RING_COUNT - held);
        }
    }
    if (__builtin_expect(m->trace.enabled, 0)) {
        trace_flush_bucket(m, 0u, false);
        trace_flush_bucket(m, 1u, false);
        trace_flush_bucket(m, m->headless ? 1u : 0u, true);
    }
    // Every permit is back, so no frame is on the GPU and no completion handler can take the
    // post-pass lock: only now is destroying it safe.
    pthread_mutex_destroy(&m->post_pass_mu);
    if (m->pso_mu_init) {
        pthread_mutex_destroy(&m->pso_mu);
        m->pso_mu_init = false;
    }
    if (m->icon_mu_init) {
        pthread_mutex_lock(&m->icon_mu);
        for (uint32_t i = 0; i < m->ready_count; i++) {
            free(m->ready_icons[i].rgba);
            m->ready_icons[i].rgba = NULL;
        }
        m->ready_count = 0;
        m->inflight_icon_count = 0;
        pthread_mutex_unlock(&m->icon_mu);
        pthread_mutex_destroy(&m->icon_mu);
        m->icon_mu_init = false;
    }
    clear_font_ids(m);
    free(m->cp_glyphs);
    m->cp_glyphs = NULL;
    for (uint32_t i = 0; i < m->font_count; i++) {
        if (m->fonts[i].font) CFRelease(m->fonts[i].font);
    }
    for (uint32_t i = 0; i < FACE_SLOTS; i++) {
        if (m->faces[i].desc) CFRelease(m->faces[i].desc);
        m->faces[i].desc = NULL;
        if (m->faces[i].features) CFRelease(m->faces[i].features);
        m->faces[i].features = NULL;
    }
    for (uint32_t i = 0; i < MAX_IMAGES; i++) m->images[i] = nil;
    clear_image_ring(m);
    // Drop every pointer before the bytes go away, so a late handler or a double destroy can
    // never dereference this struct's fields through a second, stale owner.
    m->device = nil;
    m->queue = nil;
    for (uint32_t i = 0; i < RING_COUNT; i++) {
        m->gpu_done[i] = nil;
        m->slot_done[i] = nil;
    }
    m->async_state = nil;
    m->pipelines = (UiMetalPipelines){0};
    for (uint32_t i = 0; i < UI_MAX_MATERIALS; i++) m->materials.state[i] = nil;
    m->materials.any = false;
    m->blur_tex_a = nil;
    m->blur_tex_b = nil;
    for (uint32_t i = 0; i < UI_MAX_EXTERNAL; i++) m->externals[i] = nil;
    m->overlay_layer = nil;
    m->overlay_dirty = false;
    m->overlay_allocated = false;
    m->layer = nil;
    m->offscreen_tex = nil;
    m->atlas_tex = nil;
    for (uint32_t i = 0; i < LARGE_GLYPH_CAP; i++) m->large_glyph_tex[i] = nil;
    m->glyph_fallback_tex = nil;
    free(m->glyph_blits);
    m->glyph_blits = NULL;
    txb_frame_cache_clear(m);
    if (m->txb_raster_ctx) {
        CGContextRelease(m->txb_raster_ctx);
        m->txb_raster_ctx = NULL;
    }
    free(m->txb_raster_buf);
    m->txb_raster_buf = NULL;
    free(m->txb_raster_px);
    m->txb_raster_px = NULL;
    if (m->txb_srgb_space) {
        CGColorSpaceRelease(m->txb_srgb_space);
        m->txb_srgb_space = NULL;
    }
    m->icon_atlas_tex = nil;
    m->icon_atlas_prev = nil;
    m->icon_atlas_size = 0u;
    m->inflight = nil;
    for (uint32_t i = 0; i < RING_COUNT; i++) {
        m->slots[i] = (InstanceSlot){0};
        m->icon_stage[i] = nil;
        m->glyph_stage[i] = nil;
    }
    free(m);
}
