// Linux-specific C interface on top of the shared WindowHost ABI (../ui_host_abi.h):
// optional Wayland/X11/wgpu/HarfBuzz/AT-SPI header probes, ELF .deplibs, blood_linux_* smoke
// entry points, and internal text/GPU/a11y renderer interfaces.
#pragma once
#if !defined(__clang__) && defined(__GNUC__)
#include <stdint.h>
#define blood_f32x4_defined
typedef float blood_f32x4 __attribute__((vector_size(16)));
#define blood_f32x2_defined
typedef float blood_f32x2 __attribute__((vector_size(8)));
#define blood_u32x4_defined
typedef uint32_t blood_u32x4 __attribute__((vector_size(16)));
#ifdef __FLT16_MANT_DIG__
#define blood_f16x4_defined
typedef _Float16 blood_f16x4 __attribute__((vector_size(8)));
#define blood_f16x2_defined
typedef _Float16 blood_f16x2 __attribute__((vector_size(4)));
#else
#define blood_f16x4_defined
typedef uint16_t blood_f16x4 __attribute__((vector_size(8)));
#define blood_f16x2_defined
typedef uint16_t blood_f16x2 __attribute__((vector_size(4)));
#endif
#endif
#include "../ui_host_abi.h"

// Optional desktop headers: headless Linux hosts without -dev packages compile fail-closed stubs
// (NULL / 0 / false with errno = ENOSYS) instead of failing the whole batch at C compile time.
#if defined(__has_include)
#  if __has_include(<wayland-client.h>) && __has_include(<xcb/xcb.h>) && \
      __has_include(<xkbcommon/xkbcommon.h>) && __has_include(<xkbcommon/xkbcommon-keysyms.h>)
#    define UI_LINUX_HAS_SHELL 1
#  endif
#  if defined(UI_LINUX_HAS_SHELL) && __has_include(<wayland-util.h>)
#    define UI_LINUX_HAS_WAYLAND_PROTO 1
#  endif
#  if defined(UI_LINUX_HAS_SHELL) && __has_include(<dbus/dbus.h>)
#    define UI_LINUX_HAS_ATSPI 1
#  endif
#  if defined(UI_LINUX_HAS_WAYLAND_PROTO) && __has_include("third_party/text-input-unstable-v3-client-protocol.h")
#    define UI_LINUX_HAS_TEXT_INPUT 1
#  endif
#  if !defined(UI_LINUX_HAS_WGPU) && __has_include(<webgpu/webgpu.h>) && __has_include(<webgpu/wgpu.h>)
#    define UI_LINUX_HAS_WGPU 1
#  endif
#  if __has_include(<fontconfig/fontconfig.h>) && __has_include(<ft2build.h>) && \
      __has_include(<hb.h>) && __has_include(<hb-ft.h>)
#    define UI_LINUX_HAS_TEXT 1
#  endif
#endif
#ifndef UI_LINUX_HAS_SHELL
#  define UI_LINUX_HAS_SHELL 0
#endif
#ifndef UI_LINUX_HAS_WAYLAND_PROTO
#  define UI_LINUX_HAS_WAYLAND_PROTO 0
#endif
#ifndef UI_LINUX_HAS_ATSPI
#  define UI_LINUX_HAS_ATSPI 0
#endif
#ifndef UI_LINUX_HAS_TEXT_INPUT
#  define UI_LINUX_HAS_TEXT_INPUT 0
#endif
#ifndef UI_LINUX_HAS_WGPU
#  define UI_LINUX_HAS_WGPU 0
#endif
#ifndef UI_LINUX_HAS_TEXT
#  define UI_LINUX_HAS_TEXT 0
#endif

// On ELF (Clang or GCC), emit SHT_LLVM_DEPENDENT_LIBRARIES (0x6fff4c04) records only when the
// matching system headers were present above, so headless links never require desktop -dev libs.
// Numeric `%0x6fff4c04` is portable across x86_64, aarch64, and 32-bit ARM gas.
#if defined(__ELF__) && (defined(__clang__) || defined(__GNUC__))
#  define UI_LINUX_DEP_LIB(lib) \
     __asm__(".section .deplibs,\"MS\",%0x6fff4c04,1\n.asciz \"" lib "\"\n.previous")
#else
#  define UI_LINUX_DEP_LIB(lib) extern int ui_linux_deplib_unused(void)
#endif

#ifdef __cplusplus
extern "C" {
#endif

// Native Linux C entry points (also called by smoke_linux.c). HostEvent uses the shared wire
// format (UI_KEY_* and UI_MOD_* in ../ui_host_abi.h) across macOS, Linux, and Windows.
uint64_t blood_linux_open(uint64_t w, uint64_t h, const uint8_t *title, uint64_t title_len);
uint64_t blood_linux_open_kind(uint64_t w, uint64_t h, const uint8_t *title, uint64_t title_len, uint64_t kind);
uint64_t blood_linux_set_visible(uint64_t host, uint64_t visible);
uint64_t blood_linux_post_event(uint64_t host, uint64_t kind, uint64_t mods, int64_t a, int64_t b);
uint64_t blood_linux_poll(uint64_t host, uint64_t wait_ms, HostEvent *ev_buf, uint64_t ev_cap);
uint64_t blood_linux_present(
    uint64_t host,
    const QuadInst *quads, uint64_t quad_count,
    const TextRun *runs, uint64_t run_count,
    const uint8_t *text_bytes, uint64_t text_len,
    const StrokeInst *strokes, uint64_t stroke_count,
    const ImageInst *images, uint64_t image_count,
    const ClipRect *clips, uint64_t clip_count,
    uint64_t flags,
    uint64_t sidebar_w_milli
);
uint64_t blood_linux_close(uint64_t host);
uint64_t blood_linux_toggle_fullscreen(uint64_t host);
uint64_t blood_linux_font(uint64_t host, uint64_t face, const uint8_t *spec, uint64_t spec_len, uint64_t weight);
uint64_t blood_linux_image(uint64_t host, uint64_t image, const uint8_t *rgba, uint64_t rgba_len, uint64_t w, uint64_t h);
uint64_t blood_linux_image_release(uint64_t host, uint64_t image);
uint64_t blood_linux_screenshot(uint64_t host, const uint8_t *path, uint64_t path_len);
uint64_t blood_linux_read_pixels(uint64_t host, uint8_t *dst, uint64_t dst_cap);
uint64_t blood_linux_display_at_pointer(uint64_t host, UiDisplayMetrics *out, uint64_t out_cap);
uint64_t blood_linux_window_display(uint64_t host, UiDisplayMetrics *out, uint64_t out_cap);

// TextRun.face slots 0..3 are the system sans at regular, medium, semibold and bold, 4 the system
// monospace, 5 light sans, 6 tabular-digits mono; from UI_FACE_USER on an app registers its own.
#define UI_FACE_MONO         4u
#define UI_FACE_LIGHT        5u
#define UI_FACE_TABULAR_MONO 6u
#define UI_FACE_USER         16u
#define UI_FACE_SLOTS   256u
// TextRun.align: bits 0..1 horizontal align (0..2), bit 2 trim cap, bit 3 banded (clip lane 1
// holds draw band), bits 4..5 backdrop polarity, bit 6 clip-indexed, bit 7 overlay.
#ifndef UI_RUN_ON_LIGHT
#define UI_RUN_ON_LIGHT 0x10u
#endif
#ifndef UI_RUN_ON_DARK
#define UI_RUN_ON_DARK  0x20u
#endif
#define UI_RUN_OVERLAY  0x80u
// QuadInst.flags, ImageInst.flags and StrokeInst.meta[2]: this bit puts the instance on the overlay layer.
#define UI_FLAG_OVERLAY 4u
#define UI_ATLAS_DIM    2048u
#define UI_NO_CLIP      0xFFFFFFFFu

// Accessibility over AT-SPI2 (a11y_linux.c -> shell_linux.c), when D-Bus' headers are there.
typedef struct UiLinuxA11y UiLinuxA11y;
// What a screen reader asks of the app. Called on the bus's thread.
typedef struct {
    void (*wake)(void);                                   // ui_linux_a11y_wanted has a new answer
    void (*press)(uint64_t host, uint64_t id);
    void (*click)(uint64_t host, double x_pt, double y_pt);
    // The field 'key' gets 'text', or with none its characters from..to selected and the keyboard.
    void (*edit)(uint64_t host, const char *key, const char *text, int32_t from, int32_t to);
} UiLinuxA11yHooks;
void         ui_linux_a11y_start(UiLinuxA11yHooks hooks); // once, as the first window opens
uint32_t     ui_linux_a11y_wanted(void);                  // UI_A11Y_WANTED_*
UiLinuxA11y *ui_linux_a11y_create(uint64_t host);
// The window: its size and place on the screen in device pixels, 'px' of them a point.
void         ui_linux_a11y_frame(UiLinuxA11y *a, const char *title, bool focused, const double size[2], const double at[2], double px);
// The whole tree, in drawing order.
bool         ui_linux_a11y_update(UiLinuxA11y *a, const UiA11yNode *nodes, uint64_t count, const uint8_t *bytes, uint64_t total);
bool         ui_linux_a11y_announce(UiLinuxA11y *a, const uint8_t *text, uint64_t len, bool polite);
void         ui_linux_a11y_destroy(UiLinuxA11y *a);

// Text (text_linux.c, for wgpu_linux.c): an R8 2048x2048 glyph atlas in 4 subpixel bins, rasterized
// by FreeType from the faces Fontconfig finds, shaped by HarfBuzz.
typedef struct UiText UiText;
UiText        *ui_text_create(float scale);
void           ui_text_destroy(UiText *t);
// A changed backing scale starts the atlas and every sized face over.
void           ui_text_set_scale(UiText *t, float scale);
// Starts the atlas over when the last frame filled it; call before a frame's first shape.
void           ui_text_begin_frame(UiText *t);
// Termy: changes each time the atlases start over, and every glyph moves.
uint64_t       ui_text_epoch(const UiText *t);
// Termy: both atlases are to be taken whole again, by a renderer that has neither.
void           ui_text_retake(UiText *t);
const uint8_t *ui_text_color_atlas(const UiText *t);
bool           ui_text_register_face(UiText *t, uint32_t face, const uint8_t *spec, uint64_t spec_len, uint32_t weight);
// Shapes the runs of one layer into glyphs from out[start], each glyph clipped by a rect this
// appends to clips; answers how many glyphs it wrote.
uint32_t       ui_text_shape(
    UiText *t,
    const TextRun *runs, uint32_t run_count,
    const uint8_t *text_bytes, uint64_t text_len,
    bool overlay,
    GlyphInst *out, uint32_t start, uint32_t cap,
    ClipRect *clips, uint32_t *clip_count, uint32_t clip_cap, uint32_t frame_clips
);
// Like ui_text_shape, filtering to runs with ui_run_band(tr) == (uint32_t)want_band when want_band >= 0.
uint32_t       ui_text_shape_band(
    UiText *t,
    const TextRun *runs, uint32_t run_count,
    const uint8_t *text_bytes, uint64_t text_len,
    bool overlay,
    GlyphInst *out, uint32_t start, uint32_t cap,
    ClipRect *clips, uint32_t *clip_count, uint32_t clip_cap, uint32_t frame_clips,
    int32_t want_band
);
// The atlas rows written since the last call, [*y0, *y1); false when there are none.
bool           ui_text_take_dirty(UiText *t, uint32_t *y0, uint32_t *y1);
const uint8_t *ui_text_atlas(const UiText *t);
// Termy: colour glyphs.
#define UI_COLOR_ATLAS_DIM 1024u
const uint8_t *ui_text_take_color(UiText *t, uint32_t *y0, uint32_t *y1);
float          ui_text_measure(UiText *t, float scale, const uint8_t *text, uint64_t text_len, float size_pt, uint32_t weight, const uint8_t *family, uint64_t family_len);
// Termy: a line's advance and the bounds of its ink, with the faces it is drawn from.
float          ui_text_width(UiText *t, const uint8_t *text, uint64_t len, float size_pt, uint32_t face);
bool           ui_text_ink(UiText *t, const uint8_t *text, uint64_t len, float size_pt, uint32_t face, float line_h, float out[4]);
// out[0..4] = ascent, descent (positive), leading, cap height in points.
bool           ui_text_font_metrics(UiText *t, float size_pt, uint32_t face, float out[4]);

// The surface the renderer presents to: none (headless, an offscreen target), a Wayland
// wl_surface, or an X11 window.
typedef enum { UI_SURFACE_HEADLESS = 0, UI_SURFACE_WAYLAND = 1, UI_SURFACE_XCB = 2 } UiSurfaceKind;
typedef struct {
    UiSurfaceKind kind;
    void         *display;    // struct wl_display * or xcb_connection_t *
    void         *wl_surface; // struct wl_surface *
    uint32_t      xcb_window;
    void         *wl_shm;     // Termy: struct wl_shm *, for pixels drawn on the CPU
} UiSurface;

// GPU (wgpu_linux.c, for shell_linux.c): instanced quads, glyphs, strokes and images through the
// WGSL port of mac/shaders.metal.inc, into a Vulkan swapchain or an offscreen target.
typedef struct UiGpu UiGpu;
// Borrowed for this call only, on the presenting thread. Encode additional
// commands here; the UI host owns submission and the target. Headless only. A hooked draw clears to transparent black.
typedef void (*UiLinuxPostPass)(void *ctx, void *device, void *encoder, void *target,
                                uint32_t width, uint32_t height);
bool ui_gpu_post_next(UiGpu *g, UiLinuxPostPass fn, void *ctx);
uint64_t blood_linux_post_next(uint64_t host, UiLinuxPostPass fn, void *ctx);

UiGpu   *ui_gpu_create(const UiSurface *surf, uint32_t width_pt, uint32_t height_pt, float scale);
// Termy: a window's first frames are drawn on the CPU while a thread makes the GPU, which draws from
// the frame after it is there. Without a hardware GPU the CPU draws for good. UI_RENDERER overrides:
// "gpu" waits for the GPU, a software one too; "cpu" never makes one; "handover" hands over to any.
// 'wake' is called on that thread; ui_gpu_ready then answers true once, and the window wants a frame.
void     ui_gpu_on_ready(UiGpu *g, void (*wake)(void *ctx), void *ctx);
bool     ui_gpu_ready(UiGpu *g);
// Termy: the display lost the window's pixels: the next frame sends all of them.
void     ui_gpu_lost_pixels(UiGpu *g);
// Termy: false when the last frame was the same as the one before it, and nothing went to the display.
bool     ui_gpu_sent(const UiGpu *g);
void     ui_gpu_resize(UiGpu *g, uint32_t width_pt, uint32_t height_pt, float scale);
// Every slice is copied inside the call; answers the encode and submit time in microseconds.
uint64_t ui_gpu_render(
    UiGpu *g,
    const QuadInst *quads, uint32_t quad_count,
    const TextRun *runs, uint32_t run_count,
    const uint8_t *text_bytes, uint64_t text_len,
    const StrokeInst *strokes, uint32_t stroke_count,
    const ImageInst *images, uint32_t image_count,
    const ClipRect *clips, uint32_t clip_count,
    float sidebar_w_pt
);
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
);
// Termy: draw on nothing instead of the opaque backing, for a compositor to show what is behind the
// window. Takes effect with the next frame; only where the surface can (an X11 window needs a visual
// with alpha), and always offscreen.
void     ui_gpu_set_transparent(UiGpu *g, bool on);
bool     ui_gpu_can_be_transparent(const UiGpu *g);
bool     ui_gpu_register_face(UiGpu *g, uint32_t face, const uint8_t *spec, uint64_t spec_len, uint32_t weight);
uint32_t ui_gpu_upload_image(UiGpu *g, uint32_t image, const uint8_t *rgba, uint64_t len, uint32_t w, uint32_t h);
void     ui_gpu_release_image(UiGpu *g, uint32_t image);
// Headless only: the last frame as an 8-bit straight-alpha sRGB PNG.
UiText  *ui_gpu_text(UiGpu *g);
bool     ui_gpu_save_png(UiGpu *g, const char *path);
uint64_t ui_gpu_read_pixels(UiGpu *g, uint8_t *dst, uint64_t dst_cap);
void     ui_gpu_destroy(UiGpu *g);

#ifdef __cplusplus
}
#endif
