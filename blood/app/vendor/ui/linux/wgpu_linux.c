// Owned wgpu-native (Vulkan) renderer for ui on Linux (pkg/ui/linux/wgpu_linux.c): 80-byte
// QuadInst, 64-byte ImageInst, 64-byte StrokeInst and 32-byte GlyphInst as instanced draws through
// shaders.wgsl.inc, in unified banded layer order (base then overlay; within each ascending draw
// band: quads, tris, images, strokes, glyphs), into a Vulkan swapchain or,
// offscreen target it can write out as a PNG. Built against wgpu-native v29 (webgpu.h + wgpu.h).
#define _POSIX_C_SOURCE 200809L
#include "ui_linux.h"
#include "../ui_ime.h"

// Direct single-pass HarfBuzz/FreeType/Fontconfig measurement whenever those headers are in the
// include path (every real desktop Linux build). When -DUI_LINUX_HAS_TEXT=1 is forced without
// those headers (e.g. headerless ui_text_shape mock unit tests), the fallback path below is used.
#if UI_LINUX_HAS_TEXT && defined(__has_include)
#  if __has_include(<fontconfig/fontconfig.h>) && __has_include(<ft2build.h>) && \
      __has_include(<hb.h>) && __has_include(<hb-ft.h>)
#    define UI_LINUX_MEASURE_DIRECT_HB 1
#  endif
#endif
#ifndef UI_LINUX_MEASURE_DIRECT_HB
#  define UI_LINUX_MEASURE_DIRECT_HB 0
#endif

#if UI_LINUX_HAS_WGPU && UI_LINUX_MEASURE_DIRECT_HB
static void ui_measure_forget_text(const UiText *t);
#endif

#if UI_LINUX_HAS_WGPU
UI_LINUX_DEP_LIB("wgpu_native");
#include <dirent.h>
#include <math.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>
#include <webgpu/webgpu.h>
#include <webgpu/wgpu.h>

// C23 embeds shaders.wgsl.inc as the NUL-terminated ui_shaders_wgsl array.
#include "shaders_wgsl.h"
#include "termy_render.h"

// Termy: a 400x100 grid with a fill behind every cell (upstream 4096).
#define MAX_QUADS       40960u
#define MAX_TRIS        4096u
#define MAX_STROKES     4096u
#define MAX_GLYPHS      65536u
#define MAX_CLIPS       16384u
_Static_assert(MAX_CLIPS == UI_CLIP_CAP, "MAX_CLIPS must match ui_clips.h UI_CLIP_CAP");
#define MAX_IMAGE_INSTS 1024u
// Image ids are 1..MAX_IMAGES; 0 names none.
#define MAX_IMAGES      256u
#define MAX_IMAGE_DIM   16384u

// One uploaded image: its texture and the bind group image_fs reads it through. Releasing them
// while a submitted frame still reads them is safe: wgpu keeps a resource alive for its work.
typedef struct {
    WGPUTexture     tex;
    WGPUTextureView view;
    WGPUBindGroup   group;
} Image;

// Termy: where the GPU a thread makes for a window is (gpu_boot).
typedef enum {
    BOOT_NONE,    // not begun
    BOOT_RUNNING,
    BOOT_READY,   // the next frame is the GPU's
    BOOT_NEVER,   // there is none, or only a software one: the CPU draws for good
} Boot;

struct UiGpu {
    UiLinuxPostPass     post_next;
    void               *post_ctx;
    WGPUInstance        instance;
    WGPUSurface         surface;
    WGPUAdapter         adapter;
    WGPUDevice          device;
    WGPUQueue           queue;
    WGPUShaderModule    shader;
    WGPUBindGroupLayout frame_bgl;
    WGPUBindGroupLayout image_bgl;
    WGPUPipelineLayout  frame_pl;
    WGPUPipelineLayout  image_pl;
    WGPURenderPipeline  quad_pso;
    WGPURenderPipeline  vibrancy_pso;
    WGPURenderPipeline  glyph_pso;
    WGPURenderPipeline  stroke_pso;
    WGPURenderPipeline  image_pso;
    WGPUBuffer          uni_buf;
    WGPUBuffer          quad_buf;
    WGPUBuffer          glyph_buf;
    WGPUBuffer          clip_buf;
    WGPUBuffer          tri_buf;
    WGPURenderPipeline  tri_pso;
    TriInst            *tris;
    WGPUBuffer          stroke_buf;
    WGPUBuffer          image_buf;
    WGPUTexture         atlas_tex;
    WGPUTextureView     atlas_view;
    WGPUTexture         color_tex;
    WGPUTextureView     color_view;
    WGPUSampler         nearest;
    WGPUBindGroup       frame_bg;
    Image               images[MAX_IMAGES + UI_MAX_EXTERNAL];
    // Headless: the offscreen target every frame draws into and save_png reads.
    WGPUTexture         target_tex;
    WGPUTextureView     target_view;
    WGPUBuffer          readback_buf;
    uint64_t            readback_cap;
    // The swapchain's own format, and the plain one the pipelines draw through views of it.
    WGPUTextureFormat   surface_fmt;
    WGPUTextureFormat   view_fmt;
    WGPUCompositeAlphaMode alpha_mode;
    // Termy: the surface can be composited by its alpha, and the window asked for that.
    bool                premultiplied;
    bool                transparent;
    bool                surface_ok;
    bool                surface_configured;
    bool                headless;
    uint32_t            width_pt, height_pt;
    uint32_t            px_w, px_h;
    float               scale;
    uint32_t            frame_ix;
    UiText             *text;
    QuadInst           *quads;
    GlyphInst          *glyphs;
    ClipRect           *clips;
    uint32_t            prev_clip_count;
    StrokeInst         *strokes;
    ImageInst          *imgs;
    // Termy: the frame in hand, and what changed since the last one.
    UiDraw              draws[UI_MAX_DRAWS];
    uint32_t            draw_n;
    UiDamage            damage;
    uint64_t            text_epoch;
    atomic_bool         lost_pixels;
    bool                sent;
    // Termy: the last frame, which a frame's changes are drawn into and the swapchain gets a copy of:
    // a swapchain's own textures hold nothing when they are acquired.
    WGPUTexture         keep_tex;
    WGPUTextureView     keep_view;
    // Whether the swapchain takes copies: wgpu-native leaves that out of the usages it lists, so the
    // first configuration tries it ('trying'), and an error clears it. 'kept': it is the last frame.
    bool                can_keep, trying, kept;
    // Termy: the CPU draws ('cpu'), into 'shm' or, offscreen, 'target'; pixels it draws images from.
    bool                cpu;
    UiCpu              *painter;
    UiShm              *shm;
    uint32_t           *target;
    UiPixels            pixels[MAX_IMAGES + UI_MAX_EXTERNAL];
    uint64_t            uploads;
    UiSurface           surf;
    // Termy: the thread that makes the GPU meanwhile.
    pthread_t           boot;
    bool                boot_joinable, boot_any, boot_told;
    atomic_int          boot_state;
    atomic_bool         boot_cancel;
    void              (*boot_wake)(void *);
    void               *boot_ctx;
};

static WGPUStringView sv(const char *s) {
    return (WGPUStringView){ .data = s, .length = s ? strlen(s) : 0 };
}

// Termy: this thread's own CPU time, for UI_FRAME_TRACE.
static uint64_t cpu_ns(void) {
    struct timespec ts;
    clock_gettime(CLOCK_THREAD_CPUTIME_ID, &ts);
    return (uint64_t)ts.tv_sec * 1000000000uLL + (uint64_t)ts.tv_nsec;
}

static uint64_t now_ns(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000000000uLL + (uint64_t)ts.tv_nsec;
}

static float srgb_to_lin(uint8_t c) {
    float s = (float)c / 255.0f;
    return s <= 0.04045f ? s / 12.92f : powf((s + 0.055f) / 1.055f, 2.4f);
}

// Heap-allocated 2-owner wait states (refs = 2: caller + callback) for AllowSpontaneous callbacks.
// If the caller stops waiting early, it never touches the payload and drops its ref; when the late
// callback finishes and drops the final ref, it releases any unclaimed GPU object and frees state.
typedef struct {
    atomic_uint refs;
    atomic_bool done;
    WGPUAdapter adapter;
} AdapterWait;

static void adapter_wait_release(AdapterWait *w) {
    if (atomic_fetch_sub_explicit(&w->refs, 1u, memory_order_acq_rel) == 1u) {
        if (w->adapter) wgpuAdapterRelease(w->adapter);
        free(w);
    }
}

static void on_adapter(WGPURequestAdapterStatus st, WGPUAdapter a, WGPUStringView msg, void *u1, void *u2) {
    (void)u2;
    AdapterWait *w = (AdapterWait *)u1;
    if (!w) { if (a) wgpuAdapterRelease(a); return; }
    if (st == WGPURequestAdapterStatus_Success) {
        w->adapter = a;
    } else {
        if (a) wgpuAdapterRelease(a);
        fprintf(stderr, "ui wgpu: no adapter (%d): %.*s\n", (int)st, (int)msg.length, msg.data ? msg.data : "");
    }
    atomic_store_explicit(&w->done, true, memory_order_release);
    adapter_wait_release(w);
}

typedef struct {
    atomic_uint refs;
    atomic_bool done;
    WGPUDevice  device;
} DeviceWait;

static void device_wait_release(DeviceWait *w) {
    if (atomic_fetch_sub_explicit(&w->refs, 1u, memory_order_acq_rel) == 1u) {
        if (w->device) wgpuDeviceRelease(w->device);
        free(w);
    }
}

static void on_device(WGPURequestDeviceStatus st, WGPUDevice d, WGPUStringView msg, void *u1, void *u2) {
    (void)u2;
    DeviceWait *w = (DeviceWait *)u1;
    if (!w) { if (d) wgpuDeviceRelease(d); return; }
    if (st == WGPURequestDeviceStatus_Success) {
        w->device = d;
    } else {
        if (d) wgpuDeviceRelease(d);
        fprintf(stderr, "ui wgpu: no device (%d): %.*s\n", (int)st, (int)msg.length, msg.data ? msg.data : "");
    }
    atomic_store_explicit(&w->done, true, memory_order_release);
    device_wait_release(w);
}

static void on_error(WGPUDevice const *d, WGPUErrorType type, WGPUStringView msg, void *u1, void *u2) {
    (void)d; (void)u2;
    UiGpu *g = u1;
    if (g->trying) { g->trying = false; return; }
    fprintf(stderr, "ui wgpu error (%d): %.*s\n", (int)type, (int)msg.length, msg.data ? msg.data : "");
}

typedef struct {
    atomic_uint        refs;
    atomic_bool        done;
    WGPUMapAsyncStatus status;
    // Owned buffer transferred to callback if the caller times out while map is still pending.
    WGPUBuffer         buf;
} MapWait;

static void map_wait_release(MapWait *w) {
    if (atomic_fetch_sub_explicit(&w->refs, 1u, memory_order_acq_rel) == 1u) {
        if (w->buf) {
            if (w->status == WGPUMapAsyncStatus_Success) wgpuBufferUnmap(w->buf);
            wgpuBufferRelease(w->buf);
        }
        free(w);
    }
}

static void on_map(WGPUMapAsyncStatus st, WGPUStringView msg, void *u1, void *u2) {
    (void)msg; (void)u2;
    MapWait *w = (MapWait *)u1;
    if (!w) return;
    w->status = st;
    atomic_store_explicit(&w->done, true, memory_order_release);
    map_wait_release(w);
}

static WGPURenderPipeline make_pso_with_blend(UiGpu *g, WGPUPipelineLayout pl, const char *vs, const char *fs, WGPUBlendState blend) {
    WGPUColorTargetState target = WGPU_COLOR_TARGET_STATE_INIT;
    target.format = g->view_fmt;
    target.blend = &blend;
    target.writeMask = WGPUColorWriteMask_All;
    WGPUFragmentState frag = WGPU_FRAGMENT_STATE_INIT;
    frag.module = g->shader;
    frag.entryPoint = sv(fs);
    frag.targetCount = 1;
    frag.targets = &target;
    WGPURenderPipelineDescriptor desc = WGPU_RENDER_PIPELINE_DESCRIPTOR_INIT;
    desc.layout = pl;
    desc.vertex.module = g->shader;
    desc.vertex.entryPoint = sv(vs);
    desc.primitive.topology = WGPUPrimitiveTopology_TriangleList;
    desc.primitive.cullMode = WGPUCullMode_None;
    desc.multisample.count = 1;
    desc.multisample.mask = 0xFFFFFFFFu;
    desc.fragment = &frag;
    return wgpuDeviceCreateRenderPipeline(g->device, &desc);
}

// Standard pipelines blend premultiplied source-over, as metal_mac.m's do.
static WGPURenderPipeline make_pso(UiGpu *g, WGPUPipelineLayout pl, const char *vs, const char *fs) {
    WGPUBlendState blend = {
        .color = { .operation = WGPUBlendOperation_Add, .srcFactor = WGPUBlendFactor_One, .dstFactor = WGPUBlendFactor_OneMinusSrcAlpha },
        .alpha = { .operation = WGPUBlendOperation_Add, .srcFactor = WGPUBlendFactor_One, .dstFactor = WGPUBlendFactor_OneMinusSrcAlpha },
    };
    return make_pso_with_blend(g, pl, vs, fs, blend);
}

static WGPUBuffer make_buffer(UiGpu *g, WGPUBufferUsage usage, uint64_t size) {
    WGPUBufferDescriptor bd = WGPU_BUFFER_DESCRIPTOR_INIT;
    bd.usage = usage | WGPUBufferUsage_CopyDst;
    bd.size = size;
    return wgpuDeviceCreateBuffer(g->device, &bd);
}

static WGPUTextureFormat unorm_of(WGPUTextureFormat f) {
    if (f == WGPUTextureFormat_BGRA8UnormSrgb) return WGPUTextureFormat_BGRA8Unorm;
    if (f == WGPUTextureFormat_RGBA8UnormSrgb) return WGPUTextureFormat_RGBA8Unorm;
    return f;
}

// Termy: picks the swapchain format (a plain 8-bit one, or an sRGB one drawn through a plain view of
// it, so blending happens in encoded sRGB as in Rune) and an opaque alpha mode, before any pipeline
// is made for that format.
static void choose_surface_format(UiGpu *g) {
    WGPUSurfaceCapabilities caps = WGPU_SURFACE_CAPABILITIES_INIT;
    if (wgpuSurfaceGetCapabilities(g->surface, g->adapter, &caps) != WGPUStatus_Success) return;
    WGPUTextureFormat pick = WGPUTextureFormat_Undefined;
    for (size_t i = 0; i < caps.formatCount && pick == WGPUTextureFormat_Undefined; i++) {
        if (caps.formats[i] == WGPUTextureFormat_BGRA8Unorm || caps.formats[i] == WGPUTextureFormat_RGBA8Unorm) pick = caps.formats[i];
    }
    for (size_t i = 0; i < caps.formatCount && pick == WGPUTextureFormat_Undefined; i++) {
        if (unorm_of(caps.formats[i]) != caps.formats[i]) pick = caps.formats[i];
    }
    if (pick == WGPUTextureFormat_Undefined && caps.formatCount > 0) pick = caps.formats[0];
    if (pick != WGPUTextureFormat_Undefined) {
        g->surface_fmt = pick;
        g->view_fmt = unorm_of(pick);
    }
    g->alpha_mode = WGPUCompositeAlphaMode_Auto;
    for (size_t i = 0; i < caps.alphaModeCount; i++) {
        if (caps.alphaModes[i] == WGPUCompositeAlphaMode_Opaque) g->alpha_mode = WGPUCompositeAlphaMode_Opaque;
        if (caps.alphaModes[i] == WGPUCompositeAlphaMode_Premultiplied) g->premultiplied = true;
    }
    wgpuSurfaceCapabilitiesFreeMembers(caps);
}

bool ui_gpu_can_be_transparent(const UiGpu *g) {
    return g && (g->headless || g->cpu || g->premultiplied);
}

// Where the surface cannot be, the window stays opaque.
void ui_gpu_set_transparent(UiGpu *g, bool on) {
    if (!g) return;
    on = on && ui_gpu_can_be_transparent(g);
    if (g->transparent == on) return;
    g->transparent = on;
    // The next frame configures the swapchain again, for the other alpha mode.
    g->surface_ok = false;
    ui_damage_forget(&g->damage);
}

// Like present, set/cancel on the owner thread. No hook survives a successful draw.
bool ui_gpu_post_next(UiGpu *g, UiLinuxPostPass fn, void *ctx) {
    if (!g || !g->headless || g->cpu) return false;
    g->post_next = fn;
    g->post_ctx = fn ? ctx : NULL;
    return true;
}

// Termy: the kept frame, as large as the swapchain.
static bool make_keep(UiGpu *g) {
    if (g->keep_view) wgpuTextureViewRelease(g->keep_view);
    if (g->keep_tex) wgpuTextureRelease(g->keep_tex);
    g->keep_view = NULL;
    WGPUTextureDescriptor td = WGPU_TEXTURE_DESCRIPTOR_INIT;
    td.usage = WGPUTextureUsage_RenderAttachment | WGPUTextureUsage_CopySrc;
    td.size = (WGPUExtent3D){ g->px_w, g->px_h, 1 };
    td.format = g->view_fmt;
    g->keep_tex = wgpuDeviceCreateTexture(g->device, &td);
    g->keep_view = g->keep_tex ? wgpuTextureCreateView(g->keep_tex, NULL) : NULL;
    g->kept = false;
    return g->keep_view != NULL;
}

// Sizes the swapchain (windowed) or the offscreen target (headless) to the window in pixels.
static bool configure_targets(UiGpu *g) {
    float fw = roundf((float)g->width_pt * g->scale), fh = roundf((float)g->height_pt * g->scale);
    uint32_t pw = !(fw >= 1.0f) ? 1u : (fw > (float)MAX_IMAGE_DIM ? MAX_IMAGE_DIM : (uint32_t)fw);
    uint32_t ph = !(fh >= 1.0f) ? 1u : (fh > (float)MAX_IMAGE_DIM ? MAX_IMAGE_DIM : (uint32_t)fh);
    if (g->cpu) {
        if (g->headless && (!g->target || g->px_w != pw || g->px_h != ph)) {
            free(g->target);
            g->target = malloc((size_t)pw * ph * 4u);
        }
        g->px_w = pw; g->px_h = ph;
        return !g->headless || g->target;
    }
    if (g->headless) {
        if (g->target_tex && g->px_w == pw && g->px_h == ph) return true;
        if (g->target_view) wgpuTextureViewRelease(g->target_view);
        if (g->target_tex) wgpuTextureRelease(g->target_tex);
        WGPUTextureDescriptor td = WGPU_TEXTURE_DESCRIPTOR_INIT;
        td.usage = WGPUTextureUsage_RenderAttachment | WGPUTextureUsage_CopySrc | WGPUTextureUsage_CopyDst | WGPUTextureUsage_TextureBinding;
        td.size = (WGPUExtent3D){ pw, ph, 1 };
        td.format = g->view_fmt;
        g->target_tex = wgpuDeviceCreateTexture(g->device, &td);
        g->target_view = g->target_tex ? wgpuTextureCreateView(g->target_tex, NULL) : NULL;
        g->px_w = pw; g->px_h = ph;
        return g->target_view != NULL;
    }
    if (g->surface_ok && g->px_w == pw && g->px_h == ph) return true;
    WGPUSurfaceConfiguration cfg = WGPU_SURFACE_CONFIGURATION_INIT;
    cfg.device = g->device;
    cfg.format = g->surface_fmt;
    cfg.usage = WGPUTextureUsage_RenderAttachment | (g->can_keep ? WGPUTextureUsage_CopyDst : 0u);
    cfg.width = pw;
    cfg.height = ph;
    cfg.viewFormatCount = g->view_fmt != g->surface_fmt ? 1 : 0;
    cfg.viewFormats = &g->view_fmt;
    cfg.alphaMode = g->transparent ? WGPUCompositeAlphaMode_Premultiplied : g->alpha_mode;
    cfg.presentMode = WGPUPresentMode_Fifo;
    g->trying = g->can_keep;
    wgpuSurfaceConfigure(g->surface, &cfg);
    if (g->can_keep && !g->trying) {
        g->can_keep = false;
        cfg.usage = WGPUTextureUsage_RenderAttachment;
        wgpuSurfaceConfigure(g->surface, &cfg);
    }
    g->trying = false;
    bool resized = g->px_w != pw || g->px_h != ph || !g->keep_tex;
    g->px_w = pw; g->px_h = ph;
    if (g->can_keep && resized && !make_keep(g)) return false;
    g->surface_ok = true;
    g->surface_configured = true;
    return true;
}

static bool make_pipelines(UiGpu *g) {
    WGPUShaderSourceWGSL wgsl = WGPU_SHADER_SOURCE_WGSL_INIT;
    wgsl.code = (WGPUStringView){ .data = ui_shaders_wgsl, .length = sizeof(ui_shaders_wgsl) - 1 };
    WGPUShaderModuleDescriptor smd = WGPU_SHADER_MODULE_DESCRIPTOR_INIT;
    smd.nextInChain = &wgsl.chain;
    g->shader = wgpuDeviceCreateShaderModule(g->device, &smd);
    if (!g->shader) return false;

    // Group 0, every pipeline: uniforms, the six instance and clip buffers, the glyph atlas.
    WGPUBindGroupLayoutEntry fe[10];
    memset(fe, 0, sizeof(fe));
    for (uint32_t b = 0; b < 6; b++) {
        fe[b].binding = b;
        fe[b].visibility = WGPUShaderStage_Vertex | WGPUShaderStage_Fragment;
        fe[b].buffer.type = b == 0 ? WGPUBufferBindingType_Uniform : WGPUBufferBindingType_ReadOnlyStorage;
    }
    // Termy: glyph_vs reads the atlases' sizes.
    fe[6].binding = 6; fe[6].visibility = WGPUShaderStage_Vertex | WGPUShaderStage_Fragment;
    fe[6].texture.sampleType = WGPUTextureSampleType_Float; fe[6].texture.viewDimension = WGPUTextureViewDimension_2D;
    fe[7].binding = 7; fe[7].visibility = WGPUShaderStage_Fragment; fe[7].sampler.type = WGPUSamplerBindingType_Filtering;
    WGPUBindGroupLayoutDescriptor fd = WGPU_BIND_GROUP_LAYOUT_DESCRIPTOR_INIT;
    fe[8] = fe[1]; fe[8].binding = 8;
    fe[9] = fe[6]; fe[9].binding = 9;
    fd.entryCount = 10; fd.entries = fe;
    g->frame_bgl = wgpuDeviceCreateBindGroupLayout(g->device, &fd);

    // Group 1, images only: the image's texture.
    WGPUBindGroupLayoutEntry ie[1];
    memset(ie, 0, sizeof(ie));
    ie[0].binding = 0; ie[0].visibility = WGPUShaderStage_Fragment;
    ie[0].texture.sampleType = WGPUTextureSampleType_Float; ie[0].texture.viewDimension = WGPUTextureViewDimension_2D;
    WGPUBindGroupLayoutDescriptor id = WGPU_BIND_GROUP_LAYOUT_DESCRIPTOR_INIT;
    id.entryCount = 1; id.entries = ie;
    g->image_bgl = wgpuDeviceCreateBindGroupLayout(g->device, &id);
    if (!g->frame_bgl || !g->image_bgl) return false;

    WGPUBindGroupLayout both[2] = { g->frame_bgl, g->image_bgl };
    WGPUPipelineLayoutDescriptor pld = WGPU_PIPELINE_LAYOUT_DESCRIPTOR_INIT;
    pld.bindGroupLayoutCount = 1; pld.bindGroupLayouts = both;
    g->frame_pl = wgpuDeviceCreatePipelineLayout(g->device, &pld);
    pld.bindGroupLayoutCount = 2;
    g->image_pl = wgpuDeviceCreatePipelineLayout(g->device, &pld);
    if (!g->frame_pl || !g->image_pl) return false;

    WGPUBlendState vib_blend = {
        .color = { .operation = WGPUBlendOperation_Add, .srcFactor = WGPUBlendFactor_Zero, .dstFactor = WGPUBlendFactor_OneMinusSrcAlpha },
        .alpha = { .operation = WGPUBlendOperation_Add, .srcFactor = WGPUBlendFactor_Zero, .dstFactor = WGPUBlendFactor_OneMinusSrcAlpha },
    };
    g->quad_pso = make_pso(g, g->frame_pl, "quad_vs", "quad_fs");
    g->vibrancy_pso = make_pso_with_blend(g, g->frame_pl, "quad_vs", "vibrancy_fs", vib_blend);
    g->glyph_pso = make_pso(g, g->frame_pl, "glyph_vs", "glyph_fs");
    g->tri_pso = make_pso(g, g->frame_pl, "tri_vs", "tri_fs");
    g->stroke_pso = make_pso(g, g->frame_pl, "stroke_vs", "stroke_fs");
    g->image_pso = make_pso(g, g->image_pl, "image_vs", "image_fs");
    return g->tri_pso && g->quad_pso && g->vibrancy_pso && g->glyph_pso && g->stroke_pso && g->image_pso;
}

static bool make_resources(UiGpu *g) {
    g->uni_buf = make_buffer(g, WGPUBufferUsage_Uniform, sizeof(FrameUniforms));
    g->quad_buf = make_buffer(g, WGPUBufferUsage_Storage, (uint64_t)MAX_QUADS * sizeof(QuadInst));
    g->glyph_buf = make_buffer(g, WGPUBufferUsage_Storage, (uint64_t)MAX_GLYPHS * sizeof(GlyphInst));
    g->clip_buf = make_buffer(g, WGPUBufferUsage_Storage, (uint64_t)MAX_CLIPS * sizeof(ClipRect));
    g->tri_buf = make_buffer(g, WGPUBufferUsage_Storage, (uint64_t)MAX_TRIS * sizeof(TriInst));
    g->stroke_buf = make_buffer(g, WGPUBufferUsage_Storage, (uint64_t)MAX_STROKES * sizeof(StrokeInst));
    g->image_buf = make_buffer(g, WGPUBufferUsage_Storage, (uint64_t)MAX_IMAGE_INSTS * sizeof(ImageInst));
    if (!g->tri_buf || !g->uni_buf || !g->quad_buf || !g->glyph_buf || !g->clip_buf || !g->stroke_buf || !g->image_buf) return false;

    WGPUTextureDescriptor ad = WGPU_TEXTURE_DESCRIPTOR_INIT;
    ad.usage = WGPUTextureUsage_TextureBinding | WGPUTextureUsage_CopyDst;
    ad.size = (WGPUExtent3D){ UI_ATLAS_DIM, UI_ATLAS_DIM, 1 };
    ad.format = WGPUTextureFormat_R8Unorm;
    g->atlas_tex = wgpuDeviceCreateTexture(g->device, &ad);
    g->atlas_view = g->atlas_tex ? wgpuTextureCreateView(g->atlas_tex, NULL) : NULL;

    ad.size = (WGPUExtent3D){ UI_COLOR_ATLAS_DIM, UI_COLOR_ATLAS_DIM, 1 };
    ad.format = WGPUTextureFormat_RGBA8Unorm;
    g->color_tex = wgpuDeviceCreateTexture(g->device, &ad);
    g->color_view = g->color_tex ? wgpuTextureCreateView(g->color_tex, NULL) : NULL;
    if (!g->color_view) return false;

    WGPUSamplerDescriptor sd = WGPU_SAMPLER_DESCRIPTOR_INIT;
    sd.addressModeU = WGPUAddressMode_ClampToEdge;
    sd.addressModeV = WGPUAddressMode_ClampToEdge;
    sd.magFilter = WGPUFilterMode_Nearest; sd.minFilter = WGPUFilterMode_Nearest;
    g->nearest = wgpuDeviceCreateSampler(g->device, &sd);
    if (!g->atlas_view || !g->nearest) return false;

    WGPUBindGroupEntry be[10];
    memset(be, 0, sizeof(be));
    WGPUBuffer bufs[6] = { g->uni_buf, g->quad_buf, g->glyph_buf, g->clip_buf, g->stroke_buf, g->image_buf };
    for (uint32_t b = 0; b < 6; b++) {
        be[b].binding = b;
        be[b].buffer = bufs[b];
        be[b].size = wgpuBufferGetSize(bufs[b]);
    }
    be[8].binding = 8; be[8].buffer = g->tri_buf; be[8].size = wgpuBufferGetSize(g->tri_buf);
    be[6].binding = 6; be[6].textureView = g->atlas_view;
    be[7].binding = 7; be[7].sampler = g->nearest;
    be[9].binding = 9; be[9].textureView = g->color_view;
    WGPUBindGroupDescriptor bgd = WGPU_BIND_GROUP_DESCRIPTOR_INIT;
    bgd.layout = g->frame_bgl; bgd.entryCount = 10; bgd.entries = be;
    g->frame_bg = wgpuDeviceCreateBindGroup(g->device, &bgd);

    return g->frame_bg != NULL;
}

static void drop_image(Image *im) {
    if (im->group) wgpuBindGroupRelease(im->group);
    if (im->view) wgpuTextureViewRelease(im->view);
    if (im->tex) wgpuTextureRelease(im->tex);
    memset(im, 0, sizeof(*im));
}

// Termy: everything of the GPU up to a swapchain. False when some of it is missing, or, with
// 'hardware', when the only GPU is a software one; close_gpu then lets go of the rest. Touches only
// what it makes, so a thread can run it while the CPU draws.
static bool open_gpu(UiGpu *g, bool hardware) {
    WGPUInstanceDescriptor idesc = WGPU_INSTANCE_DESCRIPTOR_INIT;
    g->instance = wgpuCreateInstance(&idesc);
    if (!g->instance) return false;
    if (!g->headless) {
        WGPUSurfaceDescriptor sd = WGPU_SURFACE_DESCRIPTOR_INIT;
        WGPUSurfaceSourceWaylandSurface wl = WGPU_SURFACE_SOURCE_WAYLAND_SURFACE_INIT;
        WGPUSurfaceSourceXCBWindow xcb = WGPU_SURFACE_SOURCE_XCB_WINDOW_INIT;
        if (g->surf.kind == UI_SURFACE_WAYLAND && g->surf.display && g->surf.wl_surface) {
            wl.display = g->surf.display;
            wl.surface = g->surf.wl_surface;
            sd.nextInChain = &wl.chain;
        } else if (g->surf.kind == UI_SURFACE_XCB && g->surf.display && g->surf.xcb_window != 0u) {
            xcb.connection = g->surf.display;
            xcb.window = g->surf.xcb_window;
            sd.nextInChain = &xcb.chain;
        } else {
            fprintf(stderr, "ui wgpu: invalid surface descriptor (kind=%d)\n", (int)g->surf.kind);
            return false;
        }
        g->surface = wgpuInstanceCreateSurface(g->instance, &sd);
        if (!g->surface) {
            fprintf(stderr, "ui wgpu: no surface for the window\n");
            return false;
        }
    }

    WGPURequestAdapterOptions aopts = WGPU_REQUEST_ADAPTER_OPTIONS_INIT;
    aopts.backendType = WGPUBackendType_Vulkan;
    aopts.compatibleSurface = g->surface;
    AdapterWait *aw = calloc(1, sizeof(*aw));
    if (!aw) return false;
    atomic_init(&aw->refs, 2u);
    atomic_init(&aw->done, false);
    WGPURequestAdapterCallbackInfo aci = WGPU_REQUEST_ADAPTER_CALLBACK_INFO_INIT;
    aci.mode = WGPUCallbackMode_AllowSpontaneous;
    aci.callback = on_adapter;
    aci.userdata1 = aw;
    wgpuInstanceRequestAdapter(g->instance, &aopts, aci);
    for (int i = 0; i < 1000 && !atomic_load_explicit(&aw->done, memory_order_acquire); i++) {
        wgpuInstanceProcessEvents(g->instance);
        if (i >= 16 && !atomic_load_explicit(&aw->done, memory_order_acquire)) {
            struct timespec ts = { 0, 1000000L };
            nanosleep(&ts, NULL);
        }
    }
    if (atomic_load_explicit(&aw->done, memory_order_acquire)) {
        g->adapter = aw->adapter;
        aw->adapter = NULL;
    }
    adapter_wait_release(aw);
    if (!g->adapter) return false;
    if (hardware) {
        WGPUAdapterInfo info = WGPU_ADAPTER_INFO_INIT;
        bool software = wgpuAdapterGetInfo(g->adapter, &info) == WGPUStatus_Success && info.adapterType == WGPUAdapterType_CPU;
        wgpuAdapterInfoFreeMembers(info);
        if (software || atomic_load_explicit(&g->boot_cancel, memory_order_relaxed)) return false;
    }

    WGPUDeviceDescriptor ddesc = WGPU_DEVICE_DESCRIPTOR_INIT;
    ddesc.uncapturedErrorCallbackInfo.callback = on_error;
    ddesc.uncapturedErrorCallbackInfo.userdata1 = g;
    DeviceWait *dw = calloc(1, sizeof(*dw));
    if (!dw) return false;
    atomic_init(&dw->refs, 2u);
    atomic_init(&dw->done, false);
    WGPURequestDeviceCallbackInfo dci = WGPU_REQUEST_DEVICE_CALLBACK_INFO_INIT;
    dci.mode = WGPUCallbackMode_AllowSpontaneous;
    dci.callback = on_device;
    dci.userdata1 = dw;
    wgpuAdapterRequestDevice(g->adapter, &ddesc, dci);
    for (int i = 0; i < 1000 && !atomic_load_explicit(&dw->done, memory_order_acquire); i++) {
        wgpuInstanceProcessEvents(g->instance);
        if (i >= 16 && !atomic_load_explicit(&dw->done, memory_order_acquire)) {
            struct timespec ts = { 0, 1000000L };
            nanosleep(&ts, NULL);
        }
    }
    if (atomic_load_explicit(&dw->done, memory_order_acquire)) {
        g->device = dw->device;
        dw->device = NULL;
    }
    device_wait_release(dw);
    if (!g->device) return false;
    g->queue = wgpuDeviceGetQueue(g->device);

    if (!g->headless) choose_surface_format(g);
    if (atomic_load_explicit(&g->boot_cancel, memory_order_relaxed)) return false;
    if (g->queue && make_pipelines(g) && make_resources(g)) return true;
    fprintf(stderr, "ui wgpu: could not build the renderer\n");
    return false;
}


static void close_gpu(UiGpu *g) {
    // Let every submitted frame finish before its buffers and textures go away.
    if (g->device) wgpuDevicePoll(g->device, true, NULL);
    // The swapchain is the device's and the queue's: unconfigure it before either is released, or
    // wgpu destroys a surface that still points at them.
    if (g->surface && g->surface_configured) wgpuSurfaceUnconfigure(g->surface);
    g->surface_configured = g->surface_ok = false;
    for (uint32_t i = 0; i < MAX_IMAGES + UI_MAX_EXTERNAL; i++) drop_image(&g->images[i]);
#define DROP(field, release) if (g->field) { release(g->field); g->field = NULL; }
    DROP(readback_buf, wgpuBufferRelease)
    DROP(target_view, wgpuTextureViewRelease)
    DROP(target_tex, wgpuTextureRelease)
    DROP(keep_view, wgpuTextureViewRelease)
    DROP(keep_tex, wgpuTextureRelease)
    DROP(frame_bg, wgpuBindGroupRelease)
    DROP(nearest, wgpuSamplerRelease)
    DROP(color_view, wgpuTextureViewRelease)
    DROP(color_tex, wgpuTextureRelease)
    DROP(atlas_view, wgpuTextureViewRelease)
    DROP(atlas_tex, wgpuTextureRelease)
    DROP(uni_buf, wgpuBufferRelease)
    DROP(quad_buf, wgpuBufferRelease)
    DROP(glyph_buf, wgpuBufferRelease)
    DROP(clip_buf, wgpuBufferRelease)
    DROP(tri_buf, wgpuBufferRelease)
    DROP(stroke_buf, wgpuBufferRelease)
    DROP(image_buf, wgpuBufferRelease)
    DROP(quad_pso, wgpuRenderPipelineRelease)
    DROP(vibrancy_pso, wgpuRenderPipelineRelease)
    DROP(glyph_pso, wgpuRenderPipelineRelease)
    DROP(tri_pso, wgpuRenderPipelineRelease)
    DROP(stroke_pso, wgpuRenderPipelineRelease)
    DROP(image_pso, wgpuRenderPipelineRelease)
    DROP(image_pl, wgpuPipelineLayoutRelease)
    DROP(frame_pl, wgpuPipelineLayoutRelease)
    DROP(image_bgl, wgpuBindGroupLayoutRelease)
    DROP(frame_bgl, wgpuBindGroupLayoutRelease)
    DROP(shader, wgpuShaderModuleRelease)
    DROP(queue, wgpuQueueRelease)
    DROP(device, wgpuDeviceRelease)
    DROP(adapter, wgpuAdapterRelease)
    DROP(surface, wgpuSurfaceRelease)
    DROP(instance, wgpuInstanceRelease)
#undef DROP
}

// Termy: whether the machine has a device a hardware Vulkan driver could drive. Without one the
// drivers are not even loaded, which takes tens of megabytes and as many milliseconds.
static bool has_gpu_device(void) {
    static const char *const files[] = { "/dev/nvidiactl", "/dev/dxg", "/dev/kgsl-3d0", "/dev/mali0" };
    for (size_t i = 0; i < sizeof(files) / sizeof(files[0]); i++) if (access(files[i], F_OK) == 0) return true;
    DIR *d = opendir("/dev/dri");
    if (!d) return false;
    bool found = false;
    for (struct dirent *e; !found && (e = readdir(d)) != NULL;) found = strncmp(e->d_name, "render", 6) == 0;
    closedir(d);
    return found;
}

// Termy: UI_RENDERER, see ui_linux.h.
typedef enum { RENDER_AUTO, RENDER_GPU, RENDER_CPU, RENDER_HANDOVER } Renderer;
static Renderer renderer_asked(void) {
    const char *v = getenv("UI_RENDERER");
    if (v && strcmp(v, "gpu") == 0) return RENDER_GPU;
    if (v && strcmp(v, "cpu") == 0) return RENDER_CPU;
    if (v && strcmp(v, "handover") == 0) return RENDER_HANDOVER;
    return RENDER_AUTO;
}

// Set once a thread found no hardware GPU, so the next window does not look again.
static atomic_bool g_no_hardware;

static void *gpu_boot(void *arg) {
    UiGpu *g = arg;
    bool ok = open_gpu(g, !g->boot_any);
    if (!ok) {
        close_gpu(g);
        if (!g->boot_any && !atomic_load_explicit(&g->boot_cancel, memory_order_relaxed)) atomic_store(&g_no_hardware, true);
    }
    atomic_store_explicit(&g->boot_state, ok ? BOOT_READY : BOOT_NEVER, memory_order_release);
    if (ok && g->boot_wake) g->boot_wake(g->boot_ctx);
    return NULL;
}

static void boot_join(UiGpu *g) {
    if (g->boot_joinable) pthread_join(g->boot, NULL);
    g->boot_joinable = false;
}

// After the first frame, so that nothing of the GPU's is in its way.
static void boot_begin(UiGpu *g) {
    if (atomic_load_explicit(&g->boot_state, memory_order_relaxed) != BOOT_NONE) return;
    if (!g->boot_any && (atomic_load(&g_no_hardware) || !has_gpu_device())) {
        atomic_store(&g->boot_state, BOOT_NEVER);
        return;
    }
    atomic_store(&g->boot_state, BOOT_RUNNING);
    g->boot_joinable = pthread_create(&g->boot, NULL, gpu_boot, g) == 0;
    if (!g->boot_joinable) atomic_store(&g->boot_state, BOOT_NEVER);
}

void ui_gpu_on_ready(UiGpu *g, void (*wake)(void *), void *ctx) {
    if (!g) return;
    g->boot_wake = wake;
    g->boot_ctx = ctx;
}

bool ui_gpu_ready(UiGpu *g) {
    if (!g || g->boot_told || atomic_load_explicit(&g->boot_state, memory_order_acquire) != BOOT_READY) return false;
    g->boot_told = true;
    return true;
}

void ui_gpu_lost_pixels(UiGpu *g) { if (g) atomic_store(&g->lost_pixels, true); }
bool ui_gpu_sent(const UiGpu *g) { return g && g->sent; }

static uint32_t upload_texture(UiGpu *g, uint32_t slot, const uint8_t *rgba, uint32_t w, uint32_t h);

// The window becomes the GPU's: nothing drawn on the CPU is sent after this.
static bool take_over(UiGpu *g) {
    boot_join(g);
    if (g->transparent && !g->premultiplied) {
        close_gpu(g);
        atomic_store(&g->boot_state, BOOT_NEVER);
        return true;
    }
    g->cpu = false;
    for (uint32_t i = 0; i < MAX_IMAGES + UI_MAX_EXTERNAL; i++) {
        UiPixels *p = &g->pixels[i];
        if (!p->rgba) continue;
        (void)upload_texture(g, i, p->rgba, p->w, p->h);
        free((void *)p->rgba);
        p->rgba = NULL;
    }
    ui_text_retake(g->text);
    ui_damage_forget(&g->damage);
    ui_cpu_destroy(g->painter);
    g->painter = NULL;
    return configure_targets(g);
}

UiGpu *ui_gpu_create(const UiSurface *surf, uint32_t width_pt, uint32_t height_pt, float scale) {
    UiGpu *g = calloc(1, sizeof(UiGpu));
    if (!g) return NULL;
    g->width_pt = width_pt > 0 ? width_pt : 1u;
    g->height_pt = height_pt > 0 ? height_pt : 1u;
    g->scale = (isfinite(scale) && scale >= 0.25f) ? scale : 1.0f;
    g->headless = !surf || surf->kind == UI_SURFACE_HEADLESS;
    if (surf) g->surf = *surf;
    g->surface_fmt = WGPUTextureFormat_BGRA8Unorm;
    g->view_fmt = WGPUTextureFormat_BGRA8Unorm;
    g->can_keep = true;
    // Untouched pages of these cost nothing: they are sized for the largest window.
    g->quads = calloc(MAX_QUADS, sizeof(QuadInst));
    g->glyphs = calloc(MAX_GLYPHS, sizeof(GlyphInst));
    g->clips = calloc(MAX_CLIPS, sizeof(ClipRect));
    g->imgs = calloc(MAX_IMAGE_INSTS, sizeof(ImageInst));
    g->text = ui_text_create(g->scale);
    if (!g->quads || !g->glyphs || !g->clips || !g->imgs || !g->text) { ui_gpu_destroy(g); return NULL; }
    Renderer asked = renderer_asked();
    g->boot_any = asked == RENDER_HANDOVER;
    if (g->headless) g->cpu = asked == RENDER_CPU;
    else if (asked != RENDER_GPU) g->cpu = (g->shm = ui_shm_create(surf)) != NULL;
    if (g->cpu && !(g->painter = ui_cpu_create())) g->cpu = false;
    if (g->headless || !g->cpu || asked == RENDER_CPU) atomic_store(&g->boot_state, BOOT_NEVER);
    if ((!g->cpu && !open_gpu(g, false)) || !configure_targets(g)) { ui_gpu_destroy(g); return NULL; }
    return g;
}

void ui_gpu_resize(UiGpu *g, uint32_t width_pt, uint32_t height_pt, float scale) {
    if (!g) return;
    uint32_t next_w = width_pt > 0 ? width_pt : g->width_pt;
    uint32_t next_h = height_pt > 0 ? height_pt : g->height_pt;
    float next_sc = (isfinite(scale) && scale >= 0.25f) ? scale : g->scale;
    bool target_ready = g->headless ? (g->target_view != NULL) : g->surface_ok;
    if (next_w == g->width_pt && next_h == g->height_pt && next_sc == g->scale && target_ready) return;
    g->width_pt = next_w;
    g->height_pt = next_h;
    if (next_sc != g->scale) {
        g->scale = next_sc;
        ui_text_set_scale(g->text, next_sc);
        ui_damage_forget(&g->damage);
    }
    g->surface_ok = false;
    configure_targets(g);
}

bool ui_gpu_register_face(UiGpu *g, uint32_t face, const uint8_t *spec, uint64_t spec_len, uint32_t weight) {
    if (!g) return false;
    return ui_text_register_face(g->text, face, spec, spec_len, weight);
}

// External slots are disjoint from persistent still images, including auto allocation.
uint32_t ui_image_index(uint32_t id) {
    uint32_t slot = id & ~UI_IMAGE_EXTERNAL;
    if ((id & UI_IMAGE_EXTERNAL) && slot && slot <= UI_MAX_EXTERNAL) return MAX_IMAGES + slot - 1;
    return id && id <= MAX_IMAGES ? id - 1 : UINT32_MAX;
}

uint32_t ui_gpu_upload_image(UiGpu *g, uint32_t image, const uint8_t *rgba, uint64_t len, uint32_t w, uint32_t h) {
    if (!g || !rgba || w == 0 || h == 0 || w > MAX_IMAGE_DIM || h > MAX_IMAGE_DIM) return 0;
    if ((uint64_t)w * (uint64_t)h * 4u > len) return 0;
    uint32_t slot;
    if (image == 0) {
        slot = MAX_IMAGES;
        for (uint32_t i = 0; i < MAX_IMAGES; i++) {
            if (!g->images[i].tex && !g->pixels[i].rgba) { slot = i; break; }
        }
        if (slot == MAX_IMAGES) return 0;
    } else {
        slot = ui_image_index(image);
        if (slot == UINT32_MAX) return 0;
    }
    UiPixels *p = &g->pixels[slot];
    if (g->cpu) {
        size_t bytes = (size_t)w * h * 4u;
        uint8_t *copy = malloc(bytes);
        if (!copy) return 0;
        memcpy(copy, rgba, bytes);
        free((void *)p->rgba);
        p->rgba = copy;
    } else if (!upload_texture(g, slot, rgba, w, h)) return 0;
    p->w = w;
    p->h = h;
    p->serial = ++g->uploads;
    return image ? image : slot + 1;
}

static uint32_t upload_texture(UiGpu *g, uint32_t slot, const uint8_t *rgba, uint32_t w, uint32_t h) {
    // A new texture every upload: the one a submitted frame still reads is never written.
    WGPUTextureDescriptor td = WGPU_TEXTURE_DESCRIPTOR_INIT;
    td.usage = WGPUTextureUsage_TextureBinding | WGPUTextureUsage_CopyDst;
    td.size = (WGPUExtent3D){ w, h, 1 };
    td.format = WGPUTextureFormat_RGBA8Unorm;
    Image im = { .tex = wgpuDeviceCreateTexture(g->device, &td) };
    if (!im.tex) return 0;
    WGPUTexelCopyTextureInfo dst = WGPU_TEXEL_COPY_TEXTURE_INFO_INIT;
    dst.texture = im.tex;
    WGPUTexelCopyBufferLayout lay = WGPU_TEXEL_COPY_BUFFER_LAYOUT_INIT;
    lay.bytesPerRow = w * 4u;
    lay.rowsPerImage = h;
    WGPUExtent3D ext = { w, h, 1 };
    wgpuQueueWriteTexture(g->queue, &dst, rgba, (size_t)w * h * 4u, &lay, &ext);
    im.view = wgpuTextureCreateView(im.tex, NULL);
    WGPUBindGroupEntry be[1];
    memset(be, 0, sizeof(be));
    be[0].binding = 0; be[0].textureView = im.view;
    WGPUBindGroupDescriptor bgd = WGPU_BIND_GROUP_DESCRIPTOR_INIT;
    bgd.layout = g->image_bgl; bgd.entryCount = 1; bgd.entries = be;
    im.group = im.view ? wgpuDeviceCreateBindGroup(g->device, &bgd) : NULL;
    if (!im.group) { drop_image(&im); return 0; }
    drop_image(&g->images[slot]);
    g->images[slot] = im;
    return slot + 1;
}

void ui_gpu_release_image(UiGpu *g, uint32_t image) {
    uint32_t slot = ui_image_index(image);
    if (!g || slot == UINT32_MAX) return;
    drop_image(&g->images[slot]);
    free((void *)g->pixels[slot].rgba);
    // A new serial, so what showed the image is drawn again without it.
    g->pixels[slot] = (UiPixels){ .serial = ++g->uploads };
}

// Draws 'count' image instances from 'first', one draw per run of instances naming the same image;
// an instance whose image is not uploaded draws nothing.
static void draw_images(UiGpu *g, WGPURenderPassEncoder rp, uint32_t first, uint32_t count) {
    if (count == 0) return;
    wgpuRenderPassEncoderSetPipeline(rp, g->image_pso);
    wgpuRenderPassEncoderSetBindGroup(rp, 0, g->frame_bg, 0, NULL);
    uint32_t i = first, end = first + count;
    while (i < end) {
        uint32_t img = g->imgs[i].image;
        uint32_t j = i + 1;
        while (j < end && g->imgs[j].image == img) j++;
        uint32_t slot = ui_image_index(img);
        if (slot != UINT32_MAX && g->images[slot].group) {
            wgpuRenderPassEncoderSetBindGroup(rp, 1, g->images[slot].group, 0, NULL);
            wgpuRenderPassEncoderDraw(rp, 6, j - i, 0, i);
        }
        i = j;
    }
}

static void draw(WGPURenderPassEncoder rp, WGPURenderPipeline pso, uint32_t first, uint32_t count) {
    if (count == 0) return;
    wgpuRenderPassEncoderSetPipeline(rp, pso);
    wgpuRenderPassEncoderDraw(rp, 6, count, 0, first);
}

// Coalesces contiguous runs of regular quads vs QUAD_VIBRANCY (kind == 1) hole punches while
// preserving exact painter's order.
static void draw_quads(UiGpu *g, WGPURenderPassEncoder rp, uint32_t first, uint32_t count) {
    if (count == 0) return;
    uint32_t i = first, end = first + count;
    while (i < end) {
        bool is_vib = g->quads[i].kind == 1u;
        uint32_t j = i + 1;
        while (j < end && (g->quads[j].kind == 1u) == is_vib) j++;
        wgpuRenderPassEncoderSetPipeline(rp, is_vib ? g->vibrancy_pso : g->quad_pso);
        wgpuRenderPassEncoderDraw(rp, 6, j - i, 0, i);
        i = j;
    }
}

// Whether strokes[0..sn) can upload directly without partitioning: base before overlay, every clip
// slot valid, no overlay stroke cut off past cap, and non-decreasing draw bands within each layer.
static bool strokes_direct_banded(
    const StrokeInst *strokes, uint32_t sn, uint64_t stroke_count, uint32_t cap, uint32_t fb_cn,
    uint32_t *out_base, uint32_t *out_base_max_band, uint32_t base_mask[UI_BAND_MASK_WORDS],
    uint32_t *out_ov_max_band, uint32_t ov_mask[UI_BAND_MASK_WORDS]
) {
    uint32_t bm[UI_BAND_MASK_WORDS] = { 0 };
    uint32_t om[UI_BAND_MASK_WORDS] = { 0 };
    bool seen_ov = false;
    uint32_t base = 0u, base_max = 0u, ov_max = 0u, prev_b = 0u;
    for (uint32_t i = 0u; i < sn; i++) {
        if (!clip_ok(strokes[i].meta[0], fb_cn)) return false;
        uint32_t b = ui_stroke_band(&strokes[i]);
        if ((strokes[i].meta[2] & UI_STROKE_OVERLAY) != 0u) {
            if (!seen_ov) {
                seen_ov = true;
                prev_b = 0u;
            }
            if (b < prev_b) return false;
            prev_b = b;
            if (b > ov_max) ov_max = b;
            ui_band_mask_set(om, b);
        } else if (seen_ov) {
            return false;
        } else {
            if (b < prev_b) return false;
            prev_b = b;
            if (b > base_max) base_max = b;
            ui_band_mask_set(bm, b);
            base++;
        }
    }
    if (seen_ov && stroke_count > cap) return false;
    memcpy(base_mask, bm, sizeof(bm));
    memcpy(ov_mask, om, sizeof(om));
    *out_base = base;
    *out_base_max_band = base_max;
    *out_ov_max_band = ov_max;
    return true;
}

static uint32_t shape_layer_glyphs(
    UiText *text, const TextRun *runs, uint32_t run_count,
    const uint8_t *text_bytes, uint64_t text_len, bool overlay,
    GlyphInst *glyphs, uint32_t start,
    ClipRect *clips, uint32_t *cn, uint32_t fb_cn,
    uint32_t max_band, const uint32_t g_mask[UI_BAND_MASK_WORDS],
    uint32_t *g_first, uint32_t *g_count
) {
    if (max_band == 0u) {
        return ui_text_shape(text, runs, run_count, text_bytes, text_len, overlay,
            glyphs, start, MAX_GLYPHS, clips, cn, MAX_CLIPS, fb_cn);
    }
    memset(g_first, 0, (UI_MAX_DRAW_BAND + 1u) * sizeof(uint32_t));
    memset(g_count, 0, (UI_MAX_DRAW_BAND + 1u) * sizeof(uint32_t));
    uint32_t total = 0u;
    for (uint32_t b = ui_band_mask_next(g_mask, 0u); b <= UI_MAX_DRAW_BAND; b = ui_band_mask_next(g_mask, b + 1u)) {
        uint32_t pos = start + total;
        g_first[b] = pos;
        if (pos >= MAX_GLYPHS) break;
        uint32_t wrote = ui_text_shape_band(text, runs, run_count, text_bytes, text_len, overlay,
            glyphs, pos, MAX_GLYPHS, clips, cn, MAX_CLIPS, fb_cn, (int32_t)b);
        if (wrote > MAX_GLYPHS - pos) wrote = MAX_GLYPHS - pos;
        g_count[b] = wrote;
        total += wrote;
    }
    return total;
}

// Termy: the frame's draws in painting order, for whoever draws them.
static void put_draw(UiGpu *g, UiDrawKind kind, uint32_t first, uint32_t count) {
    if (count != 0u && g->draw_n < UI_MAX_DRAWS) g->draws[g->draw_n++] = (UiDraw){ kind, first, count };
}

static void put_layer(
    UiGpu *g,
    uint32_t q_start, uint32_t q_count,
    uint32_t t_start, uint32_t t_count,
    uint32_t i_start, uint32_t i_count,
    const StrokeInst *s_src, uint32_t s_start, uint32_t s_count,
    uint32_t g_start, uint32_t g_count,
    uint32_t max_band, const uint32_t mask[UI_BAND_MASK_WORDS],
    const uint32_t g_mask[UI_BAND_MASK_WORDS],
    const uint32_t *g_first, const uint32_t *g_count_by_band
) {
    if (max_band == 0u) {
        put_draw(g, UI_DRAW_QUADS, q_start, q_count);
        put_draw(g, UI_DRAW_TRIS, t_start, t_count);
        put_draw(g, UI_DRAW_IMAGES, i_start, i_count);
        put_draw(g, UI_DRAW_STROKES, s_start, s_count);
        put_draw(g, UI_DRAW_GLYPHS, g_start, g_count);
        return;
    }
    uint32_t qi = q_start, qe = q_start + q_count;
    uint32_t ti = t_start, te = t_start + t_count;
    uint32_t ii = i_start, ie = i_start + i_count;
    uint32_t si = s_start, se = s_start + s_count;
    for (uint32_t b = ui_band_mask_next(mask, 0u); b <= UI_MAX_DRAW_BAND; b = ui_band_mask_next(mask, b + 1u)) {
        uint32_t end = ui_quad_band_end(g->quads, qi, qe, b);
        put_draw(g, UI_DRAW_QUADS, qi, end - qi);
        qi = end;
        if (ti < te) {
            end = ui_tri_band_end(g->tris, ti, te, b);
            put_draw(g, UI_DRAW_TRIS, ti, end - ti);
            ti = end;
        }
        end = ui_image_band_end(g->imgs, ii, ie, b);
        put_draw(g, UI_DRAW_IMAGES, ii, end - ii);
        ii = end;
        if (si < se) {
            end = ui_stroke_band_end(s_src, si, se, b);
            put_draw(g, UI_DRAW_STROKES, si, end - si);
            si = end;
        }
        if (ui_band_mask_has(g_mask, b)) put_draw(g, UI_DRAW_GLYPHS, g_first[b], g_count_by_band[b]);
    }
}

static void run_draws(UiGpu *g, WGPURenderPassEncoder rp) {
    for (uint32_t i = 0u; i < g->draw_n; i++) {
        UiDraw w = g->draws[i];
        switch (w.kind) {
            case UI_DRAW_QUADS:   draw_quads(g, rp, w.first, w.count); break;
            case UI_DRAW_TRIS:    draw(rp, g->tri_pso, w.first, w.count); break;
            case UI_DRAW_IMAGES:  draw_images(g, rp, w.first, w.count); break;
            case UI_DRAW_STROKES: draw(rp, g->stroke_pso, w.first, w.count); break;
            default:              draw(rp, g->glyph_pso, w.first, w.count); break;
        }
    }
}

// Termy: leaves only the instances that reach one of the rectangles, moved together. Strokes stay
// where they are: they may still be the caller's.
static void keep_touched(UiGpu *g, const UiFrame *f, const UiRect *rects, uint32_t count) {
    uint32_t n[5] = { 0 }, out = 0u;
    const UiRect *at = f->bounds;
    for (uint32_t k = 0u; k < g->draw_n; k++) {
        UiDraw w = g->draws[k];
        if (w.kind == UI_DRAW_STROKES) { g->draws[out++] = w; at += w.count; continue; }
        uint32_t first = n[w.kind], to = first;
        for (uint32_t i = w.first; i < w.first + w.count; i++) {
            UiRect b = *at++;
            uint32_t j = 0u;
            while (j < count && ui_rect_empty(ui_rect_and(b, rects[j]))) j++;
            if (j == count) continue;
            switch (w.kind) {
                case UI_DRAW_QUADS:  g->quads[to++] = g->quads[i]; break;
                case UI_DRAW_TRIS:   g->tris[to++] = g->tris[i]; break;
                case UI_DRAW_IMAGES: g->imgs[to++] = g->imgs[i]; break;
                default:             g->glyphs[to++] = g->glyphs[i]; break;
            }
        }
        n[w.kind] = to;
        if (to > first) g->draws[out++] = (UiDraw){ w.kind, first, to - first };
    }
    g->draw_n = out;
}

// How far the draws reach into the instances of one kind.
static uint32_t drawn(const UiGpu *g, uint32_t kind) {
    uint32_t end = 0u;
    for (uint32_t i = 0u; i < g->draw_n; i++) if (g->draws[i].kind == kind && g->draws[i].first + g->draws[i].count > end) end = g->draws[i].first + g->draws[i].count;
    return end;
}

// The view this frame draws into: the offscreen target, or the swapchain's next texture. Retries
// once after reconfiguring when the swapchain reports Outdated or Lost.
static WGPUTextureView acquire(UiGpu *g, WGPUTexture *frame_tex) {
    *frame_tex = NULL;
    if (g->headless) return g->target_view;
    for (int attempt = 0; attempt < 2; attempt++) {
        WGPUSurfaceTexture st = WGPU_SURFACE_TEXTURE_INIT;
        wgpuSurfaceGetCurrentTexture(g->surface, &st);
        if (st.status == WGPUSurfaceGetCurrentTextureStatus_SuccessOptimal ||
            st.status == WGPUSurfaceGetCurrentTextureStatus_SuccessSuboptimal) {
            if (st.status == WGPUSurfaceGetCurrentTextureStatus_SuccessSuboptimal) g->surface_ok = false;
            if (!st.texture) return NULL;
            *frame_tex = st.texture;
            WGPUTextureViewDescriptor vd = WGPU_TEXTURE_VIEW_DESCRIPTOR_INIT;
            vd.format = g->view_fmt;
            vd.dimension = WGPUTextureViewDimension_2D;
            vd.mipLevelCount = 1;
            vd.arrayLayerCount = 1;
            return wgpuTextureCreateView(st.texture, &vd);
        }
        if (st.texture) wgpuTextureRelease(st.texture);
        if (st.status == WGPUSurfaceGetCurrentTextureStatus_Outdated ||
            st.status == WGPUSurfaceGetCurrentTextureStatus_Lost) {
            g->surface_ok = false;
            if (attempt == 0 && configure_targets(g)) continue;
        }
        return NULL;
    }
    return NULL;
}

static uint64_t present_elapsed_us(bool presented, uint64_t t0, uint64_t t1) {
    if (!presented) return 0uLL;
    uint64_t us = t1 > t0 ? (t1 - t0) / 1000uLL : 0uLL;
    return us > 0uLL ? us : 1uLL;
}

// Termy: UI_FRAME_TRACE=1 prints what each frame spent shaping, waiting for the swapchain and submitting.
static bool frame_trace(void) {
    static int on = -1;
    if (on < 0) { const char *v = getenv("UI_FRAME_TRACE"); on = v && v[0] == '1'; }
    return on == 1;
}

// Termy: draws and sends what changed, without the GPU.
static uint64_t paint_on_cpu(UiGpu *g, UiFrame *f, uint64_t trace0, uint32_t run_count) {
    uint64_t cpu0 = trace0 ? cpu_ns() : 0uLL, t0 = now_ns();
    bool fresh = false;
    uint32_t *px = g->headless ? g->target : ui_shm_begin(g->shm, g->px_w, g->px_h, g->transparent, &fresh);
    if (!px) {
        ui_damage_forget(&g->damage);
        return 0;
    }
    if (fresh || g->headless) ui_damage_forget(&g->damage);
    UiRect rects[UI_MAX_RECTS], all = { 0, 0, (int32_t)g->px_w, (int32_t)g->px_h };
    uint32_t changed = ui_damage_step(&g->damage, f, rects);
    if (changed == UI_NO_MEMORY) return 0;
    bool lost = atomic_exchange(&g->lost_pixels, false);
    if (changed) ui_cpu_paint(g->painter, f, px, g->px_w, rects, changed);
    if (!g->headless && (changed || lost)) {
        g->sent = lost ? ui_shm_end(g->shm, &all, 1u) : ui_shm_end(g->shm, rects, changed);
        if (!g->sent) return 0;
        boot_begin(g);
    }
    uint64_t t1 = now_ns();
    if (trace0) {
        static uint64_t last_cpu = 0uLL;
        uint64_t app = last_cpu ? cpu0 - last_cpu : 0uLL;
        last_cpu = cpu_ns();
        fprintf(stderr, "ui frame: shape_us=%llu paint_us=%llu runs=%u app_us=%llu rects=%u cpu\n", (unsigned long long)((t0 - trace0) / 1000u),
            (unsigned long long)((t1 - t0) / 1000u), run_count, (unsigned long long)(app / 1000u), changed);
    }
    return present_elapsed_us(true, t0, t1);
}

uint64_t ui_gpu_render_scene(
    UiGpu *g,
    const TriInst *tris, uint32_t tri_count,
    const QuadInst *quads, uint32_t quad_count,
    const TextRun *runs, uint32_t run_count,
    const uint8_t *text_bytes, uint64_t text_len,
    const StrokeInst *strokes, uint32_t stroke_count,
    const ImageInst *images, uint32_t image_count,
    const ClipRect *clips, uint32_t clip_count,
    float sidebar_w_pt
) {
    if (!g) return 0;
    if (g->cpu && atomic_load_explicit(&g->boot_state, memory_order_acquire) == BOOT_READY && !take_over(g)) return 0;
    if (!configure_targets(g)) return 0;
    g->sent = false;
    uint64_t trace0 = frame_trace() ? now_ns() : 0uLL;
    ui_text_begin_frame(g->text);
    if (g->text_epoch != ui_text_epoch(g->text)) ui_damage_forget(&g->damage);
    g->text_epoch = ui_text_epoch(g->text);

    uint32_t base_mask[UI_BAND_MASK_WORDS] = { 0 };
    uint32_t ov_mask[UI_BAND_MASK_WORDS] = { 0 };
    uint32_t base_max_band = 0u, ov_max_band = 0u;
    uint32_t prim_base_mask[UI_BAND_MASK_WORDS], prim_ov_mask[UI_BAND_MASK_WORDS];

    // Quads in two layers, the base window then the modal overlay, behind a sidebar backing where
    // the Mac would show its vibrancy view (band 0).
    uint32_t qn = 0u;
    if (isfinite(sidebar_w_pt) && sidebar_w_pt > 0.0f) {
        QuadInst bg;
        memset(&bg, 0, sizeof(bg));
        bg.rect = (blood_f32x4){ 0.0f, 0.0f, sidebar_w_pt, (float)g->height_pt };
        bg.fill = (blood_f16x4){ (_Float16)srgb_to_lin(24), (_Float16)srgb_to_lin(24), (_Float16)srgb_to_lin(26), (_Float16)1.0f };
        g->quads[qn++] = bg;
        ui_band_mask_set(base_mask, 0u);
    }
    // The frame's own clips take slots 0..fb_cn; the clips ui_text_shape appends for TextRuns
    // follow them, so neither overwrites the other.
    uint32_t fb_cn = clips ? (clip_count < MAX_CLIPS ? clip_count : MAX_CLIPS) : 0u;
    if (fb_cn > 0u) memcpy(g->clips, clips, (size_t)fb_cn * sizeof(ClipRect));

    uint32_t part_base_q = 0u, ov_q = 0u, base_q_max = 0u, ov_q_max = 0u;
    uint32_t q_cap = (MAX_QUADS > qn) ? (MAX_QUADS - qn) : 0u;
    ui_partition_quads_banded(quads, quad_count, fb_cn, g->quads + qn, q_cap,
        &part_base_q, &base_q_max, prim_base_mask, &ov_q, &ov_q_max, prim_ov_mask);
    uint32_t base_q = qn + part_base_q;
    qn = base_q + ov_q;
    ui_band_mask_or(base_mask, prim_base_mask);
    ui_band_mask_or(ov_mask, prim_ov_mask);
    if (base_q_max > base_max_band) base_max_band = base_q_max;
    if (ov_q_max > ov_max_band) ov_max_band = ov_q_max;

    uint32_t base_i = 0u, ov_i = 0u, base_i_max = 0u, ov_i_max = 0u;
    ui_partition_images_banded(images, image_count, fb_cn, g->imgs, MAX_IMAGE_INSTS,
        &base_i, &base_i_max, prim_base_mask, &ov_i, &ov_i_max, prim_ov_mask);
    uint32_t in_n = base_i + ov_i;
    ui_band_mask_or(base_mask, prim_base_mask);
    ui_band_mask_or(ov_mask, prim_ov_mask);
    if (base_i_max > base_max_band) base_max_band = base_i_max;
    if (ov_i_max > ov_max_band) ov_max_band = ov_i_max;

    // Partition canvas strokes into base layer and modal overlay (meta[2] & UI_STROKE_OVERLAY).
    // paint_live already emits base strokes before overlay strokes, each naming one of the frame's
    // clips, so when bands are also non-decreasing we upload directly; otherwise fall back to
    // ui_partition_strokes_banded into a lazily allocated split buffer.
    uint32_t sn = strokes ? (stroke_count < MAX_STROKES ? stroke_count : MAX_STROKES) : 0u;
    uint32_t base_s = 0u, ov_s = 0u, base_s_max = 0u, ov_s_max = 0u;
    bool strokes_sorted = true;
    if (sn > 0u) {
        strokes_sorted = strokes_direct_banded(strokes, sn, stroke_count, MAX_STROKES, fb_cn,
            &base_s, &base_s_max, prim_base_mask, &ov_s_max, prim_ov_mask);
        if (strokes_sorted) {
            ov_s = sn - base_s;
            ui_band_mask_or(base_mask, prim_base_mask);
            ui_band_mask_or(ov_mask, prim_ov_mask);
            if (base_s_max > base_max_band) base_max_band = base_s_max;
            if (ov_s_max > ov_max_band) ov_max_band = ov_s_max;
        } else {
            if (!g->strokes) g->strokes = calloc(MAX_STROKES, sizeof(StrokeInst));
            if (g->strokes) {
                ui_partition_strokes_banded(strokes, stroke_count, fb_cn, g->strokes, MAX_STROKES,
                    &base_s, &base_s_max, prim_base_mask, &ov_s, &ov_s_max, prim_ov_mask);
                sn = base_s + ov_s;
                ui_band_mask_or(base_mask, prim_base_mask);
                ui_band_mask_or(ov_mask, prim_ov_mask);
                if (base_s_max > base_max_band) base_max_band = base_s_max;
                if (ov_s_max > ov_max_band) ov_max_band = ov_s_max;
            } else {
                sn = 0u;
                base_s = 0u;
                ov_s = 0u;
            }
        }
    }

    uint32_t tn = 0u, base_t = 0u, ov_t = 0u, base_t_max = 0u, ov_t_max = 0u;
    if (tris && tri_count > 0u) {
        if (!g->tris) g->tris = calloc(MAX_TRIS, sizeof(TriInst));
        if (!g->tris) return 0;
        ui_partition_tris_banded(tris, tri_count, fb_cn, g->tris, MAX_TRIS,
            &base_t, &base_t_max, prim_base_mask, &ov_t, &ov_t_max, prim_ov_mask);
        tn = base_t + ov_t;
        ui_band_mask_or(base_mask, prim_base_mask);
        ui_band_mask_or(ov_mask, prim_ov_mask);
        if (base_t_max > base_max_band) base_max_band = base_t_max;
        if (ov_t_max > ov_max_band) ov_max_band = ov_t_max;
    }

    uint32_t base_g_mask[UI_BAND_MASK_WORDS] = { 0 };
    uint32_t ov_g_mask[UI_BAND_MASK_WORDS] = { 0 };
    if (runs && run_count > 0u && text_bytes) {
        for (uint32_t i = 0u; i < run_count; i++) {
            const TextRun *tr = &runs[i];
            uint32_t b = ui_run_band(tr);
            if ((tr->align & UI_RUN_OVERLAY) != 0u) {
                ui_band_mask_set(ov_g_mask, b);
                if (b > ov_max_band) ov_max_band = b;
            } else {
                ui_band_mask_set(base_g_mask, b);
                if (b > base_max_band) base_max_band = b;
            }
        }
        ui_band_mask_or(base_mask, base_g_mask);
        ui_band_mask_or(ov_mask, ov_g_mask);
    }

    uint32_t cn = fb_cn;
    uint32_t base_g_first[UI_MAX_DRAW_BAND + 1u];
    uint32_t base_g_count[UI_MAX_DRAW_BAND + 1u];
    uint32_t ov_g_first[UI_MAX_DRAW_BAND + 1u];
    uint32_t ov_g_count[UI_MAX_DRAW_BAND + 1u];
    uint32_t base_g = shape_layer_glyphs(g->text, runs, run_count, text_bytes, text_len, false,
        g->glyphs, 0u, g->clips, &cn, fb_cn, base_max_band, base_g_mask,
        base_max_band ? base_g_first : NULL, base_max_band ? base_g_count : NULL);
    uint32_t ov_g = shape_layer_glyphs(g->text, runs, run_count, text_bytes, text_len, true,
        g->glyphs, base_g, g->clips, &cn, fb_cn, ov_max_band, ov_g_mask,
        ov_max_band ? ov_g_first : NULL, ov_max_band ? ov_g_count : NULL);
    const StrokeInst *s_src = strokes_sorted ? strokes : g->strokes;
    g->draw_n = 0u;
    put_layer(g, 0u, base_q, 0u, base_t, 0u, base_i, s_src, 0u, base_s, 0u, base_g,
        base_max_band, base_mask, base_g_mask,
        base_max_band ? base_g_first : NULL, base_max_band ? base_g_count : NULL);
    put_layer(g, base_q, ov_q, base_t, ov_t, base_i, ov_i, s_src, base_s, ov_s, base_g, ov_g,
        ov_max_band, ov_mask, ov_g_mask,
        ov_max_band ? ov_g_first : NULL, ov_max_band ? ov_g_count : NULL);

    // Termy: what changed since the last frame. Nothing may have, and then nothing is drawn or sent.
    UiFrame frame = {
        .quads = g->quads, .tris = g->tris, .images = g->imgs, .strokes = s_src, .glyphs = g->glyphs, .clips = g->clips,
        .clip_count = cn, .draws = g->draws, .draw_count = g->draw_n, .pixels = g->pixels, .pixel_count = MAX_IMAGES + UI_MAX_EXTERNAL,
        .atlas = ui_text_atlas(g->text), .color_atlas = ui_text_color_atlas(g->text), .scale = g->scale,
        .px_w = g->px_w, .px_h = g->px_h, .transparent = g->transparent,
    };
    if (g->cpu) return paint_on_cpu(g, &frame, trace0, run_count);
    if (g->headless) ui_damage_forget(&g->damage);
    UiRect rects[UI_MAX_RECTS], all = { 0, 0, (int32_t)g->px_w, (int32_t)g->px_h };
    uint32_t changed = ui_damage_step(&g->damage, &frame, rects);
    if (changed == UI_NO_MEMORY) changed = 1u, rects[0] = all;
    bool lost = atomic_exchange(&g->lost_pixels, false);
    if (changed == 0u && !lost) return 1u;
    uint64_t area = 0u;
    for (uint32_t i = 0u; i < changed; i++) area += (uint64_t)(rects[i].x1 - rects[i].x0) * (uint64_t)(rects[i].y1 - rects[i].y0);
    // A frame that changed most of the window is drawn straight into the swapchain, and the kept one
    // falls behind: the next small change draws all of it once.
    bool most = area * 5u > (uint64_t)g->px_w * g->px_h * 3u;
    bool keep = !g->headless && g->keep_view && !most && (changed != 0u || g->kept);
    bool whole = !keep || !g->kept;
    g->kept = keep;
    if (whole) changed = 1u, rects[0] = all;
    else keep_touched(g, &frame, rects, changed);
    base_q = drawn(g, UI_DRAW_QUADS);
    uint32_t upload_cn = cn;
    if (cn < g->prev_clip_count) {
        memset(g->clips + cn, 0, (size_t)(g->prev_clip_count - cn) * sizeof(ClipRect));
        upload_cn = g->prev_clip_count;
    }

    uint64_t cpu0 = trace0 ? cpu_ns() : 0uLL;
    uint64_t t0 = now_ns();
    WGPUTexture frame_tex = NULL;
    WGPUTextureView view = acquire(g, &frame_tex);
    uint64_t trace1 = trace0 ? now_ns() : 0uLL;
    if (!view) {
        if (frame_tex) wgpuTextureRelease(frame_tex);
        ui_damage_forget(&g->damage);
        return 0;
    }

    WGPUCommandEncoder enc = wgpuDeviceCreateCommandEncoder(g->device, NULL);
    if (!enc) {
        if (!g->headless) { wgpuTextureViewRelease(view); wgpuTextureRelease(frame_tex); }
        return 0;
    }
    uint32_t dy0 = 0, dy1 = 0;
    if (ui_text_take_dirty(g->text, &dy0, &dy1)) {
        WGPUTexelCopyTextureInfo dst = WGPU_TEXEL_COPY_TEXTURE_INFO_INIT;
        dst.texture = g->atlas_tex;
        dst.origin = (WGPUOrigin3D){ 0, dy0, 0 };
        WGPUTexelCopyBufferLayout lay = WGPU_TEXEL_COPY_BUFFER_LAYOUT_INIT;
        lay.bytesPerRow = UI_ATLAS_DIM;
        lay.rowsPerImage = dy1 - dy0;
        WGPUExtent3D ext = { UI_ATLAS_DIM, dy1 - dy0, 1 };
        wgpuQueueWriteTexture(g->queue, &dst, ui_text_atlas(g->text) + (size_t)dy0 * UI_ATLAS_DIM, (size_t)(dy1 - dy0) * UI_ATLAS_DIM, &lay, &ext);
    }
    const uint8_t *color_px = ui_text_take_color(g->text, &dy0, &dy1);
    if (color_px) {
        WGPUTexelCopyTextureInfo dst = WGPU_TEXEL_COPY_TEXTURE_INFO_INIT;
        dst.texture = g->color_tex;
        dst.origin = (WGPUOrigin3D){ 0, dy0, 0 };
        WGPUTexelCopyBufferLayout lay = WGPU_TEXEL_COPY_BUFFER_LAYOUT_INIT;
        lay.bytesPerRow = UI_COLOR_ATLAS_DIM * 4u;
        lay.rowsPerImage = dy1 - dy0;
        WGPUExtent3D ext = { UI_COLOR_ATLAS_DIM, dy1 - dy0, 1 };
        wgpuQueueWriteTexture(g->queue, &dst, color_px + (size_t)dy0 * UI_COLOR_ATLAS_DIM * 4u, (size_t)(dy1 - dy0) * UI_COLOR_ATLAS_DIM * 4u, &lay, &ext);
    }
    FrameUniforms u = { .viewport_pt = { (float)g->width_pt, (float)g->height_pt }, .scale = g->scale, .frame_ix = g->frame_ix++ };
    wgpuQueueWriteBuffer(g->queue, g->uni_buf, 0, &u, sizeof(u));
    qn = base_q;
    in_n = drawn(g, UI_DRAW_IMAGES);
    tn = drawn(g, UI_DRAW_TRIS);
    uint32_t gn = drawn(g, UI_DRAW_GLYPHS);
    // Termy: two boxes over everything put a rectangle back to the clear colour: a hole, and on an
    // opaque window the backing.
    uint32_t blank = qn, blanks = whole || qn + 2u > MAX_QUADS ? 0u : g->transparent ? 1u : 2u;
    for (uint32_t i = 0u; i < blanks; i++) {
        QuadInst *b = &g->quads[qn++];
        memset(b, 0, sizeof(*b));
        b->rect = (blood_f32x4){ -8.0f, -8.0f, (float)g->width_pt + 16.0f, (float)g->height_pt + 16.0f };
        b->kind = i == 0u ? 1u : 0u;
        b->fill = (blood_f16x4){ (_Float16)srgb_to_lin(22), (_Float16)srgb_to_lin(22), (_Float16)srgb_to_lin(24), (_Float16)1.0f };
    }
    if (tn) wgpuQueueWriteBuffer(g->queue, g->tri_buf, 0, g->tris, (size_t)tn * sizeof(TriInst));
    if (qn) wgpuQueueWriteBuffer(g->queue, g->quad_buf, 0, g->quads, (size_t)qn * sizeof(QuadInst));
    if (in_n) wgpuQueueWriteBuffer(g->queue, g->image_buf, 0, g->imgs, (size_t)in_n * sizeof(ImageInst));
    if (sn) {
        if (strokes_sorted) {
            wgpuQueueWriteBuffer(g->queue, g->stroke_buf, 0, strokes, (size_t)sn * sizeof(StrokeInst));
        } else {
            wgpuQueueWriteBuffer(g->queue, g->stroke_buf, 0, g->strokes, (size_t)sn * sizeof(StrokeInst));
        }
    }
    if (gn) wgpuQueueWriteBuffer(g->queue, g->glyph_buf, 0, g->glyphs, (size_t)gn * sizeof(GlyphInst));
    if (upload_cn) wgpuQueueWriteBuffer(g->queue, g->clip_buf, 0, g->clips, (size_t)upload_cn * sizeof(ClipRect));
    g->prev_clip_count = cn;

    // The opaque backing the Mac window keeps behind its content (sRGB 22, 22, 24).
    WGPURenderPassColorAttachment ca = WGPU_RENDER_PASS_COLOR_ATTACHMENT_INIT;
    ca.view = keep ? g->keep_view : view;
    ca.loadOp = whole ? WGPULoadOp_Clear : WGPULoadOp_Load;
    ca.storeOp = WGPUStoreOp_Store;
    ca.clearValue = g->post_next || g->transparent ? (WGPUColor){0} : (WGPUColor){ 22.0 / 255.0, 22.0 / 255.0, 24.0 / 255.0, 1.0 };
    WGPURenderPassDescriptor rpd = WGPU_RENDER_PASS_DESCRIPTOR_INIT;
    rpd.colorAttachmentCount = 1;
    rpd.colorAttachments = &ca;
    // With nothing changed the display only wants its pixels back.
    WGPURenderPassEncoder rp = changed ? wgpuCommandEncoderBeginRenderPass(enc, &rpd) : NULL;
    if (changed && !rp) {
        wgpuCommandEncoderRelease(enc);
        if (!g->headless) { wgpuTextureViewRelease(view); wgpuTextureRelease(frame_tex); }
        return 0;
    }
    if (rp) wgpuRenderPassEncoderSetBindGroup(rp, 0, g->frame_bg, 0, NULL);
    for (uint32_t i = 0u; i < changed; i++) {
        if (!whole) {
            UiRect r = rects[i];
            wgpuRenderPassEncoderSetScissorRect(rp, (uint32_t)r.x0, (uint32_t)r.y0, (uint32_t)(r.x1 - r.x0), (uint32_t)(r.y1 - r.y0));
            draw_quads(g, rp, blank, blanks);
        }
        run_draws(g, rp);
    }
    if (rp) {
        wgpuRenderPassEncoderEnd(rp);
        wgpuRenderPassEncoderRelease(rp);
    }
    if (keep) {
        WGPUTexelCopyTextureInfo from = WGPU_TEXEL_COPY_TEXTURE_INFO_INIT, to = WGPU_TEXEL_COPY_TEXTURE_INFO_INIT;
        from.texture = g->keep_tex;
        to.texture = frame_tex;
        WGPUExtent3D ext = { g->px_w, g->px_h, 1 };
        wgpuCommandEncoderCopyTextureToTexture(enc, &from, &to, &ext);
    }
    if (g->post_next) {
        UiLinuxPostPass fn = g->post_next;
        void *ctx = g->post_ctx;
        g->post_next = NULL;
        g->post_ctx = NULL;
        fn(ctx, g->device, enc, g->target_tex, g->px_w, g->px_h);
    }
    WGPUCommandBuffer cb = wgpuCommandEncoderFinish(enc, NULL);
    wgpuCommandEncoderRelease(enc);
    if (!cb) {
        if (!g->headless) { wgpuTextureViewRelease(view); wgpuTextureRelease(frame_tex); }
        return 0;
    }
    wgpuQueueSubmit(g->queue, 1, &cb);
    wgpuCommandBufferRelease(cb);
    bool presented = true;
    if (!g->headless) {
        presented = wgpuSurfacePresent(g->surface) == WGPUStatus_Success;
        if (!presented) g->surface_ok = false;
        g->sent = presented;
        // The display has the GPU's frame: the CPU's pixels can go.
        ui_shm_destroy(g->shm);
        g->shm = NULL;
        wgpuTextureViewRelease(view);
        wgpuTextureRelease(frame_tex);
    }
    uint64_t t1 = now_ns();
    wgpuDevicePoll(g->device, g->headless, NULL);
    if (trace0) {
        // app_us: CPU this thread spent from the last present to this one's swapchain wait, which is
        // everything but the driver: state, view, layout, encoding and shaping.
        static uint64_t last_cpu = 0uLL;
        uint64_t app = last_cpu ? cpu0 - last_cpu : 0uLL;
        last_cpu = cpu_ns();
        fprintf(stderr, "ui frame: shape_us=%llu acquire_us=%llu submit_us=%llu quads=%u runs=%u glyphs=%u app_us=%llu rects=%u\n",
            (unsigned long long)((t0 - trace0) / 1000u), (unsigned long long)((trace1 - t0) / 1000u),
            (unsigned long long)((t1 - trace1) / 1000u), qn, run_count, gn, (unsigned long long)(app / 1000u), changed);
    }
    return present_elapsed_us(presented, t0, t1);
}

// PNG writing without a PNG library: rows filtered Sub (1), wrapped in single-block fixed-Huffman
// deflate (falling back to stored blocks when incompressible), so the bytes need no external zlib.
static uint32_t crc32_of(uint32_t crc, const uint8_t *p, size_t n) {
    crc = ~crc;
    for (size_t i = 0; i < n; i++) {
        crc ^= p[i];
        for (int k = 0; k < 8; k++) crc = (crc >> 1) ^ (0xEDB88320u & (0u - (crc & 1u)));
    }
    return ~crc;
}

static void put_be32(uint8_t *p, uint32_t v) {
    p[0] = (uint8_t)(v >> 24); p[1] = (uint8_t)(v >> 16); p[2] = (uint8_t)(v >> 8); p[3] = (uint8_t)v;
}

static bool write_chunk(FILE *fp, const char *type, const uint8_t *data, uint32_t len) {
    uint8_t head[8];
    put_be32(head, len);
    memcpy(head + 4, type, 4);
    uint32_t crc = crc32_of(crc32_of(0, head + 4, 4), data, len);
    uint8_t tail[4];
    put_be32(tail, crc);
    return fwrite(head, 1, 8, fp) == 8 && (len == 0 || fwrite(data, 1, len, fp) == len) && fwrite(tail, 1, 4, fp) == 4;
}

typedef struct {
    uint8_t *out;
    size_t   cap;
    size_t   len;
    uint32_t bits;
    uint32_t nbits;
    bool     full;
} PngBitW;

static void png_bw_put(PngBitW *bw, uint32_t val, uint32_t n) {
    if (bw->full) return;
    bw->bits |= val << bw->nbits;
    bw->nbits += n;
    while (bw->nbits >= 8u) {
        if (bw->len >= bw->cap) { bw->full = true; bw->nbits = 0u; bw->bits = 0u; return; }
        bw->out[bw->len++] = (uint8_t)bw->bits;
        bw->bits >>= 8u;
        bw->nbits -= 8u;
    }
}

static void png_bw_huff(PngBitW *bw, uint32_t code, uint32_t n) {
    uint32_t rev = 0u;
    for (uint32_t i = 0u; i < n; i++) rev = (rev << 1u) | ((code >> i) & 1u);
    png_bw_put(bw, rev, n);
}

static void png_bw_sym(PngBitW *bw, uint32_t sym) {
    if (sym <= 143u)      png_bw_huff(bw, 0x30u + sym, 8u);
    else if (sym <= 255u) png_bw_huff(bw, 0x190u + (sym - 144u), 9u);
    else if (sym <= 279u) png_bw_huff(bw, sym - 256u, 7u);
    else                  png_bw_huff(bw, 0xC0u + (sym - 280u), 8u);
}

static uint32_t adler32_of(const uint8_t *p, size_t n) {
    uint32_t a = 1u, b = 0u;
    size_t i = 0u;
    while (i < n) {
        size_t chunk = n - i;
        if (chunk > 5552u) chunk = 5552u;
        for (size_t k = 0u; k < chunk; k++) { a += p[i + k]; b += a; }
        a %= 65521u;
        b %= 65521u;
        i += chunk;
    }
    return (b << 16u) | a;
}

// Single-block RFC 1950/1951 fixed-Huffman LZ77 deflate; keeps zero extra shared-library deps
// (no libz/libpng link entry). Returns 0 if cap is reached or hash allocation fails.
static size_t zlib_deflate_fixed(const uint8_t *src, size_t n, uint8_t *out, size_t cap, uint32_t adler) {
    static const uint16_t lbase[29] = {
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31,
        35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258
    };
    static const uint8_t lext[29] = {
        0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2,
        3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0
    };
    static const uint16_t dbase[30] = {
        1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193,
        257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577
    };
    static const uint8_t dext[30] = {
        0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6,
        7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13
    };
    enum { HASH_BITS = 14, HASH_SIZE = 1 << HASH_BITS, HASH_MASK = HASH_SIZE - 1 };
    if (cap < 10u) return 0u;
    uint32_t *ht = calloc((size_t)HASH_SIZE, sizeof(uint32_t));
    if (!ht) return 0u;
    out[0] = 0x78u;
    out[1] = 0x01u;
    PngBitW bw = { .out = out + 2, .cap = cap - 6u };
    png_bw_put(&bw, 3u, 3u); // BFINAL=1, BTYPE=01 (fixed Huffman)
    size_t i = 0u;
    while (i < n && !bw.full) {
        size_t best_len = 0u, best_dist = 0u;
        if (i + 3u <= n) {
            uint32_t h = ((uint32_t)src[i] << 16u) | ((uint32_t)src[i + 1u] << 8u) | src[i + 2u];
            h = (h * 0x1E35A7BDu) >> (32u - HASH_BITS);
            uint32_t prev1 = ht[h & HASH_MASK];
            ht[h & HASH_MASK] = (uint32_t)(i + 1u); // 1-based so 0 marks empty; n <= 0x7FFFFFFF
            if (prev1 > 0u) {
                size_t p = (size_t)(prev1 - 1u);
                size_t dist = i - p;
                if (dist >= 1u && dist <= 32768u &&
                    src[p] == src[i] && src[p + 1u] == src[i + 1u] && src[p + 2u] == src[i + 2u]) {
                    size_t lim = n - i;
                    if (lim > 258u) lim = 258u;
                    size_t ml = 3u;
                    while (ml < lim && src[p + ml] == src[i + ml]) ml++;
                    best_len = ml;
                    best_dist = dist;
                }
            }
        }
        if (best_len >= 3u) {
            uint32_t li = 0u;
            while (li < 28u && best_len >= (size_t)lbase[li + 1u]) li++;
            png_bw_sym(&bw, 257u + li);
            if (lext[li]) png_bw_put(&bw, (uint32_t)(best_len - lbase[li]), lext[li]);
            uint32_t di = 0u;
            while (di < 29u && best_dist >= (size_t)dbase[di + 1u]) di++;
            png_bw_huff(&bw, di, 5u);
            if (dext[di]) png_bw_put(&bw, (uint32_t)(best_dist - dbase[di]), dext[di]);
            i += best_len;
        } else {
            png_bw_sym(&bw, src[i++]);
        }
    }
    free(ht);
    png_bw_sym(&bw, 256u);
    if (bw.nbits > 0u) png_bw_put(&bw, 0u, 8u - bw.nbits);
    if (bw.full) return 0u;
    size_t total = 2u + bw.len;
    put_be32(out + total, adler);
    return total + 4u;
}

static bool write_png(const char *path, const uint8_t *rgba, uint32_t w, uint32_t h) {
    if (!path || !rgba || w == 0u || h == 0u || (size_t)w > (SIZE_MAX - 1u) / 4u) return false;
    size_t bpr = (size_t)w * 4u;
    size_t row = bpr + 1u;
    if ((size_t)h > SIZE_MAX / row) return false;
    size_t raw_len = row * (size_t)h;
    if (raw_len > 0x7FFFFFFFu) return false;
    size_t blocks = (raw_len + 65534u) / 65535u;
    size_t z_cap = 2u + raw_len + blocks * 5u + 4u;
    if (z_cap > 0x7FFFFFFFu) return false;
    uint8_t *raw = malloc(raw_len);
    uint8_t *z = malloc(z_cap);
    if (!raw || !z) { free(raw); free(z); return false; }
    // PNG Sub filter (1): turns flat UI fills and horizontal gradients into zero runs.
    for (uint32_t y = 0u; y < h; y++) {
        uint8_t *dst = raw + (size_t)y * row;
        const uint8_t *src = rgba + (size_t)y * bpr;
        dst[0] = 1u;
        for (size_t x = 0u; x < bpr; x++) {
            dst[1u + x] = (uint8_t)(src[x] - (x >= 4u ? src[x - 4u] : 0u));
        }
    }
    uint32_t adler = adler32_of(raw, raw_len);
    size_t o = zlib_deflate_fixed(raw, raw_len, z, z_cap, adler);
    if (o == 0u) {
        z[0] = 0x78u;
        z[1] = 0x01u;
        o = 2u;
        size_t left = raw_len, pos = 0u;
        while (left > 0u) {
            uint16_t n = (uint16_t)(left > 65535u ? 65535u : left);
            z[o++] = left <= 65535u ? 1u : 0u;
            uint16_t nn = (uint16_t)~n;
            z[o++] = (uint8_t)n; z[o++] = (uint8_t)(n >> 8u);
            z[o++] = (uint8_t)nn; z[o++] = (uint8_t)(nn >> 8u);
            memcpy(z + o, raw + pos, n);
            o += n;
            pos += n;
            left -= n;
        }
        put_be32(z + o, adler);
        o += 4u;
    }
    free(raw);
    FILE *fp = fopen(path, "wb");
    bool ok = fp != NULL;
    if (ok) {
        static const uint8_t sig[8] = { 0x89, 'P', 'N', 'G', '\r', '\n', 0x1A, '\n' };
        uint8_t ihdr[13];
        put_be32(ihdr, w);
        put_be32(ihdr + 4, h);
        ihdr[8] = 8; ihdr[9] = 6; ihdr[10] = 0; ihdr[11] = 0; ihdr[12] = 0;
        static const uint8_t srgb_intent[1] = { 0 }; // Perceptual sRGB
        ok = fwrite(sig, 1, 8, fp) == 8 && write_chunk(fp, "IHDR", ihdr, 13) &&
             write_chunk(fp, "sRGB", srgb_intent, 1) &&
             write_chunk(fp, "IDAT", z, (uint32_t)o) && write_chunk(fp, "IEND", NULL, 0);
        ok = fclose(fp) == 0 && ok;
    }
    free(z);
    return ok;
}

UiText *ui_gpu_text(UiGpu *g) {
    return g ? g->text : NULL;
}

static void drop_readback_buf(UiGpu *g) {
    if (g->readback_buf) {
        wgpuBufferRelease(g->readback_buf);
        g->readback_buf = NULL;
    }
    g->readback_cap = 0uLL;
}

uint64_t ui_gpu_read_pixels(UiGpu *g, uint8_t *dst, uint64_t dst_cap) {
    if (!g || !g->headless || !(g->target_tex || g->target) || g->px_w == 0 || g->px_h == 0) return 0uLL;
    if (dst_cap == 0uLL) {
        return ((uint64_t)g->px_w << 32) | (uint64_t)g->px_h;
    }
    if (!dst) return 0uLL;
    uint64_t tight_bpr = (uint64_t)g->px_w * 4uLL;
    if ((uint64_t)g->px_h > UINT64_MAX / tight_bpr) return 0uLL;
    uint64_t tight_total = tight_bpr * (uint64_t)g->px_h;
    if (dst_cap < tight_total || tight_total > (uint64_t)SIZE_MAX) return 0uLL;
    if (g->cpu) {
        memcpy(dst, g->target, (size_t)tight_total);
        return tight_total;
    }

    uint32_t bpr = ((g->px_w * 4u + 255u) / 256u) * 256u;
    uint64_t stage_total = (uint64_t)bpr * (uint64_t)g->px_h;
    if (stage_total > (uint64_t)SIZE_MAX) return 0uLL;
    if (!g->readback_buf || g->readback_cap < stage_total) {
        drop_readback_buf(g);
        WGPUBufferDescriptor bd = WGPU_BUFFER_DESCRIPTOR_INIT;
        bd.usage = WGPUBufferUsage_CopyDst | WGPUBufferUsage_MapRead;
        bd.size = stage_total;
        g->readback_buf = wgpuDeviceCreateBuffer(g->device, &bd);
        if (!g->readback_buf) return 0uLL;
        g->readback_cap = stage_total;
    }

    WGPUCommandEncoder enc = wgpuDeviceCreateCommandEncoder(g->device, NULL);
    if (!enc) { drop_readback_buf(g); return 0uLL; }
    WGPUTexelCopyTextureInfo src = WGPU_TEXEL_COPY_TEXTURE_INFO_INIT;
    src.texture = g->target_tex;
    WGPUTexelCopyBufferInfo cpy = WGPU_TEXEL_COPY_BUFFER_INFO_INIT;
    cpy.buffer = g->readback_buf;
    cpy.layout.bytesPerRow = bpr;
    cpy.layout.rowsPerImage = g->px_h;
    WGPUExtent3D ext = { g->px_w, g->px_h, 1 };
    wgpuCommandEncoderCopyTextureToBuffer(enc, &src, &cpy, &ext);
    WGPUCommandBuffer cb = wgpuCommandEncoderFinish(enc, NULL);
    wgpuCommandEncoderRelease(enc);
    if (!cb) { drop_readback_buf(g); return 0uLL; }
    wgpuQueueSubmit(g->queue, 1, &cb);
    wgpuCommandBufferRelease(cb);

    MapWait *mw = calloc(1, sizeof(*mw));
    if (!mw) { drop_readback_buf(g); return 0uLL; }
    atomic_init(&mw->refs, 2u);
    atomic_init(&mw->done, false);
    mw->buf = g->readback_buf;
    WGPUBufferMapCallbackInfo mci = WGPU_BUFFER_MAP_CALLBACK_INFO_INIT;
    mci.mode = WGPUCallbackMode_AllowSpontaneous;
    mci.callback = on_map;
    mci.userdata1 = mw;
    wgpuBufferMapAsync(g->readback_buf, WGPUMapMode_Read, 0, (size_t)stage_total, mci);
    wgpuDevicePoll(g->device, true, NULL);
    for (int i = 0; i < 64 && !atomic_load_explicit(&mw->done, memory_order_acquire); i++) {
        wgpuInstanceProcessEvents(g->instance);
        if (!atomic_load_explicit(&mw->done, memory_order_acquire)) {
            wgpuDevicePoll(g->device, true, NULL);
        }
    }
    if (!atomic_load_explicit(&mw->done, memory_order_acquire)) {
        // Timed out with map still pending: detach readback_buf into mw so the late callback
        // unmaps (if mapped) and releases it safely without UAF or poisoning future readbacks.
        g->readback_buf = NULL;
        g->readback_cap = 0uLL;
        map_wait_release(mw);
        return 0uLL;
    }
    WGPUMapAsyncStatus map_st = mw->status;
    mw->buf = NULL; // caller retains ownership of g->readback_buf
    map_wait_release(mw);
    if (map_st != WGPUMapAsyncStatus_Success) {
        drop_readback_buf(g);
        return 0uLL;
    }

    const uint8_t *mapped = wgpuBufferGetConstMappedRange(g->readback_buf, 0, (size_t)stage_total);
    if (!mapped) {
        wgpuBufferUnmap(g->readback_buf);
        drop_readback_buf(g);
        return 0uLL;
    }

    bool bgra = g->view_fmt == WGPUTextureFormat_BGRA8Unorm;
    if (bgra && (uint64_t)bpr == tight_bpr) {
        memcpy(dst, mapped, (size_t)tight_total);
    } else if (bgra) {
        for (uint32_t y = 0; y < g->px_h; y++) {
            memcpy(dst + (size_t)y * (size_t)tight_bpr, mapped + (size_t)y * bpr, (size_t)tight_bpr);
        }
    } else {
        for (uint32_t y = 0; y < g->px_h; y++) {
            const uint8_t *srow = mapped + (size_t)y * bpr;
            uint8_t *drow = dst + (size_t)y * (size_t)tight_bpr;
            for (uint32_t x = 0; x < g->px_w; x++) {
                const uint8_t *sp = srow + (size_t)x * 4u;
                uint8_t *dp = drow + (size_t)x * 4u;
                dp[0] = sp[2]; dp[1] = sp[1]; dp[2] = sp[0]; dp[3] = sp[3];
            }
        }
    }
    wgpuBufferUnmap(g->readback_buf);
    return tight_total;
}

bool ui_gpu_save_png(UiGpu *g, const char *path) {
    if (!g || !g->headless || !(g->target_tex || g->target) || !path || g->px_w == 0 || g->px_h == 0) return false;
    uint64_t tight_bpr = (uint64_t)g->px_w * 4uLL;
    if ((uint64_t)g->px_h > UINT64_MAX / tight_bpr) return false;
    uint64_t total = tight_bpr * (uint64_t)g->px_h;
    if (total > (uint64_t)SIZE_MAX) return false;
    uint8_t *px = malloc((size_t)total);
    if (!px) return false;
    if (ui_gpu_read_pixels(g, px, total) != total) {
        free(px);
        return false;
    }
    // Termy: BGRA, premultiplied in encoded sRGB, to the PNG's straight RGBA.
    for (size_t i = 0; i < (size_t)total; i += 4u) {
        uint32_t al = px[i + 3u];
        uint8_t bgr[3] = { px[i], px[i + 1u], px[i + 2u] };
        for (size_t c = 0; c < 3u; c++) {
            uint32_t v = al ? (bgr[2u - c] * 255u + al / 2u) / al : 0u;
            px[i + c] = (uint8_t)(v > 255u ? 255u : v);
        }
    }
    bool ok = write_png(path, px, g->px_w, g->px_h);
    free(px);
    return ok;
}

void ui_gpu_destroy(UiGpu *g) {
    if (!g) return;
    atomic_store(&g->boot_cancel, true);
    boot_join(g);
    close_gpu(g);
#if UI_LINUX_MEASURE_DIRECT_HB
    ui_measure_forget_text(g->text);
#endif
    ui_text_destroy(g->text);
    ui_shm_destroy(g->shm);
    ui_cpu_destroy(g->painter);
    ui_damage_free(&g->damage);
    for (uint32_t i = 0; i < MAX_IMAGES + UI_MAX_EXTERNAL; i++) free((void *)g->pixels[i].rgba);
    free(g->target);
    free(g->quads); free(g->glyphs); free(g->clips); free(g->tris); free(g->strokes); free(g->imgs);
    free(g);
}

#else
#include <errno.h>
#include <stdio.h>

UiGpu *ui_gpu_create(const UiSurface *surf, uint32_t width_pt, uint32_t height_pt, float scale) {
    (void)surf; (void)width_pt; (void)height_pt; (void)scale;
    fprintf(stderr, "ui linux: built without webgpu headers; wgpu renderer unavailable\n");
    errno = ENOSYS;
    return NULL;
}

void ui_gpu_on_ready(UiGpu *g, void (*wake)(void *), void *ctx) { (void)g; (void)wake; (void)ctx; }
bool ui_gpu_ready(UiGpu *g) { (void)g; return false; }
void ui_gpu_lost_pixels(UiGpu *g) { (void)g; }
bool ui_gpu_sent(const UiGpu *g) { (void)g; return false; }

void ui_gpu_resize(UiGpu *g, uint32_t width_pt, uint32_t height_pt, float scale) {
    (void)g; (void)width_pt; (void)height_pt; (void)scale;
}

uint64_t ui_gpu_render_scene(
    UiGpu *g,
    const TriInst *tris, uint32_t tri_count,
    const QuadInst *quads, uint32_t quad_count,
    const TextRun *runs, uint32_t run_count,
    const uint8_t *text_bytes, uint64_t text_len,
    const StrokeInst *strokes, uint32_t stroke_count,
    const ImageInst *images, uint32_t image_count,
    const ClipRect *clips, uint32_t clip_count,
    float sidebar_w_pt
) {
    (void)g; (void)quads; (void)quad_count; (void)runs; (void)run_count;
    (void)tris; (void)tri_count;
    (void)text_bytes; (void)text_len; (void)strokes; (void)stroke_count;
    (void)images; (void)image_count; (void)clips; (void)clip_count; (void)sidebar_w_pt;
    errno = ENOSYS;
    return 0;
}

bool ui_gpu_register_face(UiGpu *g, uint32_t face, const uint8_t *spec, uint64_t spec_len, uint32_t weight) {
    (void)g; (void)face; (void)spec; (void)spec_len; (void)weight;
    errno = ENOSYS;
    return false;
}

uint32_t ui_gpu_upload_image(UiGpu *g, uint32_t image, const uint8_t *rgba, uint64_t len, uint32_t w, uint32_t h) {
    (void)g; (void)image; (void)rgba; (void)len; (void)w; (void)h;
    errno = ENOSYS;
    return 0;
}

void ui_gpu_release_image(UiGpu *g, uint32_t image) {
    (void)g; (void)image;
}

UiText *ui_gpu_text(UiGpu *g) {
    (void)g;
    return NULL;
}

bool ui_gpu_save_png(UiGpu *g, const char *path) {
    (void)g; (void)path;
    errno = ENOSYS;
    return false;
}

bool ui_gpu_post_next(UiGpu *g, UiLinuxPostPass fn, void *ctx) {
    (void)g; (void)fn; (void)ctx;
    return false;
}
bool ui_gpu_can_be_transparent(const UiGpu *g) {
    (void)g;
    return false;
}
void ui_gpu_set_transparent(UiGpu *g, bool on) {
    (void)g; (void)on;
}
uint64_t ui_gpu_read_pixels(UiGpu *g, uint8_t *dst, uint64_t dst_cap) {
    (void)g; (void)dst; (void)dst_cap;
    errno = ENOSYS;
    return 0uLL;
}

void ui_gpu_destroy(UiGpu *g) {
    (void)g;
}
#endif

#if UI_LINUX_HAS_TEXT
#include <math.h>
#include <string.h>

// Matches ui.engine.size_pt_to_milli (pkg/ui/gpu/abi.blood) for finite sizes and ft_size_milli (text_linux.c); invalid/non-finite sizes return 0.
static uint16_t ui_linux_size_milli(float size_pt) {
    if (!(size_pt > 0.0f) || !isfinite(size_pt)) return 0u;
    if (size_pt >= 4095.9375f) return 65535u;
    long long sm = llround((double)size_pt * 16.0);
    if (sm < 1) sm = 1;
    return (uint16_t)sm;
}

// Matches get_font (text_linux.c) quarter-pixel sizing from size_milli.
static uint32_t ui_linux_px_q4(uint16_t size_milli, float sc) {
    float pt = (float)size_milli / 16.0f;
    if (pt < 6.0f) pt = 6.0f;
    float q4 = roundf(pt * sc * 4.0f);
    return q4 < 24.0f ? 24u : (q4 > 65535.0f ? 65535u : (uint32_t)q4);
}

static uint64_t ui_measure_fnv1a(const uint8_t *bytes, size_t len) {
    uint64_t hv = 14695981039346656037uLL;
    for (size_t i = 0; i < len; i++) {
        hv = (hv ^ bytes[i]) * 1099511628211uLL;
    }
    return hv == 0uLL ? 1uLL : hv;
}

#define MEASURE_WIDTH_CAP       1024u
#define MEASURE_WIDTH_MAX_BYTES 96u

typedef struct {
    const UiText *owner;
    uint64_t      hash;
    float         width_pt;
    uint32_t      px_q4;
    uint16_t      size_milli;
    uint8_t       face;
    uint8_t       len;
    bool          used;
    uint8_t       bytes[MEASURE_WIDTH_MAX_BYTES];
} MeasureWidthEntry;

#if UI_LINUX_MEASURE_DIRECT_HB
UI_LINUX_DEP_LIB("harfbuzz");
UI_LINUX_DEP_LIB("fontconfig");
UI_LINUX_DEP_LIB("freetype");
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <strings.h>
#include <fontconfig/fontconfig.h>
#include <ft2build.h>
#include FT_FREETYPE_H
#include <hb.h>
#include <hb-ft.h>

#define MEASURE_PATH_CAP  1024u
#define MEASURE_FONT_CAP  64u

typedef struct {
    char     path[MEASURE_PATH_CAP];
    uint64_t path_hash;
    int      face_ix;
    bool     set;
} MeasureFaceFile;

typedef struct {
    char       path[MEASURE_PATH_CAP];
    uint64_t   path_hash;
    int        face_ix;
    uint32_t   px_q4;
    FT_Face    ft;
    hb_font_t *hb;
    uint64_t   last_use;
    bool       used;
} MeasureSizedFont;

typedef struct {
    bool              inited;
    bool              failed;
    FT_Library        ft;
    hb_buffer_t      *buf;
    MeasureFaceFile   sys_faces[UI_FACE_USER];
    MeasureFaceFile   fallback;
    MeasureSizedFont  fonts[MEASURE_FONT_CAP];
    uint64_t          clock;
    MeasureWidthEntry widths[MEASURE_WIDTH_CAP];
} UiMeasureCtx;

static pthread_mutex_t g_measure_mu = PTHREAD_MUTEX_INITIALIZER;
static UiMeasureCtx    g_measure = { 0 };

static int ui_measure_fc_weight(uint32_t w) {
    if (w == UI_FACE_LIGHT) return FC_WEIGHT_LIGHT;
    return w == 0u ? FC_WEIGHT_REGULAR : (w == 1u ? FC_WEIGHT_MEDIUM : (w == 2u ? FC_WEIGHT_SEMIBOLD : FC_WEIGHT_BOLD));
}

static bool ui_measure_name_matches(FcPattern *m, const char *object, const char *want) {
    FcChar8 *got = NULL;
    for (int i = 0; FcPatternGetString(m, object, i, &got) == FcResultMatch; i++) {
        if (got && strcasecmp((const char *)got, want) == 0) return true;
    }
    return false;
}

static bool ui_measure_fc_find(const char *object, const char *name, int weight, bool exact, MeasureFaceFile *out) {
    FcPattern *pat = FcPatternCreate();
    if (!pat) return false;
    FcPatternAddString(pat, object, (const FcChar8 *)name);
    FcPatternAddInteger(pat, FC_WEIGHT, weight);
    FcConfigSubstitute(NULL, pat, FcMatchPattern);
    FcDefaultSubstitute(pat);
    FcResult res = FcResultNoMatch;
    FcPattern *m = FcFontMatch(NULL, pat, &res);
    bool ok = false;
    if (m) {
        FcChar8 *file = NULL;
        int fix = 0;
        if (FcPatternGetString(m, FC_FILE, 0, &file) == FcResultMatch && file &&
            (!exact || ui_measure_name_matches(m, object, name))) {
            if (FcPatternGetInteger(m, FC_INDEX, 0, &fix) != FcResultMatch) fix = 0;
            int nw = snprintf(out->path, sizeof(out->path), "%s", (const char *)file);
            if (nw > 0 && (size_t)nw < sizeof(out->path)) {
                out->path_hash = ui_measure_fnv1a((const uint8_t *)out->path, (size_t)nw);
                out->face_ix = fix;
                out->set = true;
                ok = true;
            }
        }
        FcPatternDestroy(m);
    }
    FcPatternDestroy(pat);
    return ok;
}

static bool ui_measure_resolve_spec(FT_Library ft, const char *name, size_t len, uint32_t weight, bool allow_alias, MeasureFaceFile *out) {
    memset(out, 0, sizeof(*out));
    if (memchr(name, '/', len) != NULL) {
        FT_Face probe = NULL;
        if (FT_New_Face(ft, name, 0, &probe) == 0) {
            FT_Done_Face(probe);
            if (len < sizeof(out->path)) {
                memcpy(out->path, name, len);
                out->path[len] = '\0';
                out->path_hash = ui_measure_fnv1a((const uint8_t *)out->path, len);
                out->face_ix = 0;
                out->set = true;
                return true;
            }
        }
        return false;
    }
    int fw = ui_measure_fc_weight(weight == UI_FACE_LIGHT ? UI_FACE_LIGHT : (weight > 3u ? 3u : weight));
    if (ui_measure_fc_find(FC_FAMILY, name, fw, true, out)) return true;
    if (ui_measure_fc_find(FC_POSTSCRIPT_NAME, name, fw, true, out)) return true;
    if (allow_alias) return ui_measure_fc_find(FC_FAMILY, name, fw, false, out);
    return false;
}

static bool ui_measure_ensure_init_locked(void) {
    if (g_measure.inited) return !g_measure.failed;
    g_measure.inited = true;
    g_measure.buf = hb_buffer_create();
    if (!hb_buffer_allocation_successful(g_measure.buf) || FT_Init_FreeType(&g_measure.ft) != 0 || !FcInit()) {
        if (g_measure.buf) { hb_buffer_destroy(g_measure.buf); g_measure.buf = NULL; }
        if (g_measure.ft) { FT_Done_FreeType(g_measure.ft); g_measure.ft = NULL; }
        g_measure.failed = true;
        return false;
    }
    for (uint32_t w = 0; w < 4u; w++) {
        ui_measure_fc_find(FC_FAMILY, "sans-serif", ui_measure_fc_weight(w), false, &g_measure.sys_faces[w]);
    }
    ui_measure_fc_find(FC_FAMILY, "monospace", FC_WEIGHT_REGULAR, false, &g_measure.sys_faces[UI_FACE_MONO]);
    ui_measure_fc_find(FC_FAMILY, "sans-serif", FC_WEIGHT_LIGHT, false, &g_measure.sys_faces[UI_FACE_LIGHT]);
    ui_measure_fc_find(FC_FAMILY, "monospace", FC_WEIGHT_REGULAR, false, &g_measure.sys_faces[UI_FACE_TABULAR_MONO]);
    if (!ui_measure_fc_find(FC_FAMILY, "DejaVu Sans", FC_WEIGHT_REGULAR, true, &g_measure.fallback) &&
        !ui_measure_fc_find(FC_FAMILY, "Noto Sans", FC_WEIGHT_REGULAR, true, &g_measure.fallback)) {
        g_measure.fallback = g_measure.sys_faces[0];
    }
    if (!g_measure.sys_faces[0].set) {
        g_measure.failed = true;
        return false;
    }
    return true;
}

static MeasureSizedFont *ui_measure_get_sized_locked(const MeasureFaceFile *ff, uint32_t px_q4) {
    if (!ff || !ff->set) return NULL;
    uint32_t free_ix = MEASURE_FONT_CAP;
    uint32_t cold = MEASURE_FONT_CAP;
    for (uint32_t i = 0; i < MEASURE_FONT_CAP; i++) {
        MeasureSizedFont *e = &g_measure.fonts[i];
        if (e->used && e->px_q4 == px_q4 && e->face_ix == ff->face_ix &&
            e->path_hash == ff->path_hash && strcmp(e->path, ff->path) == 0) {
            e->last_use = ++g_measure.clock;
            return e;
        }
        if (!e->used) {
            if (free_ix == MEASURE_FONT_CAP) free_ix = i;
        } else if (cold == MEASURE_FONT_CAP || e->last_use < g_measure.fonts[cold].last_use) {
            cold = i;
        }
    }
    MeasureSizedFont *slot = &g_measure.fonts[free_ix < MEASURE_FONT_CAP ? free_ix : cold];
    if (slot->used) {
        if (slot->hb) hb_font_destroy(slot->hb);
        if (slot->ft) FT_Done_Face(slot->ft);
        memset(slot, 0, sizeof(*slot));
    }
    FT_Face ft_face = NULL;
    if (FT_New_Face(g_measure.ft, ff->path, ff->face_ix, &ft_face) != 0) return NULL;
    if (FT_Set_Char_Size(ft_face, 0, (FT_F26Dot6)(px_q4 * 16u), 72, 72) != 0) {
        bool selected = false;
        if (ft_face->num_fixed_sizes > 0 && ft_face->available_sizes) {
            int best = 0;
            double want_px = (double)px_q4 * 0.25;
            double best_diff = fabs((double)ft_face->available_sizes[0].height - want_px);
            for (int si = 1; si < ft_face->num_fixed_sizes; si++) {
                double d = fabs((double)ft_face->available_sizes[si].height - want_px);
                if (d < best_diff) { best_diff = d; best = si; }
            }
            selected = FT_Select_Size(ft_face, best) == 0;
        }
        if (!selected) {
            FT_Done_Face(ft_face);
            return NULL;
        }
    }
    hb_font_t *hb = hb_ft_font_create_referenced(ft_face);
    if (!hb) {
        FT_Done_Face(ft_face);
        return NULL;
    }
    memcpy(slot->path, ff->path, sizeof(slot->path));
    slot->path_hash = ff->path_hash;
    slot->face_ix = ff->face_ix;
    slot->px_q4 = px_q4;
    slot->ft = ft_face;
    slot->hb = hb;
    slot->last_use = ++g_measure.clock;
    slot->used = true;
    return slot;
}

#if UI_LINUX_HAS_WGPU
static void ui_measure_clear_widths_for_locked(const UiText *t) {
    for (uint32_t i = 0; i < MEASURE_WIDTH_CAP; i++) {
        if (g_measure.widths[i].used && g_measure.widths[i].owner == t) {
            g_measure.widths[i].used = false;
        }
    }
}

static void ui_measure_forget_text(const UiText *t) {
    if (!t) return;
    pthread_mutex_lock(&g_measure_mu);
    ui_measure_clear_widths_for_locked(t);
    pthread_mutex_unlock(&g_measure_mu);
}
#endif

// Single-pass non-rasterizing HarfBuzz width measurement: never calls ui_text_shape or
// ui_text_begin_frame, so it never writes to or wipes the live glyph atlas.
float ui_text_measure(
    UiText *t, float scale, const uint8_t *text, uint64_t text_len,
    float size_pt, uint32_t weight, const uint8_t *family, uint64_t family_len
) {
    if (!t || !text || text_len == 0 || text_len > 1048576u || !isfinite(size_pt) || !(size_pt > 0.0f)) {
        return 0.0f;
    }
    float sc = (isfinite(scale) && scale >= 0.25f) ? scale : 1.0f;
    uint16_t size_milli = ui_linux_size_milli(size_pt);
    if (size_milli == 0u) return 0.0f;
    uint32_t px_q4 = ui_linux_px_q4(size_milli, sc);
    uint8_t face = (uint8_t)(weight < UI_FACE_SLOTS ? weight : 0u);
    bool custom_family = family != NULL && family_len > 0 && family_len < MEASURE_PATH_CAP &&
                         memchr(family, 0, (size_t)family_len) == NULL;

    uint64_t wh = 0uLL;
    uint32_t wslot = 0u;
    bool cacheable = !custom_family && text_len <= MEASURE_WIDTH_MAX_BYTES;
    if (cacheable) {
        wh = ui_measure_fnv1a(text, (size_t)text_len);
        wh = (wh ^ (uint64_t)(uintptr_t)t) * 1099511628211uLL;
        wh = (wh ^ px_q4) * 1099511628211uLL;
        wh = (wh ^ size_milli) * 1099511628211uLL;
        wh = (wh ^ face) * 1099511628211uLL;
        if (wh == 0uLL) wh = 1uLL;
        wslot = (uint32_t)(wh ^ (wh >> 32)) & (MEASURE_WIDTH_CAP - 1u);
    }

    pthread_mutex_lock(&g_measure_mu);
    if (cacheable) {
        const MeasureWidthEntry *we = &g_measure.widths[wslot];
        if (we->used && we->owner == t && we->hash == wh && we->px_q4 == px_q4 &&
            we->size_milli == size_milli && we->face == face && we->len == (uint8_t)text_len &&
            memcmp(we->bytes, text, (size_t)text_len) == 0) {
            float cached = we->width_pt;
            pthread_mutex_unlock(&g_measure_mu);
            return cached;
        }
    }
    if (!ui_measure_ensure_init_locked()) {
        pthread_mutex_unlock(&g_measure_mu);
        return 0.0f;
    }

    MeasureFaceFile custom_ff;
    const MeasureFaceFile *ff = NULL;
    if (custom_family) {
        char fname[MEASURE_PATH_CAP];
        memcpy(fname, family, (size_t)family_len);
        fname[family_len] = '\0';
        uint32_t cw = weight == UI_FACE_LIGHT ? UI_FACE_LIGHT : (weight <= 3u ? weight : 0u);
        bool is_generic = strcasecmp(fname, "monospace") == 0 || strcasecmp(fname, "sans-serif") == 0 ||
                          strcasecmp(fname, "serif") == 0 || strcasecmp(fname, "system-ui") == 0;
        if (ui_measure_resolve_spec(g_measure.ft, fname, (size_t)family_len, cw, is_generic, &custom_ff)) {
            ff = &custom_ff;
        }
    }
    if (!ff) {
        // Termy: only a family named outright gets here; a face slot is measured by ui_text_width.
        if (face < UI_FACE_USER && g_measure.sys_faces[face].set) {
            ff = &g_measure.sys_faces[face];
        }
        if (!ff) ff = &g_measure.sys_faces[0];
    }

    MeasureSizedFont *fb = ui_measure_get_sized_locked(&g_measure.fallback, px_q4);
    MeasureSizedFont *f = ui_measure_get_sized_locked(ff, px_q4);
    if (!f) {
        pthread_mutex_unlock(&g_measure_mu);
        return 0.0f;
    }
    if (fb && (!fb->used || fb->px_q4 != px_q4 || fb->path_hash != g_measure.fallback.path_hash ||
               fb->face_ix != g_measure.fallback.face_ix || strcmp(fb->path, g_measure.fallback.path) != 0)) {
        fb = NULL;
    }
    if (fb == f) fb = NULL;

    hb_buffer_clear_contents(g_measure.buf);
    hb_buffer_add_utf8(g_measure.buf, (const char *)text, (int)text_len, 0, (int)text_len);
    hb_buffer_guess_segment_properties(g_measure.buf);
    hb_shape(f->hb, g_measure.buf, NULL, 0);
    unsigned int count = 0;
    const hb_glyph_info_t *info = hb_buffer_get_glyph_infos(g_measure.buf, &count);
    const hb_glyph_position_t *pos = hb_buffer_get_glyph_positions(g_measure.buf, &count);
    double w_px = 0.0;
    for (unsigned int i = 0; i < count; i++) {
        if (info[i].codepoint == 0u && fb && fb->used) {
            FT_UInt fg = FT_Get_Char_Index(fb->ft, ui_utf8_scalar_at(text, (uint32_t)text_len, info[i].cluster));
            if (fg != 0u && FT_Load_Glyph(fb->ft, fg, FT_LOAD_DEFAULT | FT_LOAD_TARGET_LIGHT) == 0) {
                w_px += (double)fb->ft->glyph->advance.x / 64.0;
                continue;
            }
        }
        w_px += (double)pos[i].x_advance / 64.0;
    }
    float out_pt = w_px > 0.0 ? (float)(w_px / (double)sc) : 0.0f;
    if (cacheable) {
        MeasureWidthEntry *we = &g_measure.widths[wslot];
        we->owner = t;
        we->hash = wh;
        we->width_pt = out_pt;
        we->px_q4 = px_q4;
        we->size_milli = size_milli;
        we->face = face;
        we->len = (uint8_t)text_len;
        memcpy(we->bytes, text, (size_t)text_len);
        we->used = true;
    }
    pthread_mutex_unlock(&g_measure_mu);
    return out_pt;
}

#else
// Headerless fallback compiled only when -DUI_LINUX_HAS_TEXT=1 is forced without HarfBuzz/FreeType/
// Fontconfig headers (e.g. mock ui_text_shape outside-judge tests). Real desktop builds always use
// the direct single-pass HarfBuzz measurer above.
static MeasureWidthEntry g_mock_widths[MEASURE_WIDTH_CAP] = { 0 };

static uint32_t ui_linux_utf8_scalars(const uint8_t *s, uint64_t len) {
    uint32_t n = 0;
    for (uint64_t i = 0; i < len; i++) {
        if ((s[i] & 0xC0u) != 0x80u) n++;
    }
    return n;
}

static bool ui_linux_measure_visible(
    UiText *t, float sc, uint8_t face, uint16_t size_milli,
    const uint8_t *s, uint32_t len, float *out_pt
) {
    // Clamp size_milli >= 96 (6.0 pt, matching text_linux.c's get_font floor) so box_h = 1.5 * real_pt
    // stays strictly below (size_milli / 16.0) * 2.2 even when caller passes size_pt <= 4.09 pt.
    uint16_t eff_sm = size_milli < 96u ? 96u : size_milli;
    float real_pt = (float)eff_sm / 16.0f;
    double need_w = (double)len * (double)real_pt * 2.0 + 512.0;
    float box_w = need_w > 1048576.0 ? 1048576.0f : (float)need_w;
    float box_h = real_pt * 1.5f;
    float q_pt = 0.25f / sc;
    double sum_lead = 0.0;
    double sum_trail = 0.0;
    for (uint32_t k = 0; k < 4u; k++) {
        TextRun tr;
        memset(&tr, 0, sizeof(tr));
        tr.rect = (blood_f32x4){ (float)k * q_pt, 0.0f, box_w, box_h };
        tr.byte_off = 0u;
        tr.byte_len = len;
        tr.size_milli = eff_sm;
        tr.rgba[3] = 255u;
        tr.face = face;
        tr.align = 0u;
        tr.loose = 1.0f;
        GlyphInst gi;
        memset(&gi, 0, sizeof(gi));
        ClipRect dummy_clip;
        uint32_t dummy_cn = 0u;
        uint32_t wrote = ui_text_shape(t, &tr, 1u, s, len, false, &gi, 0u, 1u, &dummy_clip, &dummy_cn, 1u, 0u);
        if (wrote == 0u && k == 0u) {
            ui_text_begin_frame(t);
            dummy_cn = 0u;
            wrote = ui_text_shape(t, &tr, 1u, s, len, false, &gi, 0u, 1u, &dummy_clip, &dummy_cn, 1u, 0u);
        }
        if (wrote == 0u) return false;
        sum_lead += (double)gi.pos[0];

        tr.align = 2u;
        GlyphInst gi_r;
        memset(&gi_r, 0, sizeof(gi_r));
        dummy_cn = 0u;
        if (ui_text_shape(t, &tr, 1u, s, len, false, &gi_r, 0u, 1u, &dummy_clip, &dummy_cn, 1u, 0u) == 0u) return false;
        sum_trail += (double)gi_r.pos[0];
    }
    double tw_px = (double)box_w * (double)sc - 0.25 * (sum_trail - sum_lead);
    double w_pt = tw_px / (double)sc;
    *out_pt = w_pt > 0.0 ? (float)w_pt : 0.0f;
    return true;
}

float ui_text_measure(
    UiText *t, float scale, const uint8_t *text, uint64_t text_len,
    float size_pt, uint32_t weight, const uint8_t *family, uint64_t family_len
) {
    if (!t || !text || text_len == 0 || text_len > 1048576u || !isfinite(size_pt) || !(size_pt > 0.0f)) {
        return 0.0f;
    }
    float sc = (isfinite(scale) && scale >= 0.25f) ? scale : 1.0f;
    uint16_t size_milli = ui_linux_size_milli(size_pt);
    if (size_milli == 0u) return 0.0f;
    if (size_milli < 96u) size_milli = 96u;
    uint8_t face = (uint8_t)(weight < UI_FACE_SLOTS ? weight : 0u);
    if (family && family_len == 9u && memcmp(family, "monospace", 9u) == 0) {
        face = UI_FACE_MONO;
    }
    uint32_t px_q4 = ui_linux_px_q4(size_milli, sc);
    uint64_t wh = 0uLL;
    uint32_t wslot = 0u;
    if (text_len <= MEASURE_WIDTH_MAX_BYTES) {
        wh = ui_measure_fnv1a(text, (size_t)text_len);
        wh = (wh ^ (uint64_t)(uintptr_t)t) * 1099511628211uLL;
        wh = (wh ^ px_q4) * 1099511628211uLL;
        wh = (wh ^ size_milli) * 1099511628211uLL;
        wh = (wh ^ face) * 1099511628211uLL;
        if (wh == 0uLL) wh = 1uLL;
        wslot = (uint32_t)(wh ^ (wh >> 32)) & (MEASURE_WIDTH_CAP - 1u);
        const MeasureWidthEntry *we = &g_mock_widths[wslot];
        if (we->used && we->owner == t && we->hash == wh && we->px_q4 == px_q4 &&
            we->size_milli == size_milli && we->face == face && we->len == (uint8_t)text_len &&
            memcmp(we->bytes, text, (size_t)text_len) == 0) {
            return we->width_pt;
        }
    }
    float out_pt = 0.0f;
    if (!ui_linux_measure_visible(t, sc, face, size_milli, text, (uint32_t)text_len, &out_pt)) {
        static const uint8_t ii[2] = { 'I', 'I' };
        float w_ii = 0.0f;
        if (!ui_linux_measure_visible(t, sc, face, size_milli, ii, 2u, &w_ii)) return 0.0f;
        if (text_len <= 256u) {
            uint8_t bracket[260];
            bracket[0] = 'I';
            memcpy(bracket + 1, text, (size_t)text_len);
            bracket[text_len + 1] = 'I';
            float w_br = 0.0f;
            if (!ui_linux_measure_visible(t, sc, face, size_milli, bracket, (uint32_t)text_len + 2u, &w_br)) return 0.0f;
            out_pt = w_br > w_ii ? (w_br - w_ii) : 0.0f;
        } else {
            static const uint8_t isi[3] = { 'I', ' ', 'I' };
            float w_isi = 0.0f;
            if (!ui_linux_measure_visible(t, sc, face, size_milli, isi, 3u, &w_isi) || !(w_isi > w_ii)) return 0.0f;
            out_pt = (w_isi - w_ii) * (float)ui_linux_utf8_scalars(text, text_len);
        }
    }
    if (text_len <= MEASURE_WIDTH_MAX_BYTES) {
        MeasureWidthEntry *we = &g_mock_widths[wslot];
        we->owner = t;
        we->hash = wh;
        we->width_pt = out_pt;
        we->px_q4 = px_q4;
        we->size_milli = size_milli;
        we->face = face;
        we->len = (uint8_t)text_len;
        memcpy(we->bytes, text, (size_t)text_len);
        we->used = true;
    }
    return out_pt;
}
#endif
#else
#include <errno.h>

float ui_text_measure(
    UiText *t, float scale, const uint8_t *text, uint64_t text_len,
    float size_pt, uint32_t weight, const uint8_t *family, uint64_t family_len
) {
    (void)t; (void)scale; (void)text; (void)text_len;
    (void)size_pt; (void)weight; (void)family; (void)family_len;
    errno = ENOSYS;
    return 0.0f;
}
#endif

uint64_t ui_gpu_render(
    UiGpu *g,
    const QuadInst *quads, uint32_t quad_count,
    const TextRun *runs, uint32_t run_count,
    const uint8_t *text_bytes, uint64_t text_len,
    const StrokeInst *strokes, uint32_t stroke_count,
    const ImageInst *images, uint32_t image_count,
    const ClipRect *clips, uint32_t clip_count,
    float sidebar_w_pt
) {
    return ui_gpu_render_scene(g, NULL, 0, quads, quad_count, runs, run_count, text_bytes, text_len,
                               strokes, stroke_count, images, image_count, clips, clip_count, sidebar_w_pt);
}
