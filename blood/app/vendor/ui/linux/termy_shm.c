// Termy: pixels drawn on the CPU, sent to the display through shared memory: MIT-SHM on X11 (plain
// PutImage where the server cannot map it, as over ssh), wl_shm on Wayland. The memory holds the last
// frame, so only what changed is drawn and sent.
#define _GNU_SOURCE
#include "termy_render.h"
#include <stdlib.h>
#include <string.h>

#if UI_LINUX_HAS_SHELL
#include <limits.h>
#include <sys/mman.h>
#include <unistd.h>
#include <wayland-client.h>
#include <xcb/xcb.h>
#if defined(__has_include)
#  if __has_include(<xcb/shm.h>)
#    define UI_LINUX_HAS_XSHM 1
#    include <xcb/shm.h>
UI_LINUX_DEP_LIB("xcb-shm");
#  endif
#endif
#ifndef UI_LINUX_HAS_XSHM
#  define UI_LINUX_HAS_XSHM 0
#endif

// A compositor may hold a buffer for a frame or two; most give it back at once and use only one.
#define WL_BUFFERS 4u

typedef struct {
    struct wl_buffer *buffer;
    uint32_t *px;
    size_t    bytes;
    bool      busy, dropped;
    UiRect    stale; // drawn into the others since this one was last sent
} WlPixels;

struct UiShm {
    UiSurface surf;
    uint32_t  w, h;
    // X11
    xcb_connection_t *xcb;
    xcb_gcontext_t    gc;
    uint8_t           depth;
    uint32_t         *px;
    size_t            bytes;
    uint32_t          seg;
    bool              can_share, shared, sent;
    xcb_get_input_focus_cookie_t sync;
    // Wayland
    WlPixels bufs[WL_BUFFERS];
    uint32_t last, now;
    bool     alpha;
};

static void *shared_memory(size_t bytes, int *fd) {
    *fd = memfd_create("termy-window", MFD_CLOEXEC);
    if (*fd < 0) return NULL;
    void *p = ftruncate(*fd, (off_t)bytes) == 0 ? mmap(NULL, bytes, PROT_READ | PROT_WRITE, MAP_SHARED, *fd, 0) : MAP_FAILED;
    if (p != MAP_FAILED) return p;
    close(*fd);
    *fd = -1;
    return NULL;
}

// --- X11 -----------------------------------------------------------------------------------------

// Whether the window takes pixels as the CPU draws them: 32 bits each, blue first.
static bool x11_takes_bgra(xcb_connection_t *c, uint32_t win, uint8_t *depth) {
    const xcb_setup_t *setup = xcb_get_setup(c);
    if (setup->image_byte_order != XCB_IMAGE_ORDER_LSB_FIRST) return false;
    xcb_get_geometry_cookie_t gk = xcb_get_geometry(c, win);
    xcb_get_window_attributes_cookie_t ak = xcb_get_window_attributes(c, win);
    xcb_get_geometry_reply_t *g = xcb_get_geometry_reply(c, gk, NULL);
    xcb_get_window_attributes_reply_t *a = xcb_get_window_attributes_reply(c, ak, NULL);
    bool ok = false;
    if (g && a && (g->depth == 24u || g->depth == 32u)) {
        *depth = g->depth;
        for (xcb_format_iterator_t f = xcb_setup_pixmap_formats_iterator(setup); f.rem; xcb_format_next(&f)) {
            if (f.data->depth == g->depth && f.data->bits_per_pixel == 32u && f.data->scanline_pad == 32u) ok = true;
        }
        bool masks = false;
        for (xcb_screen_iterator_t s = xcb_setup_roots_iterator(setup); s.rem; xcb_screen_next(&s)) {
            for (xcb_depth_iterator_t d = xcb_screen_allowed_depths_iterator(s.data); d.rem; xcb_depth_next(&d)) {
                for (xcb_visualtype_iterator_t v = xcb_depth_visuals_iterator(d.data); v.rem; xcb_visualtype_next(&v)) {
                    if (v.data->visual_id == a->visual) masks = v.data->red_mask == 0xFF0000u && v.data->green_mask == 0xFF00u && v.data->blue_mask == 0xFFu;
                }
            }
        }
        ok = ok && masks;
    }
    free(g);
    free(a);
    return ok;
}

static bool x11_can_share(xcb_connection_t *c) {
#if UI_LINUX_HAS_XSHM
    const xcb_query_extension_reply_t *e = xcb_get_extension_data(c, &xcb_shm_id);
    if (!e || !e->present) return false;
    xcb_shm_query_version_reply_t *v = xcb_shm_query_version_reply(c, xcb_shm_query_version(c), NULL);
    bool fds = v && (v->major_version > 1u || (v->major_version == 1u && v->minor_version >= 2u));
    free(v);
    return fds;
#else
    (void)c;
    return false;
#endif
}

// Waits until the server has read the last frame out of the memory it shares.
static void x11_settle(UiShm *m) {
    if (!m->sent) return;
    m->sent = false;
    free(xcb_get_input_focus_reply(m->xcb, m->sync, NULL));
}

static void x11_free(UiShm *m) {
    if (!m->px) return;
    x11_settle(m);
#if UI_LINUX_HAS_XSHM
    if (m->shared) xcb_shm_detach(m->xcb, m->seg);
#endif
    if (m->shared) munmap(m->px, m->bytes); else free(m->px);
    m->px = NULL;
    m->shared = false;
}

static bool x11_alloc(UiShm *m, size_t bytes) {
    m->bytes = bytes;
#if UI_LINUX_HAS_XSHM
    int fd = -1;
    uint32_t *p = m->can_share ? shared_memory(bytes, &fd) : NULL;
    if (p) {
        m->seg = xcb_generate_id(m->xcb);
        // The request owns fd from here.
        xcb_generic_error_t *e = xcb_request_check(m->xcb, xcb_shm_attach_fd_checked(m->xcb, m->seg, fd, 1));
        if (!e) {
            m->px = p;
            m->shared = true;
            return true;
        }
        free(e);
        munmap(p, bytes);
        m->can_share = false;
    }
#endif
    m->px = malloc(bytes);
    return m->px != NULL;
}

static bool x11_send(UiShm *m, const UiRect *rects, uint32_t count) {
    size_t most = (size_t)xcb_get_maximum_request_length(m->xcb) * 4u - 64u;
    for (uint32_t i = 0u; i < count; i++) {
        UiRect r = rects[i];
        uint32_t w = (uint32_t)(r.x1 - r.x0);
#if UI_LINUX_HAS_XSHM
        if (m->shared) {
            xcb_shm_put_image(m->xcb, m->surf.xcb_window, m->gc, (uint16_t)m->w, (uint16_t)m->h, (uint16_t)r.x0, (uint16_t)r.y0,
                              (uint16_t)w, (uint16_t)(r.y1 - r.y0), (int16_t)r.x0, (int16_t)r.y0, m->depth, XCB_IMAGE_FORMAT_Z_PIXMAP, 0u, m->seg, 0u);
            continue;
        }
#endif
        // Rows go out whole, as many as a request holds: the image in memory is as wide as the window.
        size_t row = (size_t)m->w * 4u;
        int32_t step = (int32_t)(most / row);
        if (step < 1) return false;
        for (int32_t y = r.y0; y < r.y1; y += step) {
            int32_t n = r.y1 - y < step ? r.y1 - y : step;
            xcb_put_image(m->xcb, XCB_IMAGE_FORMAT_Z_PIXMAP, m->surf.xcb_window, m->gc, (uint16_t)m->w, (uint16_t)n, 0, (int16_t)y, 0u, m->depth,
                          (uint32_t)((size_t)n * row), (const uint8_t *)(m->px + (size_t)y * m->w));
        }
    }
    if (m->shared) {
        m->sync = xcb_get_input_focus(m->xcb);
        m->sent = true;
    }
    return xcb_flush(m->xcb) > 0;
}

// --- Wayland -------------------------------------------------------------------------------------

static void wl_drop(WlPixels *b) {
    if (b->buffer) wl_buffer_destroy(b->buffer);
    if (b->px) munmap(b->px, b->bytes);
    *b = (WlPixels){ 0 };
}

static void wl_released(void *data, struct wl_buffer *buffer) {
    (void)buffer;
    WlPixels *b = data;
    b->busy = false;
    if (b->dropped) wl_drop(b);
}
static const struct wl_buffer_listener wl_buffer_l = { .release = wl_released };

static bool wl_alloc(UiShm *m, WlPixels *b) {
    int fd = -1;
    size_t bytes = (size_t)m->w * m->h * 4u;
    if (bytes > INT32_MAX) return false;
    uint32_t *px = shared_memory(bytes, &fd);
    if (!px) return false;
    struct wl_shm_pool *pool = wl_shm_create_pool(m->surf.wl_shm, fd, (int32_t)bytes);
    close(fd);
    *b = (WlPixels){ .px = px, .bytes = bytes, .stale = { 0, 0, (int32_t)m->w, (int32_t)m->h } };
    if (pool) {
        b->buffer = wl_shm_pool_create_buffer(pool, 0, (int32_t)m->w, (int32_t)m->h, (int32_t)m->w * 4, m->alpha ? WL_SHM_FORMAT_ARGB8888 : WL_SHM_FORMAT_XRGB8888);
        wl_shm_pool_destroy(pool);
    }
    if (!b->buffer) { wl_drop(b); return false; }
    wl_buffer_add_listener(b->buffer, &wl_buffer_l, b);
    return true;
}

static uint32_t *wl_begin(UiShm *m, bool *fresh) {
    uint32_t pick = WL_BUFFERS;
    if (m->last < WL_BUFFERS && !m->bufs[m->last].busy) pick = m->last;
    for (uint32_t i = 0u; i < WL_BUFFERS && pick == WL_BUFFERS; i++) {
        if (m->bufs[i].buffer && !m->bufs[i].busy && !m->bufs[i].dropped) pick = i;
    }
    for (uint32_t i = 0u; i < WL_BUFFERS && pick == WL_BUFFERS; i++) {
        if (!m->bufs[i].buffer && wl_alloc(m, &m->bufs[i])) pick = i;
    }
    if (pick == WL_BUFFERS) return NULL;
    WlPixels *b = &m->bufs[pick];
    m->now = pick;
    *fresh = m->last == WL_BUFFERS;
    if (!*fresh && pick != m->last) {
        const uint32_t *from = m->bufs[m->last].px;
        for (int32_t y = b->stale.y0; y < b->stale.y1; y++) {
            size_t at = (size_t)y * m->w + (size_t)b->stale.x0;
            memcpy(b->px + at, from + at, (size_t)(b->stale.x1 - b->stale.x0) * 4u);
        }
    }
    b->stale = (UiRect){ 0 };
    return b->px;
}

static bool wl_send(UiShm *m, const UiRect *rects, uint32_t count) {
    WlPixels *b = &m->bufs[m->now];
    struct wl_surface *surf = m->surf.wl_surface;
    wl_surface_attach(surf, b->buffer, 0, 0);
    if (wl_surface_get_version(surf) < 4u) wl_surface_damage(surf, 0, 0, INT32_MAX, INT32_MAX);
    for (uint32_t i = 0u; i < count; i++) {
        UiRect r = rects[i];
        if (wl_surface_get_version(surf) >= 4u) wl_surface_damage_buffer(surf, r.x0, r.y0, r.x1 - r.x0, r.y1 - r.y0);
        for (uint32_t k = 0u; k < WL_BUFFERS; k++) {
            WlPixels *o = &m->bufs[k];
            if (k != m->now) o->stale = ui_rect_empty(o->stale) ? r : ui_rect_or(o->stale, r);
        }
    }
    wl_surface_commit(surf);
    b->busy = true;
    m->last = m->now;
    return true;
}

// -------------------------------------------------------------------------------------------------

UiShm *ui_shm_create(const UiSurface *surf) {
    UiShm *m = calloc(1, sizeof(UiShm));
    if (!m) return NULL;
    m->surf = *surf;
    m->last = WL_BUFFERS;
    if (surf->kind == UI_SURFACE_WAYLAND && surf->wl_shm && surf->wl_surface) return m;
    if (surf->kind == UI_SURFACE_XCB && surf->display && x11_takes_bgra(surf->display, surf->xcb_window, &m->depth)) {
        m->xcb = surf->display;
        m->can_share = x11_can_share(m->xcb);
        m->gc = xcb_generate_id(m->xcb);
        uint32_t none = 0u;
        xcb_create_gc(m->xcb, m->gc, surf->xcb_window, XCB_GC_GRAPHICS_EXPOSURES, &none);
        return m;
    }
    free(m);
    return NULL;
}

uint32_t *ui_shm_begin(UiShm *m, uint32_t w, uint32_t h, bool alpha, bool *fresh) {
    *fresh = false;
    if (m->surf.kind == UI_SURFACE_WAYLAND) {
        if (m->w != w || m->h != h || m->alpha != alpha) {
            for (uint32_t i = 0u; i < WL_BUFFERS; i++) {
                if (m->bufs[i].busy) m->bufs[i].dropped = true; else wl_drop(&m->bufs[i]);
            }
            m->last = WL_BUFFERS;
            m->w = w;
            m->h = h;
            m->alpha = alpha;
        }
        return wl_begin(m, fresh);
    }
    if (m->w != w || m->h != h || !m->px) {
        x11_free(m);
        m->w = w;
        m->h = h;
        *fresh = true;
        if (!x11_alloc(m, (size_t)w * h * 4u)) return NULL;
    }
    x11_settle(m);
    return m->px;
}

bool ui_shm_end(UiShm *m, const UiRect *rects, uint32_t count) {
    return m->surf.kind == UI_SURFACE_WAYLAND ? wl_send(m, rects, count) : x11_send(m, rects, count);
}

void ui_shm_destroy(UiShm *m) {
    if (!m) return;
    if (m->surf.kind == UI_SURFACE_WAYLAND) for (uint32_t i = 0u; i < WL_BUFFERS; i++) wl_drop(&m->bufs[i]);
    else {
        x11_free(m);
        xcb_free_gc(m->xcb, m->gc);
        xcb_flush(m->xcb);
    }
    free(m);
}
#else
UiShm    *ui_shm_create(const UiSurface *surf) { (void)surf; return NULL; }
uint32_t *ui_shm_begin(UiShm *m, uint32_t w, uint32_t h, bool alpha, bool *fresh) { (void)m; (void)w; (void)h; (void)alpha; (void)fresh; return NULL; }
bool      ui_shm_end(UiShm *m, const UiRect *rects, uint32_t count) { (void)m; (void)rects; (void)count; return false; }
void      ui_shm_destroy(UiShm *m) { (void)m; }
#endif
