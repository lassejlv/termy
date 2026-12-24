// Wayland backend for the Linux ui host (pkg/ui/linux/wayland_linux.c):
// registry binding, seat/keyboard/pointer listeners, wl_output geometry & buffer_scale,
// xdg-shell + xdg-decoration, and optional zwp_text_input_v3 IME.
#include "shell_linux.h"

#if UI_LINUX_HAS_SHELL
#ifndef UI_LINUX_SHELL_UNITY
UI_LINUX_DEP_LIB("wayland-client");
#endif

#include <signal.h>

// Termy: 64 MB; a terminal's clipboard holds whole logs.
#define WL_CLIP_MAX              (64u * 1024u * 1024u)
#define WL_CLIP_TIMEOUT_NS       100000000uLL
#define WL_CLIP_HARD_TIMEOUT_NS  500000000uLL
#define WL_CLIP_WRITE_TIMEOUT_NS 200000000uLL
#define WL_CLIP_PEND_TTL_NS      1000000000uLL
#define WL_CLIP_MIME_CAP         128u
#define WL_CLIP_PENDING_CAP      8u

typedef struct WlClipOffer {
    struct wl_data_offer *offer;
    char                  mime[WL_CLIP_MIME_CAP];
    int                   rank;
    // Termy: it is a list of files.
    bool                  files;
} WlClipOffer;

typedef struct WlClipState {
    const LinuxShell              *owner;
    struct wl_data_device_manager *mgr;
    uint32_t                       mgr_ver;
    struct wl_data_device         *dev;
    struct wl_data_source         *src;
    struct wl_data_offer          *sel_offer;
    char                           sel_mime[WL_CLIP_MIME_CAP];
    int                            sel_rank;
    struct wl_data_offer          *dnd_offer;
    WlClipOffer                    pending_offers[WL_CLIP_PENDING_CAP];
    uint32_t                       last_serial;
    bool                           has_serial;
    uint8_t                       *buf;
    size_t                         len;
    bool                           owns_sel;
    bool                           has_local;
    uint8_t                       *pend;
    size_t                         pend_len;
    uint64_t                       pend_ns;
} WlClipState;

static pthread_mutex_t g_wl_clip_mu = PTHREAD_MUTEX_INITIALIZER;
static WlClipState     g_wl_clip[UI_MAX_WINDOWS];

UI_LINUX_INTERNAL uint64_t wayland_clipboard_read(LinuxShell *s, uint8_t *out, uint64_t cap);
UI_LINUX_INTERNAL uint64_t wayland_clipboard_write(LinuxShell *s, const uint8_t *text, size_t len);

static WlClipState *wl_clip_find(const LinuxShell *s) {
    if (!s) return NULL;
    pthread_mutex_lock(&g_wl_clip_mu);
    WlClipState *found = NULL;
    for (uint32_t i = 0u; i < UI_MAX_WINDOWS; i++) {
        if (g_wl_clip[i].owner == s) { found = &g_wl_clip[i]; break; }
    }
    pthread_mutex_unlock(&g_wl_clip_mu);
    return found;
}

static void wl_clip_clear_pend(WlClipState *cs) {
    free(cs->pend);
    cs->pend = NULL;
    cs->pend_len = 0u;
    cs->pend_ns = 0uLL;
}

static void wl_clip_destroy_slot(WlClipState *cs) {
    if (cs->src) { wl_data_source_destroy(cs->src); cs->src = NULL; }
    if (cs->sel_offer) { wl_data_offer_destroy(cs->sel_offer); cs->sel_offer = NULL; }
    if (cs->dnd_offer) { wl_data_offer_destroy(cs->dnd_offer); cs->dnd_offer = NULL; }
    for (uint32_t i = 0u; i < WL_CLIP_PENDING_CAP; i++) {
        if (cs->pending_offers[i].offer) {
            wl_data_offer_destroy(cs->pending_offers[i].offer);
            cs->pending_offers[i].offer = NULL;
        }
    }
    if (cs->dev) {
        if (cs->mgr_ver >= 2u) wl_data_device_release(cs->dev);
        else wl_data_device_destroy(cs->dev);
        cs->dev = NULL;
    }
    if (cs->mgr) { wl_data_device_manager_destroy(cs->mgr); cs->mgr = NULL; }
    free(cs->buf);
    free(cs->pend);
    memset(cs, 0, sizeof(*cs));
}

static WlClipState *wl_clip_acquire(const LinuxShell *s) {
    if (!s) return NULL;
    pthread_mutex_lock(&g_wl_clip_mu);
    WlClipState *slot = NULL;
    for (uint32_t i = 0u; i < UI_MAX_WINDOWS; i++) {
        if (g_wl_clip[i].owner == s) { slot = &g_wl_clip[i]; break; }
        if (!slot && g_wl_clip[i].owner == NULL) slot = &g_wl_clip[i];
    }
    if (slot) {
        wl_clip_destroy_slot(slot);
        slot->owner = s;
    }
    pthread_mutex_unlock(&g_wl_clip_mu);
    return slot;
}

static void wl_clip_release(const LinuxShell *s) {
    if (!s) return;
    pthread_mutex_lock(&g_wl_clip_mu);
    for (uint32_t i = 0u; i < UI_MAX_WINDOWS; i++) {
        if (g_wl_clip[i].owner == s) {
            wl_clip_destroy_slot(&g_wl_clip[i]);
            break;
        }
    }
    pthread_mutex_unlock(&g_wl_clip_mu);
}

static void wl_clip_set_serial(const LinuxShell *s, uint32_t ser) {
    WlClipState *cs = wl_clip_find(s);
    if (!cs) return;
    cs->last_serial = ser;
    cs->has_serial = true;
}

static int wl_clip_mime_rank(const char *mime) {
    if (!mime) return 0;
    if (strcmp(mime, "text/plain;charset=utf-8") == 0) return 3;
    if (strcmp(mime, "UTF8_STRING") == 0) return 2;
    if (strcmp(mime, "text/plain") == 0) return 1;
    return 0;
}

static uint64_t wl_clip_copy_out(const uint8_t *src, size_t slen, uint8_t *out, uint64_t cap) {
    if (!src || slen == 0u) return 0uLL;
    if (!out || cap == 0uLL) return (uint64_t)slen;
    if ((uint64_t)slen > cap) return 0uLL;
    memcpy(out, src, slen);
    if ((uint64_t)slen < cap) out[slen] = 0u;
    return (uint64_t)slen;
}

static void wl_clip_record_mime(char *dst, size_t dst_cap, int *rank_io, const char *mime) {
    int rk = wl_clip_mime_rank(mime);
    if (rk <= *rank_io) return;
    size_t ml = strlen(mime);
    if (ml == 0u || ml >= dst_cap) return;
    memcpy(dst, mime, ml + 1u);
    *rank_io = rk;
}

static void wl_clip_offer_ev(void *d, struct wl_data_offer *offer, const char *mime) {
    WlClipState *cs = (WlClipState *)d;
    if (!cs || !offer || !mime) return;
    for (uint32_t i = 0u; i < WL_CLIP_PENDING_CAP; i++) {
        if (cs->pending_offers[i].offer == offer) {
            cs->pending_offers[i].files |= strcmp(mime, "text/uri-list") == 0;
            wl_clip_record_mime(cs->pending_offers[i].mime, WL_CLIP_MIME_CAP, &cs->pending_offers[i].rank, mime);
            return;
        }
    }
    if (cs->sel_offer == offer) {
        wl_clip_record_mime(cs->sel_mime, WL_CLIP_MIME_CAP, &cs->sel_rank, mime);
    }
}
static void wl_clip_offer_src_actions(void *d, struct wl_data_offer *o, uint32_t a) { (void)d; (void)o; (void)a; }
static void wl_clip_offer_action(void *d, struct wl_data_offer *o, uint32_t a) { (void)d; (void)o; (void)a; }
static const struct wl_data_offer_listener wl_clip_offer_l = {
    .offer = wl_clip_offer_ev,
    .source_actions = wl_clip_offer_src_actions,
    .action = wl_clip_offer_action,
};

static bool wl_clip_take_pending(WlClipState *cs, struct wl_data_offer *id, char *mime_out, int *rank_out) {
    for (uint32_t i = 0u; i < WL_CLIP_PENDING_CAP; i++) {
        if (cs->pending_offers[i].offer == id) {
            if (mime_out) memcpy(mime_out, cs->pending_offers[i].mime, WL_CLIP_MIME_CAP);
            if (rank_out) *rank_out = cs->pending_offers[i].rank;
            memset(&cs->pending_offers[i], 0, sizeof(cs->pending_offers[i]));
            return true;
        }
    }
    return false;
}

static void wl_clip_dd_offer(void *d, struct wl_data_device *dev, struct wl_data_offer *id) {
    (void)dev;
    if (!id) return;
    WlClipState *cs = (WlClipState *)d;
    if (!cs) { wl_data_offer_destroy(id); return; }
    uint32_t slot = WL_CLIP_PENDING_CAP;
    for (uint32_t i = 0u; i < WL_CLIP_PENDING_CAP; i++) {
        if (!cs->pending_offers[i].offer) { slot = i; break; }
    }
    if (slot == WL_CLIP_PENDING_CAP) {
        if (cs->pending_offers[0].offer) wl_data_offer_destroy(cs->pending_offers[0].offer);
        memmove(&cs->pending_offers[0], &cs->pending_offers[1], (WL_CLIP_PENDING_CAP - 1u) * sizeof(WlClipOffer));
        slot = WL_CLIP_PENDING_CAP - 1u;
        memset(&cs->pending_offers[slot], 0, sizeof(WlClipOffer));
    }
    cs->pending_offers[slot].offer = id;
    wl_data_offer_add_listener(id, &wl_clip_offer_l, cs);
}

// Termy: a drag over the window (termy_wayland.c). Upstream refused every one.
static void wl_dnd_enter(LinuxShell *s, struct wl_data_offer *offer, uint32_t serial, bool files, wl_fixed_t x, wl_fixed_t y);
static void wl_dnd_at(LinuxShell *s, wl_fixed_t x, wl_fixed_t y);
static void wl_dnd_drop(LinuxShell *s);

static void wl_clip_dd_enter(void *d, struct wl_data_device *dev, uint32_t ser, struct wl_surface *sf, wl_fixed_t x, wl_fixed_t y, struct wl_data_offer *id) {
    (void)dev; (void)sf;
    WlClipState *cs = (WlClipState *)d;
    if (!cs) { if (id) wl_data_offer_destroy(id); return; }
    if (cs->dnd_offer && cs->dnd_offer != id) wl_data_offer_destroy(cs->dnd_offer);
    cs->dnd_offer = id;
    bool files = false;
    for (uint32_t i = 0u; i < WL_CLIP_PENDING_CAP; i++) files |= id && cs->pending_offers[i].offer == id && cs->pending_offers[i].files;
    if (id) (void)wl_clip_take_pending(cs, id, NULL, NULL);
    wl_dnd_enter((LinuxShell *)cs->owner, id, ser, files, x, y);
}

static void wl_clip_dd_leave(void *d, struct wl_data_device *dev) {
    (void)dev;
    WlClipState *cs = (WlClipState *)d;
    if (cs && cs->dnd_offer) {
        wl_data_offer_destroy(cs->dnd_offer);
        cs->dnd_offer = NULL;
        ((LinuxShell *)cs->owner)->w.dnd = NULL;
    }
}
static void wl_clip_dd_motion(void *d, struct wl_data_device *dev, uint32_t tm, wl_fixed_t x, wl_fixed_t y) {
    (void)dev; (void)tm;
    WlClipState *cs = (WlClipState *)d;
    if (cs) wl_dnd_at((LinuxShell *)cs->owner, x, y);
}
static void wl_clip_dd_drop(void *d, struct wl_data_device *dev) {
    WlClipState *cs = (WlClipState *)d;
    if (!cs) return;
    wl_dnd_drop((LinuxShell *)cs->owner);
    wl_clip_dd_leave(d, dev);
}

static void wl_clip_dd_selection(void *d, struct wl_data_device *dev, struct wl_data_offer *id) {
    (void)dev;
    WlClipState *cs = (WlClipState *)d;
    if (!cs) { if (id) wl_data_offer_destroy(id); return; }
    if (cs->sel_offer && cs->sel_offer != id) wl_data_offer_destroy(cs->sel_offer);
    cs->sel_offer = NULL;
    cs->sel_mime[0] = '\0';
    cs->sel_rank = 0;
    wl_clip_clear_pend(cs);
    if (id) {
        cs->sel_offer = id;
        (void)wl_clip_take_pending(cs, id, cs->sel_mime, &cs->sel_rank);
    }
    if (!cs->owns_sel) {
        cs->has_local = false;
        free(cs->buf);
        cs->buf = NULL;
        cs->len = 0u;
    }
}

static const struct wl_data_device_listener wl_clip_dd_l = {
    .data_offer = wl_clip_dd_offer,
    .enter = wl_clip_dd_enter,
    .leave = wl_clip_dd_leave,
    .motion = wl_clip_dd_motion,
    .drop = wl_clip_dd_drop,
    .selection = wl_clip_dd_selection,
};

static void wl_clip_write_fd(int fd, const uint8_t *data, size_t nbytes) {
    if (fd < 0 || !data || nbytes == 0u) return;
    int fl = fcntl(fd, F_GETFL, 0);
    if (fl >= 0) (void)fcntl(fd, F_SETFL, fl | O_NONBLOCK);
    sigset_t pset, old_set, pend_before;
    sigemptyset(&pset);
    sigaddset(&pset, SIGPIPE);
    sigemptyset(&old_set);
    sigemptyset(&pend_before);
    bool masked = pthread_sigmask(SIG_BLOCK, &pset, &old_set) == 0;
    bool had_pend = masked && sigpending(&pend_before) == 0 && sigismember(&pend_before, SIGPIPE) == 1;
    bool got_epipe = false;
    uint64_t deadline = mono_ns() + WL_CLIP_WRITE_TIMEOUT_NS;
    size_t off = 0u;
    while (off < nbytes) {
        ssize_t wr = write(fd, data + off, nbytes - off);
        if (wr > 0) {
            off += (size_t)wr;
            continue;
        }
        if (wr < 0 && errno == EINTR) continue;
        if (wr < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
            uint64_t now = mono_ns();
            if (now >= deadline) break;
            int rem = (int)((deadline - now + 999999uLL) / 1000000uLL);
            if (rem > 50) rem = 50;
            struct pollfd pfd = { .fd = fd, .events = POLLOUT };
            int pr = poll(&pfd, 1, rem);
            if (pr < 0 && errno == EINTR) continue;
            if (pr <= 0 || (pfd.revents & (POLLERR | POLLHUP | POLLNVAL))) break;
            continue;
        }
        if (wr < 0 && errno == EPIPE) got_epipe = true;
        break;
    }
    if (masked) {
        if (got_epipe && !had_pend) {
            struct timespec zero = { 0, 0 };
            while (sigtimedwait(&pset, NULL, &zero) < 0 && errno == EINTR) {}
        }
        (void)pthread_sigmask(SIG_SETMASK, &old_set, NULL);
    }
}

static void wl_clip_ds_target(void *d, struct wl_data_source *src, const char *mime) { (void)d; (void)src; (void)mime; }
static void wl_clip_ds_send(void *d, struct wl_data_source *src, const char *mime, int32_t fd) {
    WlClipState *cs = (WlClipState *)d;
    if (cs && cs->src == src && cs->buf && cs->len > 0u && wl_clip_mime_rank(mime) > 0) {
        wl_clip_write_fd(fd, cs->buf, cs->len);
    }
    if (fd >= 0) close(fd);
}
static void wl_clip_ds_cancelled(void *d, struct wl_data_source *src) {
    WlClipState *cs = (WlClipState *)d;
    if (cs && cs->src == src) {
        cs->src = NULL;
        cs->owns_sel = false;
        cs->has_local = false;
        free(cs->buf);
        cs->buf = NULL;
        cs->len = 0u;
    }
    if (src) wl_data_source_destroy(src);
}
static void wl_clip_ds_dnd_drop(void *d, struct wl_data_source *src) { (void)d; (void)src; }
static void wl_clip_ds_dnd_fin(void *d, struct wl_data_source *src) { (void)d; (void)src; }
static void wl_clip_ds_action(void *d, struct wl_data_source *src, uint32_t a) { (void)d; (void)src; (void)a; }
static const struct wl_data_source_listener wl_clip_ds_l = {
    .target = wl_clip_ds_target,
    .send = wl_clip_ds_send,
    .cancelled = wl_clip_ds_cancelled,
    .dnd_drop_performed = wl_clip_ds_dnd_drop,
    .dnd_finished = wl_clip_ds_dnd_fin,
    .action = wl_clip_ds_action,
};

static void wl_clip_ensure_device(LinuxShell *s) {
    if (!s || !s->wl_seat) return;
    WlClipState *cs = wl_clip_find(s);
    if (!cs || cs->dev || !cs->mgr) return;
    cs->dev = wl_data_device_manager_get_data_device(cs->mgr, s->wl_seat);
    if (cs->dev) wl_data_device_add_listener(cs->dev, &wl_clip_dd_l, cs);
}

#include "termy_wayland.c"

UI_LINUX_INTERNAL void sync_wayland_min_size(LinuxShell *s) {
    if (!s || s->kind != UI_SURFACE_WAYLAND || !s->xdg_top) return;
    float ui_sc = ui_scale_of(s);
    int32_t mw = s->min_w_pt > 0.0f ? (int32_t)lroundf(s->min_w_pt * ui_sc) : 0;
    int32_t mh = s->min_h_pt > 0.0f ? (int32_t)lroundf(s->min_h_pt * ui_sc) : 0;
    xdg_toplevel_set_min_size(s->xdg_top, mw, mh);
    if (s->wl_surf) wl_surface_commit(s->wl_surf);
    if (s->wl_dpy) (void)wl_display_flush(s->wl_dpy);
}

static void kbd_keymap(void *d, struct wl_keyboard *k, uint32_t fmt, int32_t fd, uint32_t size) {
    (void)k;
    LinuxShell *s = d;
    if (fmt == WL_KEYBOARD_KEYMAP_FORMAT_NO_KEYMAP) {
        if (s->xkb_st) { xkb_state_unref(s->xkb_st); s->xkb_st = NULL; }
        if (s->xkb_map) { xkb_keymap_unref(s->xkb_map); s->xkb_map = NULL; }
        if (fd >= 0) close(fd);
        return;
    }
    if (fmt == WL_KEYBOARD_KEYMAP_FORMAT_XKB_V1 && fd >= 0 && size > 0u && s->xkb_ctx) {
        struct stat st;
        if (fstat(fd, &st) == 0 && st.st_size > 0 && (uint64_t)st.st_size >= (uint64_t)size) {
            char *str = mmap(NULL, size, PROT_READ, MAP_PRIVATE, fd, 0);
            if (str != MAP_FAILED) {
                // A compositor's keymap fd is `size` bytes, not a string: xkb_keymap_new_from_string reads
                // to a NUL, so a layout with none inside the mapping is refused rather than read past it.
                struct xkb_keymap *map = NULL;
                if (memchr(str, '\0', (size_t)size) != NULL) {
                    map = xkb_keymap_new_from_string(s->xkb_ctx, str, XKB_KEYMAP_FORMAT_TEXT_V1, XKB_KEYMAP_COMPILE_NO_FLAGS);
                }
                munmap(str, size);
                if (map) {
                    struct xkb_state *nst = xkb_state_new(map);
                    if (nst) {
                        if (s->xkb_st) xkb_state_unref(s->xkb_st);
                        if (s->xkb_map) xkb_keymap_unref(s->xkb_map);
                        s->xkb_map = map;
                        s->xkb_st = nst;
                    } else {
                        xkb_keymap_unref(map);
                    }
                }
            }
        }
    }
    if (fd >= 0) close(fd);
}
static void kbd_enter(void *d, struct wl_keyboard *k, uint32_t ser, struct wl_surface *sf, struct wl_array *keys) {
    (void)k; (void)sf; (void)keys;
    LinuxShell *s = d;
    if (s->no_key) return;
    wl_clip_set_serial(s, ser);
    set_focus(s, true);
}
static void kbd_leave(void *d, struct wl_keyboard *k, uint32_t ser, struct wl_surface *sf) {
    (void)k; (void)ser; (void)sf;
    ((LinuxShell *)d)->rep_active = false;
    set_focus((LinuxShell *)d, false);
}
static void kbd_key(void *d, struct wl_keyboard *k, uint32_t ser, uint32_t t, uint32_t key, uint32_t state) {
    (void)k; (void)t;
    LinuxShell *s = d;
    if (s->no_key) return;
    uint32_t kc = key + 8u;
    if (state == WL_KEYBOARD_KEY_STATE_PRESSED) {
        wl_clip_set_serial(s, ser);
        key_down(s, kc);
        if (s->xkb_map && s->rep_rate > 0 && xkb_keymap_key_repeats(s->xkb_map, kc)) {
            s->rep_active = true;
            s->rep_key = kc;
            s->rep_next_ns = mono_ns() + (uint64_t)s->rep_delay_ms * 1000000uLL;
        }
    } else {
        if (s->rep_active && s->rep_key == kc) s->rep_active = false;
        key_up(s, kc);
    }
}
static void kbd_mods(void *d, struct wl_keyboard *k, uint32_t ser, uint32_t dep, uint32_t lat, uint32_t lock, uint32_t grp) {
    (void)k; (void)ser;
    LinuxShell *s = d;
    if (s->no_key) return;
    if (s->xkb_st) {
        xkb_state_update_mask(s->xkb_st, dep, lat, lock, 0, 0, grp);
        ui_linux_push(s, (HostEvent){ .kind = EV_MODS, .mods = xkb_mods(s->xkb_st), .t_ns = mono_ns() });
    }
}
static void kbd_repeat(void *d, struct wl_keyboard *k, int32_t rate, int32_t delay) {
    (void)k;
    LinuxShell *s = d;
    if (rate <= 0) {
        s->rep_rate = 0;
        s->rep_active = false;
    } else {
        s->rep_rate = rate > 1000 ? 1000 : rate;
    }
    s->rep_delay_ms = delay > 0 ? delay : 400;
}
static const struct wl_keyboard_listener kbd_l = {
    .keymap = kbd_keymap, .enter = kbd_enter, .leave = kbd_leave,
    .key = kbd_key, .modifiers = kbd_mods, .repeat_info = kbd_repeat,
};

static void ptr_enter(void *d, struct wl_pointer *p, uint32_t ser, struct wl_surface *sf, wl_fixed_t x, wl_fixed_t y) {
    (void)p; (void)sf;
    LinuxShell *s = d;
    double us = (double)ui_scale_of(s);
    s->ptr_x = wl_fixed_to_double(x) / us;
    s->ptr_y = wl_fixed_to_double(y) / us;
    // Termy: the pointer takes our shape, and what it is over hears of it.
    s->w.ptr_serial = ser;
    s->w.ptr_inside = true;
    (void)wl_apply_cursor(s);
    push_point(s, EV_MOVE, s->xkb_st ? xkb_mods(s->xkb_st) : 0u, s->ptr_x, s->ptr_y);
}
// Termy: outside the window, as the Mac host reports it, so nothing stays hovered.
static void ptr_leave(void *d, struct wl_pointer *p, uint32_t ser, struct wl_surface *sf) {
    (void)p; (void)ser; (void)sf;
    LinuxShell *s = d;
    s->w.ptr_inside = false;
    push_point(s, EV_MOVE, 0u, -1.0, -1.0);
}
static void ptr_motion(void *d, struct wl_pointer *p, uint32_t t, wl_fixed_t x, wl_fixed_t y) {
    (void)p; (void)t;
    LinuxShell *s = d;
    double us = (double)ui_scale_of(s);
    s->ptr_x = wl_fixed_to_double(x) / us;
    s->ptr_y = wl_fixed_to_double(y) / us;
    push_point(s, EV_MOVE, s->xkb_st ? xkb_mods(s->xkb_st) : 0u, s->ptr_x, s->ptr_y);
}
// A press and a release carry the point they happened at, so the host can tell a click from a drag.
static void ptr_button(void *d, struct wl_pointer *p, uint32_t ser, uint32_t t, uint32_t button, uint32_t state) {
    (void)p; (void)t;
    LinuxShell *s = d;
    if (state == WL_POINTER_BUTTON_STATE_PRESSED) {
        wl_clip_set_serial(s, ser);
        s->w.press_serial = ser;
    }
    // Termy: every button Termy's mouse code knows (BTN_LEFT, RIGHT, MIDDLE, SIDE, EXTRA).
    uint32_t bits;
    switch (button) {
        case 0x110u: bits = 0u; break;
        case 0x111u: bits = BUTTON_RIGHT; break;
        case 0x112u: bits = BUTTON_MIDDLE; break;
        case 0x113u: case 0x116u: bits = BUTTON_BACK; break;
        case 0x114u: case 0x115u: bits = BUTTON_FORWARD; break;
        default: return;
    }
    if (s->xkb_st) bits |= xkb_mods(s->xkb_st);
    push_point(s, state == WL_POINTER_BUTTON_STATE_PRESSED ? EV_DOWN : EV_UP, bits, s->ptr_x, s->ptr_y);
}
// Wayland scrolls down by positive points; the Mac's deltas run the other way, a wheel notch at 24.
// Termy: one event for each frame, with both axes, the modifiers and touchpad precision. A wheel says
// how many notches it turned: the points beside that are 10 a notch on some desktops and 15 on others.
// 12 is Rune's gain for a touchpad.
static void push_axis(LinuxShell *s) {
    bool wheel = s->axis_steps[0] != 0 || s->axis_steps[1] != 0;
    double by[2];
    for (int i = 0; i < 2; i++) by[i] = wheel ? s->axis_steps[i] * -24.0 : s->axis_by[i] * (s->axis_fine ? -12.0 : -1.0);
    memset(s->axis_steps, 0, sizeof s->axis_steps);
    memset(s->axis_by, 0, sizeof s->axis_by);
    if (by[0] == 0.0 && by[1] == 0.0) return;
    ui_linux_push(s, (HostEvent){
        .kind = EV_SCROLL,
        .mods = (s->xkb_st ? xkb_mods(s->xkb_st) : 0u) | (wheel ? 0u : UI_WHEEL_PRECISE),
        .a = clamp_fp16(by[WL_POINTER_AXIS_HORIZONTAL_SCROLL]),
        .b = clamp_fp16(by[WL_POINTER_AXIS_VERTICAL_SCROLL]),
        .t_ns = mono_ns(),
    });
}
static void ptr_axis(void *d, struct wl_pointer *p, uint32_t t, uint32_t axis, wl_fixed_t v) {
    (void)p; (void)t;
    LinuxShell *s = d;
    if (axis > 1u) return;
    s->axis_by[axis] += wl_fixed_to_double(v);
    if (s->wl_seat_ver < 5u) push_axis(s); // no frames to wait for
}
static void ptr_frame(void *d, struct wl_pointer *p) { (void)p; push_axis(d); }
static void ptr_source(void *d, struct wl_pointer *p, uint32_t source) {
    (void)p;
    ((LinuxShell *)d)->axis_fine = source == WL_POINTER_AXIS_SOURCE_FINGER || source == WL_POINTER_AXIS_SOURCE_CONTINUOUS;
}
static void ptr_stop(void *d, struct wl_pointer *p, uint32_t t, uint32_t axis) { (void)d; (void)p; (void)t; (void)axis; }
static void ptr_discrete(void *d, struct wl_pointer *p, uint32_t axis, int32_t v) { (void)p; if (axis <= 1u) ((LinuxShell *)d)->axis_steps[axis] += v; }
static const struct wl_pointer_listener ptr_l = {
    .enter = ptr_enter, .leave = ptr_leave, .motion = ptr_motion, .button = ptr_button, .axis = ptr_axis,
    .frame = ptr_frame, .axis_source = ptr_source, .axis_stop = ptr_stop, .axis_discrete = ptr_discrete,
};

static void release_wl_keyboard(LinuxShell *s) {
    if (!s->wl_kbd) return;
    if (s->wl_seat_ver >= 3u) wl_keyboard_release(s->wl_kbd);
    else wl_keyboard_destroy(s->wl_kbd);
    s->wl_kbd = NULL;
    s->rep_active = false;
}

static void release_wl_pointer(LinuxShell *s) {
    if (!s->wl_ptr) return;
    wl_termy_close_pointer(s);
    if (s->wl_seat_ver >= 3u) wl_pointer_release(s->wl_ptr);
    else wl_pointer_destroy(s->wl_ptr);
    s->wl_ptr = NULL;
}

static void seat_caps(void *d, struct wl_seat *seat, uint32_t caps) {
    LinuxShell *s = d;
    if (!s->no_key && (caps & WL_SEAT_CAPABILITY_KEYBOARD)) {
        if (!s->wl_kbd) {
            s->wl_kbd = wl_seat_get_keyboard(seat);
            if (s->wl_kbd) wl_keyboard_add_listener(s->wl_kbd, &kbd_l, s);
        }
    } else if (s->wl_kbd) {
        release_wl_keyboard(s);
    }
    if (!s->ignores_mouse && (caps & WL_SEAT_CAPABILITY_POINTER)) {
        if (!s->wl_ptr) {
            s->wl_ptr = wl_seat_get_pointer(seat);
            if (s->wl_ptr) wl_pointer_add_listener(s->wl_ptr, &ptr_l, s);
        }
    } else if (s->wl_ptr) {
        release_wl_pointer(s);
    }
}
static void seat_name(void *d, struct wl_seat *seat, const char *name) { (void)d; (void)seat; (void)name; }
static const struct wl_seat_listener seat_l = { .capabilities = seat_caps, .name = seat_name };

static void out_geometry(void *d, struct wl_output *o, int32_t x, int32_t y, int32_t pw, int32_t ph, int32_t sub, const char *make, const char *model, int32_t tr) {
    (void)pw; (void)ph; (void)sub; (void)make; (void)model; (void)tr;
    LinuxShell *s = d;
    for (uint32_t i = 0; i < s->out_n; i++) {
        if (s->wl_out[i] == o) {
            s->out_x[i] = x;
            s->out_y[i] = y;
        }
    }
}
static void out_mode(void *d, struct wl_output *o, uint32_t flags, int32_t w, int32_t h, int32_t refresh) {
    (void)refresh;
    LinuxShell *s = d;
    for (uint32_t i = 0; i < s->out_n; i++) {
        if (s->wl_out[i] == o && ((flags & WL_OUTPUT_MODE_CURRENT) != 0u || s->out_w_px[i] == 0)) {
            s->out_w_px[i] = w;
            s->out_h_px[i] = h;
        }
    }
}
static void out_done(void *d, struct wl_output *o) { (void)d; (void)o; }
static void out_scale(void *d, struct wl_output *o, int32_t factor) {
    LinuxShell *s = d;
    for (uint32_t i = 0; i < s->out_n; i++) {
        if (s->wl_out[i] == o) s->out_scale[i] = factor;
    }
}
static const struct wl_output_listener out_l = { .geometry = out_geometry, .mode = out_mode, .done = out_done, .scale = out_scale };

static void wl_surf_enter(void *d, struct wl_surface *surf, struct wl_output *o) {
    (void)surf;
    LinuxShell *s = d;
    for (uint32_t i = 0; i < s->out_n; i++) {
        if (s->wl_out[i] == o) {
            s->active_out = i;
            s->has_active_out = true;
            wl_output_scale_changed(s);
            break;
        }
    }
}
static void wl_surf_leave(void *d, struct wl_surface *surf, struct wl_output *o) {
    (void)surf;
    LinuxShell *s = d;
    if (s->has_active_out && s->active_out < s->out_n && s->wl_out[s->active_out] == o) {
        s->has_active_out = false;
    }
}
static const struct wl_surface_listener wl_surf_l = { .enter = wl_surf_enter, .leave = wl_surf_leave };

static void wm_ping(void *d, struct xdg_wm_base *b, uint32_t ser) { (void)d; xdg_wm_base_pong(b, ser); }
static const struct xdg_wm_base_listener wm_l = { .ping = wm_ping };

// A configure names the size and states the compositor wants; they take effect when it is acked.
static void top_configure(void *d, struct xdg_toplevel *t, int32_t w, int32_t h, struct wl_array *states) {
    (void)t;
    LinuxShell *s = d;
    s->pending_w = w;
    s->pending_h = h;
    s->pending_full = false;
    s->w.pending_max = false;
    s->w.pending_tiled = 0u;
    const uint32_t *st;
    wl_array_for_each(st, states) {
        if (*st == XDG_TOPLEVEL_STATE_FULLSCREEN) s->pending_full = true;
        if (*st == XDG_TOPLEVEL_STATE_MAXIMIZED) s->w.pending_max = true;
        if (*st == XDG_TOPLEVEL_STATE_TILED_TOP) s->w.pending_tiled |= 1u;
        if (*st == XDG_TOPLEVEL_STATE_TILED_RIGHT) s->w.pending_tiled |= 2u;
        if (*st == XDG_TOPLEVEL_STATE_TILED_BOTTOM) s->w.pending_tiled |= 4u;
        if (*st == XDG_TOPLEVEL_STATE_TILED_LEFT) s->w.pending_tiled |= 8u;
    }
}
static void top_close(void *d, struct xdg_toplevel *t) {
    (void)t;
    ui_linux_push((LinuxShell *)d, (HostEvent){ .kind = EV_QUIT, .t_ns = mono_ns() });
}
// Termy: what the compositor lets a window do; one that says nothing lets it do everything.
static void top_bounds(void *d, struct xdg_toplevel *t, int32_t w, int32_t h) { (void)d; (void)t; (void)w; (void)h; }
static void top_capabilities(void *d, struct xdg_toplevel *t, struct wl_array *caps) {
    (void)t;
    LinuxShell *s = d;
    s->w.no_minimize = s->w.no_maximize = true;
    const uint32_t *c;
    wl_array_for_each(c, caps) {
        if (*c == XDG_TOPLEVEL_WM_CAPABILITIES_MINIMIZE) s->w.no_minimize = false;
        if (*c == XDG_TOPLEVEL_WM_CAPABILITIES_MAXIMIZE) s->w.no_maximize = false;
    }
}
static const struct xdg_toplevel_listener top_l = {
    .configure = top_configure, .close = top_close, .configure_bounds = top_bounds, .wm_capabilities = top_capabilities,
};

static void surf_configure(void *d, struct xdg_surface *xs, uint32_t ser) {
    LinuxShell *s = d;
    xdg_surface_ack_configure(xs, ser);
    if (s->fullscreen != s->pending_full || s->maximized != s->w.pending_max || s->w.tiled != s->w.pending_tiled) termy_note(s, UI_NOTE_MOVED, 0, 0, NULL, 0u);
    bool fills = s->fullscreen || s->maximized || s->w.tiled != 0u;
    bool will_fill = s->pending_full || s->w.pending_max || s->w.pending_tiled != 0u;
    if (!fills) { s->w.float_w = s->w_pt; s->w.float_h = s->h_pt; }
    s->fullscreen = s->pending_full;
    s->maximized = s->w.pending_max;
    s->w.tiled = s->w.pending_tiled;
    s->configured = true;
    if (s->pending_w > 0 && s->pending_h > 0) {
        float ui_sc = ui_scale_of(s);
        long rw = lroundf((float)s->pending_w / ui_sc);
        long rh = lroundf((float)s->pending_h / ui_sc);
        uint32_t w_pt = rw < 1L ? 1u : (rw > 16384L ? 16384u : (uint32_t)rw);
        uint32_t h_pt = rh < 1L ? 1u : (rh > 16384L ? 16384u : (uint32_t)rh);
        set_size(s, w_pt, h_pt);
    } else if (fills && !will_fill && s->w.float_w > 0u) {
        // Termy: a compositor that names no size leaves it to the window, which goes back to its own.
        set_size(s, s->w.float_w, s->w.float_h);
    }
}
static const struct xdg_surface_listener surf_l = { .configure = surf_configure };

#if UI_LINUX_HAS_TEXT_INPUT
static void ti_copy_str(char *dst, uint32_t *len_out, const char *src) {
    if (!src) {
        dst[0] = '\0';
        *len_out = 0u;
        return;
    }
    size_t n = ui_utf8_clamp((const uint8_t *)src, strlen(src), UI_IME_BUF_CAP - 1u);
    if (n > 0u) memcpy(dst, src, n);
    dst[n] = '\0';
    *len_out = (uint32_t)n;
}

static void ti_enter(void *d, struct zwp_text_input_v3 *ti, struct wl_surface *surf) {
    (void)d; (void)ti; (void)surf;
}
static void ti_leave(void *d, struct zwp_text_input_v3 *ti, struct wl_surface *surf) {
    (void)ti; (void)surf;
    LinuxShell *s = d;
    s->ti_pending_preedit = false;
    s->ti_preedit_pend_len = 0u;
    s->ti_pending_commit = false;
    s->ti_commit_pend_len = 0u;
    pthread_mutex_lock(&s->mu);
    bool had = s->ime_preedit_len > 0u;
    s->ime_preedit_len = 0u;
    s->ime_preedit[0] = '\0';
    if (had) (void)ui_linux_push_locked(s, (HostEvent){ .kind = UI_EV_PREEDIT, .mods = 0u, .a = 0, .b = 0, .t_ns = mono_ns() });
    pthread_mutex_unlock(&s->mu);
}
static void ti_preedit(void *d, struct zwp_text_input_v3 *ti, const char *text, int32_t cb, int32_t ce) {
    (void)ti;
    LinuxShell *s = d;
    ti_copy_str(s->ti_preedit_pend, &s->ti_preedit_pend_len, text);
    s->ti_preedit_pend_begin = cb < 0 ? 0 : cb;
    s->ti_preedit_pend_end = ce < 0 ? s->ti_preedit_pend_begin : ce;
    s->ti_pending_preedit = true;
}
static void ti_commit(void *d, struct zwp_text_input_v3 *ti, const char *text) {
    (void)ti;
    LinuxShell *s = d;
    ti_copy_str(s->ti_commit_pend, &s->ti_commit_pend_len, text);
    s->ti_pending_commit = true;
}
static void ti_delete_surrounding(void *d, struct zwp_text_input_v3 *ti, uint32_t before, uint32_t after) {
    (void)d; (void)ti; (void)before; (void)after;
}
static void ti_done(void *d, struct zwp_text_input_v3 *ti, uint32_t serial) {
    (void)ti; (void)serial;
    LinuxShell *s = d;
    uint64_t ts = mono_ns();
    pthread_mutex_lock(&s->mu);
    if (s->ti_pending_commit) {
        if (s->ti_commit_pend_len > 0u) {
            ui_linux_ime_queue_commit_locked(s, (const uint8_t *)s->ti_commit_pend, s->ti_commit_pend_len, s->ime_preedit_len > 0u, ts);
        }
        if (!s->ti_pending_preedit && s->ime_preedit_len > 0u) {
            s->ime_preedit_len = 0u;
            s->ime_preedit[0] = '\0';
            (void)ui_linux_push_locked(s, (HostEvent){ .kind = UI_EV_PREEDIT, .mods = 0u, .a = 0, .b = 0, .t_ns = ts });
        }
        s->ti_pending_commit = false;
        s->ti_commit_pend_len = 0u;
    }
    if (s->ti_pending_preedit) {
        uint32_t plen = s->ti_preedit_pend_len;
        if (plen > 0u) memcpy(s->ime_preedit, s->ti_preedit_pend, plen);
        s->ime_preedit[plen] = '\0';
        s->ime_preedit_len = plen;
        size_t raw_cb = s->ti_preedit_pend_begin > 0 ? (size_t)s->ti_preedit_pend_begin : 0u;
        size_t raw_ce = s->ti_preedit_pend_end > 0 ? (size_t)s->ti_preedit_pend_end : 0u;
        int32_t cb = (int32_t)ui_utf8_clamp((const uint8_t *)s->ime_preedit, plen, raw_cb);
        int32_t ce = (int32_t)ui_utf8_clamp((const uint8_t *)s->ime_preedit, plen, raw_ce);
        if (cb > ce) { int32_t tmp = cb; cb = ce; ce = tmp; }
        (void)ui_linux_push_locked(s, (HostEvent){ .kind = UI_EV_PREEDIT, .mods = plen, .a = cb, .b = ce, .t_ns = ts });
        s->ti_pending_preedit = false;
    }
    pthread_mutex_unlock(&s->mu);
}
static const struct zwp_text_input_v3_listener ti_l = {
    .enter = ti_enter,
    .leave = ti_leave,
    .preedit_string = ti_preedit,
    .commit_string = ti_commit,
    .delete_surrounding_text = ti_delete_surrounding,
    .done = ti_done,
};
#endif

static void deco_configure(void *d, struct zxdg_toplevel_decoration_v1 *deco, uint32_t mode) { (void)d; (void)deco; (void)mode; }
static const struct zxdg_toplevel_decoration_v1_listener deco_l = { .configure = deco_configure };

static void reg_global(void *d, struct wl_registry *reg, uint32_t name, const char *iface, uint32_t ver) {
    LinuxShell *s = d;
    if (wl_termy_global(s, reg, name, iface, ver)) return;
    if (strcmp(iface, wl_compositor_interface.name) == 0 && !s->wl_comp) {
        uint32_t bind_ver = ver < 4u ? ver : 4u;
        s->wl_comp = wl_registry_bind(reg, name, &wl_compositor_interface, bind_ver);
        if (s->wl_comp) s->wl_comp_ver = bind_ver;
    } else if (strcmp(iface, xdg_wm_base_interface.name) == 0 && !s->xdg_base) {
        s->xdg_base = wl_registry_bind(reg, name, &xdg_wm_base_interface, ver < 5u ? ver : 5u); // Termy: 5 is where it says what a window may do
        if (s->xdg_base) xdg_wm_base_add_listener(s->xdg_base, &wm_l, s);
    } else if (strcmp(iface, zxdg_decoration_manager_v1_interface.name) == 0 && !s->deco_mgr) {
        s->deco_mgr = wl_registry_bind(reg, name, &zxdg_decoration_manager_v1_interface, 1);
#if UI_LINUX_HAS_TEXT_INPUT
    } else if (strcmp(iface, zwp_text_input_manager_v3_interface.name) == 0 && !s->ti_mgr) {
        s->ti_mgr = wl_registry_bind(reg, name, &zwp_text_input_manager_v3_interface, 1);
#endif
    } else if (strcmp(iface, wl_data_device_manager_interface.name) == 0) {
        WlClipState *cs = wl_clip_find(s);
        if (cs && !cs->mgr) {
            uint32_t bind_ver = ver < 3u ? ver : 3u; // Termy: 3 is where a drop is told to be a copy
            cs->mgr = wl_registry_bind(reg, name, &wl_data_device_manager_interface, bind_ver);
            if (cs->mgr) {
                cs->mgr_ver = bind_ver;
                wl_clip_ensure_device(s);
            }
        }
    } else if (strcmp(iface, wl_seat_interface.name) == 0 && !s->wl_seat) {
        uint32_t bind_ver = ver < 5u ? ver : 5u;
        s->wl_seat = wl_registry_bind(reg, name, &wl_seat_interface, bind_ver);
        if (s->wl_seat) {
            s->wl_seat_ver = bind_ver;
            wl_seat_add_listener(s->wl_seat, &seat_l, s);
            wl_clip_ensure_device(s);
            wl_prim_ensure_device(s);
        }
    } else if (strcmp(iface, wl_output_interface.name) == 0 && s->out_n < MAX_OUTPUTS && ver >= 2u) {
        struct wl_output *out = wl_registry_bind(reg, name, &wl_output_interface, 2);
        if (out) {
            uint32_t i = s->out_n++;
            s->out_scale[i] = 1;
            s->wl_out[i] = out;
            wl_output_add_listener(out, &out_l, s);
        }
    }
}
static void reg_remove(void *d, struct wl_registry *r, uint32_t name) { (void)d; (void)r; (void)name; }
static const struct wl_registry_listener reg_l = { .global = reg_global, .global_remove = reg_remove };

// The lowercase, dash-joined title as the window's app id.
static void app_id_of(const char *title, char *out, size_t cap) {
    size_t o = 0;
    for (size_t i = 0; title[i] && o + 1 < cap; i++) {
        char c = title[i];
        if (c >= 'A' && c <= 'Z') c = (char)(c + 32);
        out[o++] = (c == ' ') ? '-' : c;
    }
    out[o] = 0;
}

UI_LINUX_INTERNAL void teardown_wayland(LinuxShell *s) {
    wl_clip_release(s);
    wl_termy_close(s);
#if UI_LINUX_HAS_TEXT_INPUT
    if (s->ti) { zwp_text_input_v3_destroy(s->ti); s->ti = NULL; }
    if (s->ti_mgr) { zwp_text_input_manager_v3_destroy(s->ti_mgr); s->ti_mgr = NULL; }
#endif
    if (s->deco) { zxdg_toplevel_decoration_v1_destroy(s->deco); s->deco = NULL; }
    if (s->xdg_top) { xdg_toplevel_destroy(s->xdg_top); s->xdg_top = NULL; }
    if (s->xdg_surf) { xdg_surface_destroy(s->xdg_surf); s->xdg_surf = NULL; }
    wayland_drop_frame(s);
    if (s->wl_surf) { wl_surface_destroy(s->wl_surf); s->wl_surf = NULL; }
    release_wl_keyboard(s);
    release_wl_pointer(s);
    if (s->wl_seat) {
        if (s->wl_seat_ver >= 5u) wl_seat_release(s->wl_seat);
        else wl_seat_destroy(s->wl_seat);
        s->wl_seat = NULL;
    }
    s->wl_seat_ver = 0u;
    for (uint32_t i = 0; i < s->out_n; i++) {
        if (s->wl_out[i]) wl_output_destroy(s->wl_out[i]);
        s->wl_out[i] = NULL;
        s->out_x[i] = 0;
        s->out_y[i] = 0;
        s->out_w_px[i] = 0;
        s->out_h_px[i] = 0;
        s->out_scale[i] = 0;
    }
    s->out_n = 0;
    s->active_out = 0;
    s->has_active_out = false;
    if (s->deco_mgr) { zxdg_decoration_manager_v1_destroy(s->deco_mgr); s->deco_mgr = NULL; }
    if (s->xdg_base) { xdg_wm_base_destroy(s->xdg_base); s->xdg_base = NULL; }
    if (s->wl_comp) { wl_compositor_destroy(s->wl_comp); s->wl_comp = NULL; }
    s->wl_comp_ver = 0u;
    s->wl_buffer_scale = 0;
    if (s->wl_reg) { wl_registry_destroy(s->wl_reg); s->wl_reg = NULL; }
    if (s->wl_dpy) { wl_display_disconnect(s->wl_dpy); s->wl_dpy = NULL; }
    if (s->xkb_st) { xkb_state_unref(s->xkb_st); s->xkb_st = NULL; }
    if (s->xkb_map) { xkb_keymap_unref(s->xkb_map); s->xkb_map = NULL; }
    s->configured = false;
    s->rep_active = false;
}

UI_LINUX_INTERNAL bool open_wayland(LinuxShell *s) {
    uint32_t init_w = s->w_pt, init_h = s->h_pt;
    int32_t init_rate = s->rep_rate, init_delay = s->rep_delay_ms;
    s->wl_dpy = wl_display_connect(NULL);
    if (!s->wl_dpy) return false;
    (void)wl_clip_acquire(s);
    s->wl_reg = wl_display_get_registry(s->wl_dpy);
    if (!s->wl_reg) goto fail;
    wl_registry_add_listener(s->wl_reg, &reg_l, s);
    if (wl_display_roundtrip(s->wl_dpy) < 0 || wl_display_roundtrip(s->wl_dpy) < 0) goto fail;
    if (!s->wl_comp || !s->xdg_base) goto fail;
    int32_t sc = 1;
    if (s->wl_comp_ver >= 3u) {
        for (uint32_t i = 0; i < s->out_n; i++) if (s->out_scale[i] > sc) sc = s->out_scale[i];
        if (sc > 4) sc = 4;
    }
    s->scale = (float)sc;
    s->wl_buffer_scale = 1;

    s->wl_surf = wl_compositor_create_surface(s->wl_comp);
    if (!s->wl_surf) goto fail;
    wl_surface_add_listener(s->wl_surf, &wl_surf_l, s);
    if (s->wl_comp_ver >= 3u) {
        wl_surface_set_buffer_scale(s->wl_surf, sc);
        s->wl_buffer_scale = sc;
    }
    s->xdg_surf = xdg_wm_base_get_xdg_surface(s->xdg_base, s->wl_surf);
    if (!s->xdg_surf) goto fail;
    xdg_surface_add_listener(s->xdg_surf, &surf_l, s);
    s->xdg_top = xdg_surface_get_toplevel(s->xdg_surf);
    if (!s->xdg_top) goto fail;
    xdg_toplevel_add_listener(s->xdg_top, &top_l, s);
    char app_id[256];
    app_id_of(s->title, app_id, sizeof(app_id));
    if (termy_app_id()) snprintf(app_id, sizeof(app_id), "%s", termy_app_id());
    xdg_toplevel_set_title(s->xdg_top, s->title);
    xdg_toplevel_set_app_id(s->xdg_top, app_id);
    s->w.own_frame = !s->is_panel && wl_wants_own_frame(s->deco_mgr != NULL);
    if (s->deco_mgr) {
        s->deco = zxdg_decoration_manager_v1_get_toplevel_decoration(s->deco_mgr, s->xdg_top);
        if (s->deco) {
            zxdg_toplevel_decoration_v1_add_listener(s->deco, &deco_l, s);
            uint32_t mode = s->is_panel || s->w.own_frame
                ? ZXDG_TOPLEVEL_DECORATION_V1_MODE_CLIENT_SIDE
                : ZXDG_TOPLEVEL_DECORATION_V1_MODE_SERVER_SIDE;
            zxdg_toplevel_decoration_v1_set_mode(s->deco, mode);
        }
    }
#if UI_LINUX_HAS_TEXT_INPUT
    if (!s->no_key && s->ti_mgr && s->wl_seat) {
        s->ti = zwp_text_input_manager_v3_get_text_input(s->ti_mgr, s->wl_seat);
        if (s->ti) zwp_text_input_v3_add_listener(s->ti, &ti_l, s);
    }
#endif
    if (s->ignores_mouse) {
        struct wl_region *empty = wl_compositor_create_region(s->wl_comp);
        if (empty) {
            wl_surface_set_input_region(s->wl_surf, empty);
            wl_region_destroy(empty);
        }
    }
    wl_termy_open(s);
    wl_surface_commit(s->wl_surf);
    for (int i = 0; i < 50 && !s->configured; i++) {
        if (wl_display_roundtrip(s->wl_dpy) < 0) goto fail;
    }
    if (!s->configured) goto fail;
    float es = effective_scale(s);
    uint32_t gw = s->w_pt, gh = s->h_pt;
    ui_linux_wayland_gpu_dims(s, es, &gw, &gh, &es);
    UiSurface sd = { .kind = UI_SURFACE_WAYLAND, .display = s->wl_dpy, .wl_surface = s->wl_surf, .wl_shm = s->w.shm };
    s->gpu = ui_gpu_create(&sd, gw, gh, es);
    if (!s->gpu) goto fail;
    s->kind = UI_SURFACE_WAYLAND;
    return true;
fail:
    teardown_wayland(s);
    s->w_pt = init_w;
    s->h_pt = init_h;
    s->fullscreen = false;
    s->focused = false;
    s->pending_w = 0;
    s->pending_h = 0;
    s->pending_full = false;
    s->rep_rate = init_rate;
    s->rep_delay_ms = init_delay;
    pthread_mutex_lock(&s->mu);
    s->head = 0u;
    s->tail = 0u;
    pthread_mutex_unlock(&s->mu);
    return false;
}

// Waits for compositor input; false when the connection is gone and will never answer again.
UI_LINUX_INTERNAL bool wayland_wait(LinuxShell *s, int timeout) {
    // Read through prepare_read so no other reader of this display can lose an event.
    int spins = 0;
    while (wl_display_prepare_read(s->wl_dpy) != 0) {
        if (wl_display_dispatch_pending(s->wl_dpy) < 0) return false;
        if (++spins > 32) return true;
    }
    short wl_events = POLLIN;
    if (wl_display_flush(s->wl_dpy) < 0) {
        if (errno != EAGAIN) {
            wl_display_cancel_read(s->wl_dpy);
            return false;
        }
        wl_events |= POLLOUT;
    }
    struct pollfd pfds[2] = {
        { .fd = wl_display_get_fd(s->wl_dpy), .events = wl_events },
        { .fd = s->wake_fds[0], .events = POLLIN },
    };
    nfds_t nfds = s->wake_fds[0] >= 0 ? 2u : 1u;
    int n = poll(pfds, nfds, timeout);
    if (n < 0) {
        wl_display_cancel_read(s->wl_dpy);
        return errno == EINTR;
    }
    if (nfds == 2u && (pfds[1].revents & POLLIN)) drain_wake(s);
    if (n > 0 && (pfds[0].revents & POLLIN)) return wl_display_read_events(s->wl_dpy) >= 0;
    wl_display_cancel_read(s->wl_dpy);
    // A hung-up display reports readable forever: the caller quits instead of polling it again.
    return n == 0 || !(pfds[0].revents & (POLLHUP | POLLERR | POLLNVAL));
}

UI_LINUX_INTERNAL void wayland_dispatch_pending(LinuxShell *s) {
    if (wl_display_dispatch_pending(s->wl_dpy) < 0 || wl_display_get_error(s->wl_dpy) != 0) shell_die(s);
    else if (wl_display_flush(s->wl_dpy) < 0 && errno != EAGAIN) shell_die(s);
}

static void frame_done(void *d, struct wl_callback *cb, uint32_t t) {
    (void)t;
    LinuxShell *s = d;
    wl_callback_destroy(cb);
    if (s->frame_cb == cb) s->frame_cb = NULL;
    if (!s->frame_skipped) return;
    s->frame_skipped = false;
    // The host counts a skipped frame as shown; only a resize makes it paint again.
    ui_linux_request_repaint(s);
}
static const struct wl_callback_listener frame_l = { .done = frame_done };

// Asks to be told when the compositor has shown the next commit.
UI_LINUX_INTERNAL void wayland_request_frame(LinuxShell *s) {
    s->frame_cb = wl_surface_frame(s->wl_surf);
    if (s->frame_cb) wl_callback_add_listener(s->frame_cb, &frame_l, s);
}

UI_LINUX_INTERNAL void wayland_drop_frame(LinuxShell *s) {
    if (s->frame_cb) wl_callback_destroy(s->frame_cb);
    s->frame_cb = NULL;
    s->frame_skipped = false;
}

// True once the compositor has shown the last frame. A visible window waits here for its next
// refresh. A hidden one is never shown, and acquiring a buffer for it would block without
// answering pings, so its frames are skipped until frame_done.
UI_LINUX_INTERNAL bool wayland_frame_ready(LinuxShell *s) {
    if (atomic_load_explicit(&s->dead, memory_order_acquire) || ui_shell_core_is_closing(&s->core)) return false;
    uint64_t deadline = mono_ns() + WL_FRAME_WAIT_NS;
    while (s->frame_cb && !s->frame_skipped) {
        uint64_t now = mono_ns();
        if (now >= deadline) {
            s->frame_skipped = true;
        } else if (!wayland_wait(s, (int)((deadline - now) / 1000000uLL) + 1)) {
            shell_die(s);
            return false;
        } else if (atomic_load_explicit(&s->dead, memory_order_acquire) || ui_shell_core_is_closing(&s->core)) {
            return false;
        } else {
            wayland_dispatch_pending(s);
            if (atomic_load_explicit(&s->dead, memory_order_acquire) || ui_shell_core_is_closing(&s->core)) return false;
        }
    }
    return !s->frame_cb && !atomic_load_explicit(&s->dead, memory_order_acquire) && !ui_shell_core_is_closing(&s->core);
}

UI_LINUX_INTERNAL uint64_t wayland_set_visible(LinuxShell *s) {
    if (!ui_shell_core_is_visible(&s->core)) {
        wayland_drop_frame(s);
        wl_surface_attach(s->wl_surf, NULL, 0, 0);
        wl_surface_commit(s->wl_surf);
        if (wl_display_flush(s->wl_dpy) < 0 && errno != EAGAIN) { shell_die(s); return 0; }
        s->configured = false;
    } else if (!s->configured) {
        wl_surface_commit(s->wl_surf);
        for (int i = 0; i < 50 && !s->configured; i++) {
            if (wl_display_roundtrip(s->wl_dpy) < 0) { ui_shell_core_set_visible(&s->core, false); shell_die(s); return 0; }
        }
        if (!s->configured) { ui_shell_core_set_visible(&s->core, false); return 0; }
    }
    return 1;
}

UI_LINUX_INTERNAL void wayland_set_title(LinuxShell *s) {
    if (!s || !s->xdg_top) return;
    xdg_toplevel_set_title(s->xdg_top, s->title);
    if (s->wl_dpy && wl_display_flush(s->wl_dpy) < 0 && errno != EAGAIN) shell_die(s);
}

UI_LINUX_INTERNAL uint64_t wayland_toggle_fullscreen(LinuxShell *s) {
    if (!s->xdg_top) return 0;
    if (s->fullscreen) xdg_toplevel_unset_fullscreen(s->xdg_top);
    else xdg_toplevel_set_fullscreen(s->xdg_top, NULL);
    wl_display_flush(s->wl_dpy);
    return 1;
}

UI_LINUX_INTERNAL uint64_t fill_wayland_display(const LinuxShell *s, UiDisplayMetrics *out) {
    if (s->out_n == 0) return 0u;
    uint32_t idx = (s->has_active_out && s->active_out < s->out_n) ? s->active_out : 0u;
    if (s->out_w_px[idx] <= 0 || s->out_h_px[idx] <= 0) {
        bool found = false;
        for (uint32_t i = 0; i < s->out_n; i++) {
            if (s->out_w_px[i] > 0 && s->out_h_px[i] > 0) { idx = i; found = true; break; }
        }
        if (!found) return 0u;
    }
    float sc = s->out_scale[idx] > 0 ? (float)s->out_scale[idx] : 1.0f;
    if (s->w.frac_120 > 0u) sc = s->scale; // Termy
    float w_pt = (float)s->out_w_px[idx] / sc;
    float h_pt = (float)s->out_h_px[idx] / sc;
    memset(out, 0, sizeof(*out));
    blood_f32x4 fr = { (float)s->out_x[idx], (float)s->out_y[idx], w_pt, h_pt };
    out->frame = fr;
    out->visible = fr;
    out->safe_insets = (blood_f32x4){ 0.0f, 0.0f, 0.0f, 0.0f };
    out->scale = sc;
    out->flags = UI_DISPLAY_TOP_LEFT_ORIGIN | (idx == 0u ? UI_DISPLAY_IS_PRIMARY : 0u);
    return 1u;
}

#if UI_LINUX_HAS_TEXT_INPUT
UI_LINUX_INTERNAL uint64_t wayland_sync_ime_cursor(LinuxShell *s, UiImeCursor next) {
    if (!s->ti) return 0u;
    if (next.active != 0u) {
        float ui_sc = ui_scale_of(s);
        zwp_text_input_v3_enable(s->ti);
        float cx = isfinite(next.x) ? fminf(fmaxf(next.x * ui_sc, -1000000.0f), 1000000.0f) : 0.0f;
        float cy = isfinite(next.y) ? fminf(fmaxf(next.y * ui_sc, -1000000.0f), 1000000.0f) : 0.0f;
        float cw_in = (isfinite(next.w) && next.w > 0.0f) ? next.w : 1.0f;
        float ch_in = (isfinite(next.h) && next.h > 0.0f) ? next.h : 16.0f;
        float cw = fminf(fmaxf(cw_in * ui_sc, 1.0f), 1000000.0f);
        float ch = fminf(fmaxf(ch_in * ui_sc, 1.0f), 1000000.0f);
        zwp_text_input_v3_set_cursor_rectangle(
            s->ti,
            (int32_t)lroundf(cx), (int32_t)lroundf(cy), (int32_t)lroundf(cw), (int32_t)lroundf(ch)
        );
    } else {
        zwp_text_input_v3_disable(s->ti);
    }
    zwp_text_input_v3_commit(s->ti);
    if (s->wl_dpy) wl_display_flush(s->wl_dpy);
    return 1u;
}
#endif

UI_LINUX_INTERNAL uint64_t wayland_clipboard_write(LinuxShell *s, const uint8_t *text, size_t nbytes) {
    if (!s || !s->wl_dpy || (nbytes > 0u && !text) || nbytes > WL_CLIP_MAX) return 0uLL;
    if (wl_display_get_error(s->wl_dpy) != 0) { shell_die(s); return 0uLL; }
    WlClipState *cs = wl_clip_find(s);
    if (!cs) cs = wl_clip_acquire(s);
    if (!cs) return 0uLL;
    if (nbytes == 0u) {
        ui_linux_scrub(cs->buf, cs->len);
        free(cs->buf);
        cs->buf = NULL;
        cs->len = 0u;
        cs->owns_sel = false;
        cs->has_local = false;
        wl_clip_clear_pend(cs);
        bool submitted = false;
        if (cs->dev && cs->has_serial) {
            wl_data_device_set_selection(cs->dev, NULL, cs->last_serial);
            submitted = true;
        }
        if (cs->src) {
            wl_data_source_destroy(cs->src);
            cs->src = NULL;
            submitted = true;
        }
        if (!submitted) return 0uLL;
        if (wl_display_flush(s->wl_dpy) < 0 && errno != EAGAIN) {
            shell_die(s);
            return 0uLL;
        }
        cs->has_local = true;
        return 1uLL;
    }
    uint8_t *dup = malloc(nbytes);
    if (!dup) return 0uLL;
    memcpy(dup, text, nbytes);
    free(cs->buf);
    cs->buf = dup;
    cs->len = nbytes;
    cs->has_local = true;
    wl_clip_clear_pend(cs);
    if (cs->mgr && cs->dev && cs->has_serial) {
        struct wl_data_source *nsrc = wl_data_device_manager_create_data_source(cs->mgr);
        if (nsrc) {
            wl_data_source_add_listener(nsrc, &wl_clip_ds_l, cs);
            wl_data_source_offer(nsrc, "text/plain;charset=utf-8");
            wl_data_source_offer(nsrc, "UTF8_STRING");
            wl_data_source_offer(nsrc, "text/plain");
            struct wl_data_source *old = cs->src;
            cs->src = nsrc;
            cs->owns_sel = true;
            wl_data_device_set_selection(cs->dev, nsrc, cs->last_serial);
            if (old) wl_data_source_destroy(old);
            if (wl_display_flush(s->wl_dpy) < 0 && errno != EAGAIN) shell_die(s);
        }
    }
    return 1uLL;
}

UI_LINUX_INTERNAL uint64_t wayland_clipboard_read(LinuxShell *s, uint8_t *out, uint64_t cap) {
    if (!s || !s->wl_dpy) return 0uLL;
    if (wl_display_get_error(s->wl_dpy) != 0) { shell_die(s); return 0uLL; }
    WlClipState *cs = wl_clip_find(s);
    if (!cs) return 0uLL;
    if (wl_display_dispatch_pending(s->wl_dpy) < 0 || !wayland_wait(s, 0) || wl_display_dispatch_pending(s->wl_dpy) < 0) {
        shell_die(s);
        return 0uLL;
    }
    if (cs->owns_sel || cs->has_local) return wl_clip_copy_out(cs->buf, cs->len, out, cap);
    if (out && cap > 0uLL && cs->pend && cs->pend_len > 0u) {
        bool fresh = (mono_ns() - cs->pend_ns) <= WL_CLIP_PEND_TTL_NS;
        uint64_t ret = fresh ? wl_clip_copy_out(cs->pend, cs->pend_len, out, cap) : 0uLL;
        wl_clip_clear_pend(cs);
        if (fresh) return ret;
    } else if (cs->pend) {
        wl_clip_clear_pend(cs);
    }
    if (!cs->sel_offer || cs->sel_mime[0] == '\0') return 0uLL;
    int fds[2];
    if (pipe(fds) != 0) return 0uLL;
    int rfl = fcntl(fds[0], F_GETFL, 0);
    if (rfl >= 0) (void)fcntl(fds[0], F_SETFL, rfl | O_NONBLOCK);
    for (int i = 0; i < 2; i++) {
        int fdfl = fcntl(fds[i], F_GETFD, 0);
        if (fdfl >= 0) (void)fcntl(fds[i], F_SETFD, fdfl | FD_CLOEXEC);
    }
    wl_data_offer_receive(cs->sel_offer, cs->sel_mime, fds[1]);
    close(fds[1]);
    if (wl_display_flush(s->wl_dpy) < 0 && errno != EAGAIN) {
        close(fds[0]);
        shell_die(s);
        return 0uLL;
    }
    uint8_t *tmp = NULL;
    size_t got_len = 0u, got_cap = 0u;
    bool eof = false, failed = false;
    uint64_t start_ns = mono_ns();
    uint64_t deadline = start_ns + WL_CLIP_TIMEOUT_NS;
    uint64_t hard_end = start_ns + WL_CLIP_HARD_TIMEOUT_NS;
    while (!eof && !failed) {
        uint64_t now = mono_ns();
        if (now >= deadline) break;
        int rem = (int)((deadline - now + 999999uLL) / 1000000uLL);
        if (rem > 50) rem = 50;
        struct pollfd pfd = { .fd = fds[0], .events = POLLIN };
        int pr = poll(&pfd, 1, rem);
        if (pr < 0 && errno == EINTR) continue;
        if (pr <= 0) break;
        if (pfd.revents & (POLLERR | POLLNVAL)) { failed = true; break; }
        if (pfd.revents & (POLLIN | POLLHUP)) {
            bool grew = false;
            for (;;) {
                if (got_len == WL_CLIP_MAX) {
                    uint8_t extra = 0u;
                    ssize_t er = read(fds[0], &extra, 1u);
                    if (er == 0) { eof = true; break; }
                    if (er > 0) { failed = true; break; }
                    if (errno == EINTR) continue;
                    if (errno == EAGAIN || errno == EWOULDBLOCK) break;
                    failed = true;
                    break;
                }
                if (got_cap - got_len < 4096u) {
                    size_t ncap = got_cap > 0u ? got_cap * 2u : 4096u;
                    if (ncap > WL_CLIP_MAX) ncap = WL_CLIP_MAX;
                    uint8_t *nbuf = realloc(tmp, ncap);
                    if (!nbuf) { failed = true; break; }
                    tmp = nbuf;
                    got_cap = ncap;
                }
                ssize_t rd = read(fds[0], tmp + got_len, got_cap - got_len);
                if (rd > 0) {
                    got_len += (size_t)rd;
                    grew = true;
                    continue;
                }
                if (rd == 0) { eof = true; break; }
                if (errno == EINTR) continue;
                if (errno == EAGAIN || errno == EWOULDBLOCK) break;
                failed = true;
                break;
            }
            if (grew) {
                uint64_t ext = mono_ns() + WL_CLIP_TIMEOUT_NS;
                deadline = ext < hard_end ? ext : hard_end;
            }
        }
    }
    close(fds[0]);
    if (failed || !eof || !tmp || got_len == 0u) {
        free(tmp);
        return 0uLL;
    }
    if (!out || cap == 0uLL) {
        cs->pend = tmp;
        cs->pend_len = got_len;
        cs->pend_ns = mono_ns();
        return (uint64_t)got_len;
    }
    uint64_t ret = wl_clip_copy_out(tmp, got_len, out, cap);
    free(tmp);
    return ret;
}

#else
typedef int ui_linux_wayland_stub_t;
#endif
