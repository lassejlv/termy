// In-process native Linux shell dispatcher for ui (pkg/ui/linux/shell_linux.c), the counterpart
// of mac/shell_mac.m behind the same entry points. Owns the generation-tagged handle table,
// coalescing event inbox, wake pipe, shared XKB key decoding, scale snapping, headless runner,
// and public blood_linux_* / blood_ui_* entry points; delegates protocol specifics to
// wayland_linux.c (Wayland xdg-shell + text-input-v3) and x11_linux.c (XCB + RandR).
#define _POSIX_C_SOURCE 200809L
#include "ui_linux.h"
#include "../ui_ime.h"
#include "../ui_inbox.h"

#if UI_LINUX_HAS_SHELL
UI_LINUX_DEP_LIB("wayland-client");
UI_LINUX_DEP_LIB("xkbcommon");
UI_LINUX_DEP_LIB("xcb");
#if defined(__has_include)
#  if __has_include(<xcb/randr.h>)
#    define UI_LINUX_HAS_XRANDR 1
#    include <xcb/randr.h>
UI_LINUX_DEP_LIB("xcb-randr");
#  endif
#endif
#ifndef UI_LINUX_HAS_XRANDR
#  define UI_LINUX_HAS_XRANDR 0
#endif
#ifndef UI_LINUX_A11Y_ENABLED
#define UI_LINUX_A11Y_ENABLED 0
#endif
#include "../ui_host_table.h"
#include "../ui_shell_core.h"

#ifndef UI_LINUX_SHELL_SEPARATE_TU
#define UI_LINUX_SHELL_UNITY 1
#endif
#include "shell_linux.h"
// Termy: themed pointer shapes.
#if UI_LINUX_HAS_XCB_CURSOR
UI_LINUX_DEP_LIB("xcb-cursor");
#endif
#if UI_LINUX_HAS_WL_CURSOR
UI_LINUX_DEP_LIB("wayland-cursor");
#endif

_Static_assert(EV_TICK == UI_INBOX_EV_TICK, "EV_TICK must match UI_INBOX_EV_TICK");
_Static_assert(EV_RESIZE == UI_INBOX_EV_RESIZE, "EV_RESIZE must match UI_INBOX_EV_RESIZE");
_Static_assert(EV_MOVE == UI_INBOX_EV_MOVE, "EV_MOVE must match UI_INBOX_EV_MOVE");
_Static_assert(EV_DOWN == UI_INBOX_EV_DOWN, "EV_DOWN must match UI_INBOX_EV_DOWN");
_Static_assert(EV_UP == UI_INBOX_EV_UP, "EV_UP must match UI_INBOX_EV_UP");
_Static_assert(EV_SCROLL == UI_INBOX_EV_SCROLL, "EV_SCROLL must match UI_INBOX_EV_SCROLL");
_Static_assert(EV_KEY == UI_INBOX_EV_KEY, "EV_KEY must match UI_INBOX_EV_KEY");
_Static_assert(EV_TEXT == UI_INBOX_EV_TEXT, "EV_TEXT must match UI_INBOX_EV_TEXT");
_Static_assert(EV_QUIT == UI_INBOX_EV_QUIT, "EV_QUIT must match UI_INBOX_EV_QUIT");

static UiHostTable g_shells = UI_HOST_TABLE_INIT;

#define BORROW_SHELL(var, host) UI_HOST_BORROW(LinuxShell, var, &g_shells, (host))

static _Thread_local bool tl_linux_in_live_cb = false;

// Leaf lock guarding the per-slot generation handle, shell pointer and synthetic resize flag, so a
// slot lookup can read or update s->core live-poll depth without pinning s's lifetime. Lock order is
// always s->mu -> g_linux_slot_mu; never take s->mu or g_shells here.
static pthread_mutex_t g_linux_slot_mu = PTHREAD_MUTEX_INITIALIZER;
static uint64_t g_linux_slot_handle[UI_MAX_WINDOWS];
static LinuxShell *g_linux_shell_at[UI_MAX_WINDOWS];
static bool g_linux_resize_synthetic[UI_MAX_WINDOWS];
#if UI_LINUX_HAS_ATSPI && UI_LINUX_A11Y_ENABLED
static pthread_mutex_t g_linux_a11y_mu = PTHREAD_MUTEX_INITIALIZER;
#endif

static uint32_t linux_host_slot(uint64_t host) {
    uint32_t slot = 0u;
    if (!ui_host_table_decode(host, &slot) || slot >= UI_MAX_WINDOWS) return UI_MAX_WINDOWS;
    return slot;
}

static void linux_clear_resize_synthetic(const LinuxShell *s) {
    if (!s) return;
    pthread_mutex_lock(&g_linux_slot_mu);
    for (uint32_t i = 0u; i < UI_MAX_WINDOWS; i++) {
        if (g_linux_shell_at[i] == s) g_linux_resize_synthetic[i] = false;
    }
    pthread_mutex_unlock(&g_linux_slot_mu);
}

static void linux_set_resize_synthetic(uint64_t host, const LinuxShell *s, bool val) {
    if (!s) return;
    uint32_t slot = linux_host_slot(host);
    pthread_mutex_lock(&g_linux_slot_mu);
    if (slot < UI_MAX_WINDOWS && g_linux_slot_handle[slot] == host && g_linux_shell_at[slot] == s) {
        g_linux_resize_synthetic[slot] = val;
    }
    pthread_mutex_unlock(&g_linux_slot_mu);
}

static bool linux_is_resize_synthetic(uint64_t host, const LinuxShell *s) {
    uint32_t slot = linux_host_slot(host);
    bool val = false;
    pthread_mutex_lock(&g_linux_slot_mu);
    if (slot < UI_MAX_WINDOWS && g_linux_slot_handle[slot] == host && g_linux_shell_at[slot] == s) {
        val = g_linux_resize_synthetic[slot];
    }
    pthread_mutex_unlock(&g_linux_slot_mu);
    return val;
}

// Caller holds s->mu.
static void linux_patch_synthetic_resize_locked(uint64_t host, LinuxShell *s) {
    if (!s || !linux_is_resize_synthetic(host, s)) return;
    for (uint32_t idx = s->head; idx != s->tail; idx = (idx + 1u) % INBOX_CAP) {
        if (s->inbox[idx].kind == EV_RESIZE && s->inbox[idx].mods == 0u) {
            s->inbox[idx].a = (int32_t)(s->w_pt * 16u);
            s->inbox[idx].b = (int32_t)(s->h_pt * 16u);
            break;
        }
    }
}

static bool linux_live_enter(uint64_t host) {
    if (host == 0uLL) return false;
    uint32_t slot = linux_host_slot(host);
    if (slot >= UI_MAX_WINDOWS) return false;
    bool ok = false;
    {
        BORROW_SHELL(s, host);
        if (s) {
            pthread_mutex_lock(&g_linux_slot_mu);
            if (g_linux_slot_handle[slot] == host && g_linux_shell_at[slot] == s) {
                ok = ui_shell_core_live_enter(&s->core);
            }
            pthread_mutex_unlock(&g_linux_slot_mu);
        }
    }
    return ok;
}

static void linux_live_leave(uint64_t host) {
    uint32_t slot = linux_host_slot(host);
    if (slot >= UI_MAX_WINDOWS) return;
    pthread_mutex_lock(&g_linux_slot_mu);
    if (g_linux_slot_handle[slot] == host && g_linux_shell_at[slot] != NULL) {
        (void)ui_shell_core_live_leave(&g_linux_shell_at[slot]->core);
    }
    pthread_mutex_unlock(&g_linux_slot_mu);
}

static bool linux_live_is_active(uint64_t host, const LinuxShell *s) {
    uint32_t slot = linux_host_slot(host);
    bool active = false;
    pthread_mutex_lock(&g_linux_slot_mu);
    if (slot < UI_MAX_WINDOWS) {
        active = (g_linux_slot_handle[slot] == host && g_linux_shell_at[slot] == s &&
                  ui_shell_core_live_active(&s->core));
    }
    pthread_mutex_unlock(&g_linux_slot_mu);
    return active;
}

UI_LINUX_INTERNAL uint64_t mono_ns(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000000000uLL + (uint64_t)ts.tv_nsec;
}

static bool push_core_locked(LinuxShell *s, HostEvent ev) {
    if (s->head != s->tail) {
        uint32_t last = (s->tail + INBOX_CAP - 1u) % INBOX_CAP;
        HostEvent *prev = &s->inbox[last];
        if (ev.kind == EV_RESIZE && prev->kind == EV_RESIZE && prev->mods == ev.mods) {
            prev->a = ev.a;
            prev->b = ev.b;
            prev->t_ns = ev.t_ns;
#if UI_LINUX_HAS_SHELL
            if (ev.mods == 0u) linux_clear_resize_synthetic(s);
#endif
            return true;
        }
        if (ev.kind == EV_MOVE && prev->kind == EV_MOVE && prev->mods == ev.mods) {
            prev->a = ev.a;
            prev->b = ev.b;
            prev->t_ns = ev.t_ns;
            return true;
        }
        if (ev.kind == EV_TICK
            && prev->kind == EV_TICK && prev->mods == ev.mods && prev->a == ev.a && prev->b == ev.b) {
            prev->t_ns = ev.t_ns;
            return true;
        }
    }
    uint32_t next = (s->tail + 1u) % INBOX_CAP;
    if (next == s->head) {
        if (ev.kind == EV_QUIT) return false;
        if (!ui_inbox_is_never_drop(ev.kind)) return false;
        if (!ui_inbox_evict_one(s->inbox, INBOX_CAP, s->head, &s->tail)) return false;
        next = (s->tail + 1u) % INBOX_CAP;
    }
    s->inbox[s->tail] = ev;
    s->tail = next;
#if UI_LINUX_HAS_SHELL
    if (ev.kind == EV_RESIZE && ev.mods == 0u) linux_clear_resize_synthetic(s);
#endif
    return true;
}

static bool push_locked(LinuxShell *s, HostEvent ev) {
    if (ev.kind == EV_QUIT) {
        if (!s->quit_pending && push_core_locked(s, ev)) return true;
        ui_inbox_latch_quit(&s->quit_pending, &s->quit_pending_mods, &s->quit_pending_ns, ev.mods, ev.t_ns);
        return true;
    }
    return push_core_locked(s, ev);
}

static bool flush_quit_locked(LinuxShell *s) {
    if (!s->quit_pending) return false;
    if (push_core_locked(s, (HostEvent){ .kind = EV_QUIT, .mods = s->quit_pending_mods, .t_ns = s->quit_pending_ns })) {
        s->quit_pending = false;
        s->quit_pending_mods = 0u;
        s->quit_pending_ns = 0uLL;
        return true;
    }
    return false;
}

static void push(LinuxShell *s, HostEvent ev) {
    pthread_mutex_lock(&s->mu);
    (void)push_locked(s, ev);
    pthread_mutex_unlock(&s->mu);
}

static void signal_wake(LinuxShell *s) {
    if (!s || s->wake_fds[1] < 0) return;
    if (!ui_shell_wake_claim(&s->core.wake)) return;
    uint8_t one = 1u;
    for (;;) {
        ssize_t wr = write(s->wake_fds[1], &one, 1);
        if (wr == 1) return;
        if (wr < 0 && errno == EINTR) continue;
        if (!(wr < 0 && (errno == EAGAIN || errno == EWOULDBLOCK))) {
            ui_shell_wake_cancel(&s->core.wake);
        }
        return;
    }
}

static void wake_shell_for_close(void *ptr) {
    LinuxShell *s = (LinuxShell *)ptr;
    if (!s) return;
    if (s->mu_init) {
        pthread_mutex_lock(&s->mu);
        (void)ui_shell_core_begin_close(&s->core);
        pthread_mutex_unlock(&s->mu);
    } else {
        (void)ui_shell_core_begin_close(&s->core);
    }
    if (s->wake_fds[1] >= 0) {
        uint8_t one = 1u;
        for (;;) {
            ssize_t wr = write(s->wake_fds[1], &one, 1);
            if (wr == 1 || (wr < 0 && errno != EINTR)) break;
        }
    }
}

// Drain the pipe before clearing the wake flag so a byte written by a concurrent signal_wake after
// the clear cannot be consumed while the wake stays pending (lost-wake race). Every caller checks
// the inbox before it sleeps again, so any post coalesced before the clear is still observed.
UI_LINUX_INTERNAL void drain_wake(LinuxShell *s) {
    if (!s) return;
    if (s->wake_fds[0] >= 0) {
        uint8_t buf[64];
        for (;;) {
            ssize_t rd = read(s->wake_fds[0], buf, sizeof(buf));
            if (rd > 0) continue;
            if (rd < 0 && errno == EINTR) continue;
            break;
        }
    }
    ui_shell_wake_clear(&s->core.wake);
}

// Keyboard focus reaching or leaving the window, sent once per change as the Mac's key-window events.
UI_LINUX_INTERNAL void set_focus(LinuxShell *s, bool on) {
    if (s->focused == on) return;
    s->focused = on;
    if (!on) memset(s->down, 0, sizeof(s->down));
    push(s, (HostEvent){ .kind = on ? EV_FOCUS : EV_BLUR, .t_ns = mono_ns() });
}

UI_LINUX_INTERNAL int32_t clamp_fp16(double v) {
    if (!isfinite(v)) return 0;
    double scaled = v * 16.0;
    if (scaled < -160000000.0) return -160000000;
    if (scaled > 160000000.0) return 160000000;
    return (int32_t)llround(scaled);
}

UI_LINUX_INTERNAL void push_point(LinuxShell *s, uint32_t kind, uint32_t mods, double x_pt, double y_pt) {
    push(s, (HostEvent){ .kind = kind, .mods = mods, .a = clamp_fp16(x_pt), .b = clamp_fp16(y_pt), .t_ns = mono_ns() });
}

UI_LINUX_INTERNAL float ui_scale_of(const LinuxShell *s) {
    return (s && s->ui_scale > 0.0f) ? s->ui_scale : 1.0f;
}

UI_LINUX_INTERNAL float effective_scale(const LinuxShell *s) {
    float bs = (s && s->scale > 0.0f) ? s->scale : 1.0f;
    return bs * ui_scale_of(s);
}

static uint32_t gpu_px_for_pt(uint32_t pt, float es) {
    float f = roundf((float)pt * es);
    if (!(f >= 1.0f)) return 1u;
    if (f > 8192.0f) return 8192u;
    return (uint32_t)f;
}

// Snap a logical extent so wgpu's roundf(pt * es) pixel count stays divisible by Wayland's
// integer wl_surface buffer_scale (preventing fatal WL_SURFACE_ERROR_INVALID_SIZE).
static uint32_t snap_pt_for_buffer_scale(uint32_t pt, float es, uint32_t bs) {
    if (pt < 1u) pt = 1u;
    if (pt > 16384u) pt = 16384u;
    if (bs <= 1u || gpu_px_for_pt(pt, es) % bs == 0u) return pt;
    for (uint32_t d = 1u; d <= bs * 4u; d++) {
        if (pt <= 16384u - d && gpu_px_for_pt(pt + d, es) % bs == 0u) return pt + d;
        if (pt > d && gpu_px_for_pt(pt - d, es) % bs == 0u) return pt - d;
    }
    return pt;
}

static void compute_wayland_gpu_dims(
    uint32_t w_pt, uint32_t h_pt, float es, uint32_t comp_ver, float out_scale,
    uint32_t *gw_out, uint32_t *gh_out, float *es_out, int32_t *bs_out
) {
    uint32_t gw = w_pt < 1u ? 1u : (w_pt > 16384u ? 16384u : w_pt);
    uint32_t gh = h_pt < 1u ? 1u : (h_pt > 16384u ? 16384u : h_pt);
    float out_es = es;
    float px_scale = (isfinite(es) && es >= 0.25f) ? es : 1.0f;
    int32_t want_bs = (comp_ver >= 3u && out_scale >= 1.0f) ? (int32_t)out_scale : 1;
    if (want_bs < 1) want_bs = 1;
    if (want_bs > 4) want_bs = 4;
    if (want_bs > 1) {
        uint32_t ubs = (uint32_t)want_bs;
        gw = snap_pt_for_buffer_scale(gw, px_scale, ubs);
        gh = snap_pt_for_buffer_scale(gh, px_scale, ubs);
        if (gpu_px_for_pt(gw, px_scale) % ubs != 0u || gpu_px_for_pt(gh, px_scale) % ubs != 0u) {
            // Near-integer fractional ui_scale (e.g. 1.015x) or 8192 % 3 != 0 can lack a nearby
            // multiple; fall back to exact integer buffer_scale so swapchain px is always divisible
            // by want_bs without resizing the Wayland surface by 2x.
            uint32_t max_pt = 8192u / ubs;
            gw = w_pt < 1u ? 1u : (w_pt > max_pt ? max_pt : w_pt);
            gh = h_pt < 1u ? 1u : (h_pt > max_pt ? max_pt : h_pt);
            out_es = (float)want_bs;
        }
    }
    *gw_out = gw;
    *gh_out = gh;
    *es_out = out_es;
    *bs_out = want_bs;
}

static void wayland_gpu_dims(LinuxShell *s, float es, uint32_t *gw_out, uint32_t *gh_out, float *es_out) {
    int32_t want_bs = 1;
    if (s->w.viewport) {
        // Termy: buffers in whole pixels at any scale; the viewport names the surface's size.
        float us = ui_scale_of(s);
        *gw_out = s->w_pt;
        *gh_out = s->h_pt;
        *es_out = es;
        wp_viewport_set_destination(s->w.viewport, (int32_t)fmaxf(1.0f, roundf((float)s->w_pt * us)), (int32_t)fmaxf(1.0f, roundf((float)s->h_pt * us)));
        return;
    }
    compute_wayland_gpu_dims(s->w_pt, s->h_pt, es, s->wl_comp_ver, s->scale, gw_out, gh_out, es_out, &want_bs);
    if (s->wl_surf && s->wl_comp_ver >= 3u && s->wl_buffer_scale != want_bs) {
        wl_surface_set_buffer_scale(s->wl_surf, want_bs);
        s->wl_buffer_scale = want_bs;
    }
}

UI_LINUX_INTERNAL void resize_gpu_for_shell(LinuxShell *s) {
    if (!s || !s->gpu) return;
    float es = effective_scale(s);
    uint32_t gw = s->w_pt;
    uint32_t gh = s->h_pt;
    if (s->kind == UI_SURFACE_WAYLAND) wayland_gpu_dims(s, es, &gw, &gh, &es);
    ui_gpu_resize(s->gpu, gw, gh, es);
}

#if UI_LINUX_HAS_TEXT_INPUT
UI_LINUX_INTERNAL bool ui_linux_push_locked(LinuxShell *s, HostEvent ev) {
    return push_locked(s, ev);
}
#endif

UI_LINUX_INTERNAL void ui_linux_push(LinuxShell *s, HostEvent ev) {
    push(s, ev);
}

UI_LINUX_INTERNAL void ui_linux_request_repaint(LinuxShell *s) {
    if (!s) return;
    bool wake = false;
    pthread_mutex_lock(&s->mu);
    if (!atomic_load_explicit(&s->dead, memory_order_acquire) && ui_shell_core_is_visible(&s->core)) {
        wake = !s->repaint_pending && s->w_pt > 0u && s->h_pt > 0u;
        s->repaint_pending = true;
    }
    pthread_mutex_unlock(&s->mu);
    if (wake) signal_wake(s);
}

UI_LINUX_INTERNAL void ui_linux_wayland_gpu_dims(LinuxShell *s, float es, uint32_t *gw_out, uint32_t *gh_out, float *es_out) {
    wayland_gpu_dims(s, es, gw_out, gh_out, es_out);
}

#if UI_LINUX_HAS_TEXT_INPUT
UI_LINUX_INTERNAL void ui_linux_ime_queue_commit_locked(LinuxShell *s, const uint8_t *bytes, uint32_t len, bool composed, uint64_t ts) {
    UiImeCommitQueue *q = &s->ime_commits;
    uint32_t queued = ui_ime_commit_queue_push(q, bytes, len);
    if (queued > 0u) {
        int32_t first = (int32_t)ui_utf8_first_scalar(bytes, queued);
        if (!push_locked(s, (HostEvent){
            .kind = UI_EV_COMMIT,
            .mods = composed ? UI_COMMIT_COMPOSED : 0u,
            .a = (int32_t)queued,
            .b = first,
            .t_ns = ts,
        })) {
            ui_ime_commit_queue_unpush(q);
        }
    }
}
#endif

UI_LINUX_INTERNAL void set_size(LinuxShell *s, uint32_t w, uint32_t h) {
    if (w < 1u || h < 1u) return;
    if (w > 16384u) w = 16384u;
    if (h > 16384u) h = 16384u;
    if (w == s->w_pt && h == s->h_pt) return;
    s->w_pt = w;
    s->h_pt = h;
    resize_gpu_for_shell(s);
    push(s, (HostEvent){ .kind = EV_RESIZE, .a = (int32_t)(w * 16u), .b = (int32_t)(h * 16u), .t_ns = mono_ns() });
}

// The compositor or X server has gone: tell the host to quit, once, and never poll the dead fd again.
UI_LINUX_INTERNAL void shell_die(LinuxShell *s) {
    pthread_mutex_lock(&s->mu);
    if (atomic_load_explicit(&s->dead, memory_order_acquire)) {
        pthread_mutex_unlock(&s->mu);
        return;
    }
    atomic_store_explicit(&s->dead, true, memory_order_release);
    HostEvent quit = { .kind = EV_QUIT, .t_ns = mono_ns() };
    (void)push_locked(s, quit);
    pthread_mutex_unlock(&s->mu);
}

// The HostEvent key code of a named key (pkg/ui/shell_core.blood's mac_key reads the same table):
// Tab 9, Enter 13, Escape 27, Backspace 127, Space 32, arrows 0xF700..0xF703, function keys
// 0xF704..0xF70F (F1..F12), and navigation/edit keys 0xF728..0xF72D (Delete, Home, End, PageUp,
// PageDown); 0 for any other key.
static int32_t named_key_code(xkb_keysym_t sym) {
    switch (sym) {
        case XKB_KEY_Tab: case XKB_KEY_ISO_Left_Tab: return 9;
        case XKB_KEY_Return: case XKB_KEY_KP_Enter: return 13;
        case XKB_KEY_Escape: return 27;
        case XKB_KEY_BackSpace: return 127;
        case XKB_KEY_space: return 32;
        case XKB_KEY_Up: return 0xF700;
        case XKB_KEY_Down: return 0xF701;
        case XKB_KEY_Left: return 0xF702;
        case XKB_KEY_Right: return 0xF703;
        case XKB_KEY_F1:  return UI_KEY_F1;
        case XKB_KEY_F2:  return UI_KEY_F2;
        case XKB_KEY_F3:  return UI_KEY_F3;
        case XKB_KEY_F4:  return UI_KEY_F4;
        case XKB_KEY_F5:  return UI_KEY_F5;
        case XKB_KEY_F6:  return UI_KEY_F6;
        case XKB_KEY_F7:  return UI_KEY_F7;
        case XKB_KEY_F8:  return UI_KEY_F8;
        case XKB_KEY_F9:  return UI_KEY_F9;
        case XKB_KEY_F10: return UI_KEY_F10;
        case XKB_KEY_F11: return UI_KEY_F11;
        case XKB_KEY_F12: return UI_KEY_F12;
        // Termy: Insert and F13..F24 at AppKit's codes for them.
        case XKB_KEY_Insert: case XKB_KEY_KP_Insert: return 0xF727;
        case XKB_KEY_F13: case XKB_KEY_F14: case XKB_KEY_F15: case XKB_KEY_F16:
        case XKB_KEY_F17: case XKB_KEY_F18: case XKB_KEY_F19: case XKB_KEY_F20:
        case XKB_KEY_F21: case XKB_KEY_F22: case XKB_KEY_F23: case XKB_KEY_F24:
            return 0xF710 + (int32_t)(sym - XKB_KEY_F13);
        case XKB_KEY_KP_Up: return 0xF700;
        case XKB_KEY_KP_Down: return 0xF701;
        case XKB_KEY_KP_Left: return 0xF702;
        case XKB_KEY_KP_Right: return 0xF703;
        case XKB_KEY_Delete: case XKB_KEY_KP_Delete: return 0xF728;
        case XKB_KEY_Home: case XKB_KEY_KP_Home: return 0xF729;
        case XKB_KEY_End: case XKB_KEY_KP_End: return 0xF72B;
        case XKB_KEY_Page_Up: case XKB_KEY_KP_Page_Up: return 0xF72C;
        case XKB_KEY_Page_Down: case XKB_KEY_KP_Page_Down: return 0xF72D;
        // Termy: AppKit's codes for the rest of the row, and two of our own for the lock keys.
        case XKB_KEY_Print: case XKB_KEY_Sys_Req: return 0xF72E;
        case XKB_KEY_Scroll_Lock: return 0xF72F;
        case XKB_KEY_Pause: case XKB_KEY_Break: return 0xF730;
        case XKB_KEY_Menu: return 0xF735;
        case XKB_KEY_Caps_Lock: return 0xF7F0;
        case XKB_KEY_Num_Lock: return 0xF7F1;
        default: return 0;
    }
}

UI_LINUX_INTERNAL uint32_t xkb_mods(struct xkb_state *st) {
    uint32_t m = 0;
    if (xkb_state_mod_name_is_active(st, XKB_MOD_NAME_CTRL, XKB_STATE_MODS_EFFECTIVE) > 0) m |= MOD_PRIMARY;
    if (xkb_state_mod_name_is_active(st, XKB_MOD_NAME_SHIFT, XKB_STATE_MODS_EFFECTIVE) > 0) m |= MOD_SHIFT;
    if (xkb_state_mod_name_is_active(st, XKB_MOD_NAME_ALT, XKB_STATE_MODS_EFFECTIVE) > 0) m |= MOD_ALT;
    if (xkb_state_mod_name_is_active(st, XKB_MOD_NAME_LOGO, XKB_STATE_MODS_EFFECTIVE) > 0) m |= MOD_SUPER;
    return m;
}

// Termy: Caps Lock and Num Lock as key event bits.
static uint32_t lock_bits(struct xkb_state *st) {
    uint32_t m = 0;
    if (xkb_state_mod_name_is_active(st, XKB_MOD_NAME_CAPS, XKB_STATE_MODS_EFFECTIVE) > 0) m |= MOD_CAPS_LOCK;
    if (xkb_state_mod_name_is_active(st, XKB_MOD_NAME_NUM, XKB_STATE_MODS_EFFECTIVE) > 0) m |= MOD_NUM_LOCK;
    return m;
}

// Termy: a key event's hardware half: the xkb keycode in bits 0..10, and above it the character
// the key types on the active layout with no modifiers held.
static int32_t key_bits(LinuxShell *s) {
    uint32_t kc = s->cur_kc & 2047u;
    uint32_t base = 0u;
    if (kc != 0u && s->xkb_map) {
        const xkb_keysym_t *syms = NULL;
        xkb_layout_index_t layout = xkb_state_key_get_layout(s->xkb_st, kc);
        if (layout != XKB_LAYOUT_INVALID && xkb_keymap_key_get_syms_by_level(s->xkb_map, kc, layout, 0, &syms) == 1) {
            base = xkb_keysym_to_utf32(syms[0]);
            if (base < 32u || base == 127u) base = 0u;
        }
    }
    return (int32_t)(kc | (base << 11u));
}

// Termy: the modifier bit a modifier key holds, or 0 for any other key.
static uint32_t modifier_of(xkb_keysym_t sym, bool *is_modifier) {
    *is_modifier = true;
    switch (sym) {
        case XKB_KEY_Shift_L: case XKB_KEY_Shift_R: return MOD_SHIFT;
        case XKB_KEY_Control_L: case XKB_KEY_Control_R: return MOD_PRIMARY;
        case XKB_KEY_Alt_L: case XKB_KEY_Alt_R: case XKB_KEY_Meta_L: case XKB_KEY_Meta_R: return MOD_ALT;
        case XKB_KEY_Super_L: case XKB_KEY_Super_R: return MOD_SUPER;
        case XKB_KEY_Hyper_L: case XKB_KEY_Hyper_R:
        case XKB_KEY_ISO_Level3_Shift: case XKB_KEY_ISO_Level5_Shift: return 0u;
        default: *is_modifier = false; return 0u;
    }
}

// Termy: feeds a pressed key to the locale's Compose table. True when it swallowed the key (a dead
// key, or the end of a sequence, whose text it commits).
static bool compose_key(LinuxShell *s, xkb_keysym_t sym) {
#if UI_LINUX_HAS_TEXT_INPUT
    if (!s->compose_table && s->xkb_ctx) {
        const char *loc = getenv("LC_ALL");
        if (!loc || !loc[0]) loc = getenv("LC_CTYPE");
        if (!loc || !loc[0]) loc = getenv("LANG");
        if (!loc || !loc[0] || strcmp(loc, "C") == 0 || strcmp(loc, "POSIX") == 0) loc = "en_US.UTF-8";
        s->compose_table = xkb_compose_table_new_from_locale(s->xkb_ctx, loc, XKB_COMPOSE_COMPILE_NO_FLAGS);
        if (!s->compose_table) s->compose_table = xkb_compose_table_new_from_locale(s->xkb_ctx, "en_US.UTF-8", XKB_COMPOSE_COMPILE_NO_FLAGS);
        if (s->compose_table) s->compose = xkb_compose_state_new(s->compose_table, XKB_COMPOSE_STATE_NO_FLAGS);
    }
    if (!s->compose || xkb_compose_state_feed(s->compose, sym) != XKB_COMPOSE_FEED_ACCEPTED) return false;
    switch (xkb_compose_state_get_status(s->compose)) {
        case XKB_COMPOSE_COMPOSING: return true;
        case XKB_COMPOSE_CANCELLED: xkb_compose_state_reset(s->compose); return true;
        case XKB_COMPOSE_COMPOSED: {
            char out[64];
            int n = xkb_compose_state_get_utf8(s->compose, out, sizeof(out));
            xkb_compose_state_reset(s->compose);
            if (n > 0 && (size_t)n < sizeof(out)) {
                pthread_mutex_lock(&s->mu);
                ui_linux_ime_queue_commit_locked(s, (const uint8_t *)out, (uint32_t)n, true, mono_ns());
                pthread_mutex_unlock(&s->mu);
            }
            return true;
        }
        case XKB_COMPOSE_NOTHING: default: return false;
    }
#else
    (void)s; (void)sym;
    return false;
#endif
}

static uint64_t toggle_fullscreen(LinuxShell *s);

static inline uint32_t linux_key_event_mods(uint32_t mods, bool is_repeat) {
    return is_repeat ? (mods | MOD_REPEAT) : mods;
}

// One resolved keysym (with its Unicode scalar for plain text, or 0) as a HostEvent.
UI_LINUX_INTERNAL void key_down_sym_repeat(LinuxShell *s, xkb_keysym_t sym, uint32_t text_ch, bool is_repeat) {
    if (!s->xkb_st) return;
    uint32_t mods = xkb_mods(s->xkb_st);
    uint32_t ev_mods = linux_key_event_mods(mods, is_repeat) | lock_bits(s->xkb_st);
    uint64_t ts = mono_ns();
    int32_t named = named_key_code(sym);
    int32_t hw = key_bits(s);
    bool is_modifier = false;
    uint32_t bit = modifier_of(sym, &is_modifier);
    // Termy: no chord belongs to the shell here. Upstream quit on Ctrl+Q and went full screen on
    // F11, and a terminal's programs need both.
    if (is_modifier) {
        push(s, (HostEvent){ .kind = EV_MODS, .mods = ev_mods | bit, .b = hw, .t_ns = ts });
    } else if ((mods & (MOD_PRIMARY | MOD_SUPER)) == 0 && compose_key(s, sym)) {
        // a dead key, or the text a sequence made, already on its way
    } else if (named != 0) {
        s->down[(s->cur_kc >> 3u) & 31u] |= (uint8_t)(1u << (s->cur_kc & 7u));
        push(s, (HostEvent){ .kind = EV_KEY, .mods = ev_mods, .a = named, .b = hw, .t_ns = ts });
    } else if ((mods & (MOD_PRIMARY | MOD_SUPER)) != 0) {
        // Ctrl or Super chords name the key as pressed, lowercase, so Ctrl+K is 'k' with or without Shift.
        uint32_t ch = xkb_keysym_to_utf32(sym);
        if (ch >= 'A' && ch <= 'Z') ch += 32u;
        s->down[(s->cur_kc >> 3u) & 31u] |= (uint8_t)(1u << (s->cur_kc & 7u));
        if (ch >= 32u && ch < 0xF700u) push(s, (HostEvent){ .kind = EV_KEY, .mods = ev_mods, .a = (int32_t)ch, .b = hw, .t_ns = ts });
    } else {
        // Typed text: the character with Shift and Alt applied; a key that types nothing is not text.
        uint32_t ch = text_ch;
        if (ch >= 32u && ch != 127u && (ch < 0xD800u || ch > 0xDFFFu) && (ch < 0xF700u || ch > 0xF8FFu) && ch <= 0x10FFFFu) {
            s->down[(s->cur_kc >> 3u) & 31u] |= (uint8_t)(1u << (s->cur_kc & 7u));
            push(s, (HostEvent){ .kind = EV_TEXT, .mods = ev_mods, .a = hw, .b = (int32_t)ch, .t_ns = ts });
        }
    }
}

// One pressed key (an xkb keycode) as the HostEvent the Mac host would send for it.
UI_LINUX_INTERNAL void key_down_repeat(LinuxShell *s, uint32_t key, bool is_repeat) {
    if (!s->xkb_st) return;
    s->cur_kc = key;
    xkb_keysym_t sym = xkb_state_key_get_one_sym(s->xkb_st, key);
    key_down_sym_repeat(s, sym, xkb_state_key_get_utf32(s->xkb_st, key), is_repeat);
}

UI_LINUX_INTERNAL void key_down(LinuxShell *s, uint32_t key) {
    key_down_repeat(s, key, false);
}

// Termy: a released key, which upstream never reported on Linux.
UI_LINUX_INTERNAL void key_up(LinuxShell *s, uint32_t key) {
    if (!s->xkb_st) return;
    s->cur_kc = key;
    xkb_keysym_t sym = xkb_state_key_get_one_sym(s->xkb_st, key);
    uint32_t mods = xkb_mods(s->xkb_st) | lock_bits(s->xkb_st);
    int32_t hw = key_bits(s);
    bool is_modifier = false;
    uint32_t bit = modifier_of(sym, &is_modifier);
    if (is_modifier) {
        push(s, (HostEvent){ .kind = EV_MODS, .mods = mods & ~bit, .b = hw, .t_ns = mono_ns() });
        return;
    }
    uint8_t bit_of = (uint8_t)(1u << (key & 7u));
    if ((s->down[(key >> 3u) & 31u] & bit_of) == 0u) return;
    s->down[(key >> 3u) & 31u] &= (uint8_t)~bit_of;
    int32_t a = named_key_code(sym);
    if (a == 0) {
        uint32_t ch = xkb_keysym_to_utf32(sym);
        if (ch >= 'A' && ch <= 'Z') ch += 32u;
        if (ch >= 32u && ch != 127u && (ch < 0xF700u || ch > 0xF8FFu)) a = (int32_t)ch;
    }
    if (a > 0) push(s, (HostEvent){ .kind = UI_EV_KEY_UP, .mods = mods, .a = a, .b = hw, .t_ns = mono_ns() });
}

#ifdef UI_LINUX_SHELL_UNITY
#include "termy_linux.c"
#include "wayland_linux.c"
#include "x11_linux.c"
#include "x11_ime.c"
static int ms_until(uint64_t when, uint64_t now) {
    if (when <= now) return 0;
    uint64_t ms = (when - now + 999999uLL) / 1000000uLL;
    return ms > 2000u ? 2000 : (int)ms;
}

#include "termy_dbus.c"
#include "termy_window.c"
#endif

// --- Shared dispatch -------------------------------------------------------------------------

static uint64_t toggle_fullscreen(LinuxShell *s) {
    if (s->is_panel) return 0;
    if (s->kind == UI_SURFACE_WAYLAND) return wayland_toggle_fullscreen(s);
    if (s->kind == UI_SURFACE_XCB) return x11_toggle_fullscreen(s);
    return 0;
}

static bool linux_cmdline_arg_complete(const char *buf, size_t n, size_t cap, const char *arg) {
    if (n + 1u < cap) return true;
    if (!buf || !arg || arg < buf) return false;
    size_t off = (size_t)(arg - buf);
    if (off >= n) return false;
    return memchr(arg, '\0', n - off) != NULL;
}

static void parse_frames_arg(const char *arg, int *script_len, int *live_frame_limit) {
    if (!arg || !script_len || !live_frame_limit) return;
    char *endp = NULL;
    errno = 0;
    long v = strtol(arg, &endp, 10);
    if (errno == 0 && endp && endp != arg && *endp == '\0') {
        *script_len = v < 16 ? 16 : (v > 100000 ? 100000 : (int)v);
        *live_frame_limit = v < 1 ? 1 : (v > 100000 ? 100000 : (int)v);
    }
}

static bool linux_live_frame_step(int limit, uint32_t *presented, bool *quit_sent) {
    if (limit <= 0 || !presented || !quit_sent || *quit_sent) return false;
    if (*presented < (uint32_t)limit) (*presented)++;
    if (*presented >= (uint32_t)limit) {
        *quit_sent = true;
        return true;
    }
    return false;
}

static bool linux_live_drive_ticks(bool animating, int limit, bool quit_sent, bool hidden, bool dead) {
    return animating || (limit > 0 && !quit_sent && !hidden && !dead);
}

static void read_cmdline(LinuxShell *s) {
    FILE *f = fopen("/proc/self/cmdline", "rb");
    if (!f) return;
    char buf[8192];
    size_t n = fread(buf, 1, sizeof(buf) - 1, f);
    fclose(f);
    buf[n] = 0;
    const char *argv[256];
    int argc = 0;
    for (size_t i = 0; i < n && argc < 256; i++) {
        argv[argc++] = buf + i;
        while (i < n && buf[i]) i++;
    }
    for (int i = 1; i < argc; i++) {
        if (strcmp(argv[i], "--headless-render") == 0 && i + 1 < argc) {
            const char *arg = argv[++i];
            int wn = snprintf(s->png_buf, sizeof(s->png_buf), "%s", arg);
            if (wn > 0 && (size_t)wn < sizeof(s->png_buf) && n < sizeof(buf) - 1u) {
                s->png_path = s->png_buf;
            }
        } else if (strcmp(argv[i], "--headless-daemon") == 0) {
            s->headless_daemon = true;
            s->custom_headless = true;
        } else if (strcmp(argv[i], "--frames") == 0 && i + 1 < argc) {
            const char *arg = argv[++i];
            if (linux_cmdline_arg_complete(buf, n, sizeof(buf), arg)) {
                parse_frames_arg(arg, &s->script_len, &s->live_frame_limit);
            }
        }
    }
}

static void destroy_shell(LinuxShell *s, bool save_png);
uint64_t blood_linux_open_kind(uint64_t w, uint64_t h, const uint8_t *title, uint64_t title_len, uint64_t kind);
uint64_t blood_linux_set_visible(uint64_t host, uint64_t visible);

uint64_t blood_linux_open(uint64_t w, uint64_t h, const uint8_t *title, uint64_t title_len) {
    return blood_linux_open_kind(w, h, title, title_len, 0);
}

// Opens the window; with UI_WINDOW_START_HIDDEN it stays unmapped (no buffer reaches a Wayland
// surface, no map request an X11 one) until blood_linux_set_visible(host, 1).
uint64_t blood_linux_open_kind(uint64_t w, uint64_t h, const uint8_t *title, uint64_t title_len, uint64_t kind) {
    LinuxShell *s = calloc(1, sizeof(LinuxShell));
    if (!s) return 0;
    uint64_t base_kind = kind & UI_WINDOW_KIND_MASK;
    bool start_hidden = (kind & UI_WINDOW_START_HIDDEN) != 0;
    s->is_overlay = base_kind == UI_WINDOW_OVERLAY_HUD;
    s->is_panel = base_kind == UI_WINDOW_FLOATING_PANEL || s->is_overlay;
    s->no_key = (kind & UI_WINDOW_NO_KEY) != 0 || s->is_overlay;
    s->ignores_mouse = (kind & UI_WINDOW_IGNORES_MOUSE) != 0;
    s->activating = (kind & UI_WINDOW_ACTIVATING) != 0 && !s->no_key;
    if ((kind & UI_WINDOW_HEADLESS_DAEMON) != 0) {
        s->headless_daemon = true;
        s->custom_headless = true;
    }
    s->wake_fds[0] = -1;
    s->wake_fds[1] = -1;
    ui_shell_core_init(&s->core, !start_hidden);
    atomic_init(&s->dead, false);
    if (pthread_mutex_init(&s->mu, NULL) != 0) { free(s); return 0; }
    s->mu_init = true;
    if (pipe(s->wake_fds) == 0) {
        for (int i = 0; i < 2; i++) {
            int fl = fcntl(s->wake_fds[i], F_GETFL, 0);
            if (fl >= 0) (void)fcntl(s->wake_fds[i], F_SETFL, fl | O_NONBLOCK);
            int fdfl = fcntl(s->wake_fds[i], F_GETFD, 0);
            if (fdfl >= 0) (void)fcntl(s->wake_fds[i], F_SETFD, fdfl | FD_CLOEXEC);
        }
    }
    s->w_pt = w == 0uLL ? 800u : (w > 16384uLL ? 16384u : (uint32_t)w);
    s->h_pt = h == 0uLL ? 600u : (h > 16384uLL ? 16384u : (uint32_t)h);
    termy_take_options(s);
    s->ui_scale = 1.0f;
    s->script_len = 240;
    s->rep_rate = 25;
    s->rep_delay_ms = 400;
    size_t tl = 0u;
    if (title && title_len > 0uLL) {
        size_t max_t = title_len < (uint64_t)(sizeof(s->title) - 1u) ? (size_t)title_len : (sizeof(s->title) - 1u);
        const uint8_t *nul = memchr(title, 0, max_t);
        if (nul) max_t = (size_t)(nul - title);
        tl = ui_utf8_clamp(title, max_t, max_t);
        if (tl > 0u) memcpy(s->title, title, tl);
    }
    // A window with no title still names itself: the process's own name stands in.
    if (tl == 0) {
        FILE *f = fopen("/proc/self/comm", "rb");
        size_t n = f ? fread(s->title, 1, sizeof(s->title) - 1, f) : 0;
        if (f) fclose(f);
        while (n > 0 && (s->title[n - 1] == '\n' || s->title[n - 1] == 0)) n--;
        s->title[n] = 0;
    }
    read_cmdline(s);
    s->xkb_ctx = xkb_context_new(XKB_CONTEXT_NO_FLAGS);
    bool ok = false;
    if (s->png_path || s->headless_daemon) {
        s->kind = UI_SURFACE_HEADLESS;
        s->scale = (kind & UI_WINDOW_SCALE_1X) != 0 ? 1.0f : 2.0f;
        s->gpu = ui_gpu_create(NULL, s->w_pt, s->h_pt, s->scale);
        ok = s->gpu != NULL;
    } else {
        const char *wl = getenv("WAYLAND_DISPLAY");
        const char *x = getenv("DISPLAY");
        prefs_begin();
        ok = (wl && wl[0] && open_wayland(s)) || (x && x[0] && open_x11(s));
        if (ok) (void)apply_transparent(s); // Termy: what blood_ui_next_window asked for
        if (!ok) fprintf(stderr, "ui linux: no Wayland (WAYLAND_DISPLAY) or X11 (DISPLAY) display to open a window on\n");
    }
    if (!ok) {
        destroy_shell(s, false);
        return 0uLL;
    }
    uint64_t handle = ui_host_table_alloc(&g_shells, s);
    if (handle == 0uLL) {
        destroy_shell(s, false);
        return 0uLL;
    }
    uint32_t slot = linux_host_slot(handle);
    if (slot < UI_MAX_WINDOWS) {
        pthread_mutex_lock(&g_linux_slot_mu);
        g_linux_slot_handle[slot] = handle;
        g_linux_shell_at[slot] = s;
        g_linux_resize_synthetic[slot] = false;
        pthread_mutex_unlock(&g_linux_slot_mu);
        if (s->kind != UI_SURFACE_HEADLESS) prefs_catch_up(s);
    }
    return handle;
}

// One generic headless input script, so a window proves itself with no screen: a move to the
// centre, Tab, Space, Right, Down, a typed 'a' and Ctrl+Super+F, then 120 Hz ticks until
// script_len events have run, and a quit. The Mac host runs the same script.
static uint64_t headless_next_event(LinuxShell *s, HostEvent *ev_buf) {
    HostEvent ev;
    memset(&ev, 0, sizeof(ev));
    ev.t_ns = 1000000000uLL + (uint64_t)s->script_step * TICK_NS;
    int step = s->script_step++;
    switch (step) {
        case 0: ev.kind = EV_MOVE; ev.a = (int32_t)(s->w_pt * 8u); ev.b = (int32_t)(s->h_pt * 8u); break;
        case 1: ev.kind = EV_KEY; ev.a = 9; break;
        case 2: ev.kind = EV_KEY; ev.a = 32; break;
        case 3: ev.kind = EV_KEY; ev.a = 0xF703; break;
        case 4: ev.kind = EV_KEY; ev.a = 0xF701; break;
        case 5: ev.kind = EV_TEXT; ev.b = 'a'; break;
        case 6: ev.kind = EV_KEY; ev.mods = MOD_PRIMARY | MOD_SUPER; ev.a = 'f'; break;
        default: ev.kind = step < s->script_len ? EV_TICK : EV_QUIT; break;
    }
    ev_buf[0] = ev;
    return 1;
}

static void sleep_or_wake(LinuxShell *s, int timeout) {
    if (s->wake_fds[0] >= 0) {
        struct pollfd pfd = { .fd = s->wake_fds[0], .events = POLLIN };
        if (poll(&pfd, 1, timeout) > 0 && (pfd.revents & POLLIN)) drain_wake(s);
    } else {
        (void)poll(NULL, 0, timeout);
    }
}

static inline uint64_t linux_finish_drain_repaint(
    bool *pending, bool dead, bool visible, uint32_t w_pt, uint32_t h_pt,
    bool ring_empty, HostEvent *ev_buf, uint64_t written, uint64_t ev_cap, uint64_t now_ns
) {
    if (!pending || !*pending) return written;
    if (dead || w_pt == 0u || h_pt == 0u) {
        *pending = false;
        return written;
    }
    if (!ev_buf && written > 0u) return written;
    int32_t cur_a = (int32_t)(w_pt * 16u);
    int32_t cur_b = (int32_t)(h_pt * 16u);
    bool have_resize = false;
    if (ev_buf) {
        for (uint64_t i = 0u; i < written; i++) {
            if (ev_buf[i].kind == EV_RESIZE) {
                ev_buf[i].a = cur_a;
                ev_buf[i].b = cur_b;
                have_resize = true;
            }
        }
    }
    if (ring_empty) {
        if (have_resize || !visible) {
            *pending = false;
        } else if (ev_buf && written < ev_cap) {
            ev_buf[written++] = (HostEvent){
                .kind = EV_RESIZE,
                .a = cur_a,
                .b = cur_b,
                .t_ns = now_ns,
            };
            *pending = false;
        }
    }
    return written;
}

static uint64_t drain_inbox(LinuxShell *s, HostEvent *ev_buf, uint64_t ev_cap) {
    uint64_t written = 0;
    pthread_mutex_lock(&s->mu);
    (void)flush_quit_locked(s);
    while (s->head != s->tail && written < ev_cap) {
        HostEvent popped = s->inbox[s->head];
        if (popped.kind == EV_RESIZE && popped.mods == 0u) linux_clear_resize_synthetic(s);
        ev_buf[written++] = popped;
        s->head = (s->head + 1u) % INBOX_CAP;
    }
    written = ui_inbox_finish_drain_quit(&s->quit_pending, &s->quit_pending_mods, &s->quit_pending_ns, s->head, s->tail, ev_buf, written, ev_cap);
    if (s->quit_pending) (void)flush_quit_locked(s);
    if (s->repaint_pending) {
        written = linux_finish_drain_repaint(
            &s->repaint_pending,
            atomic_load_explicit(&s->dead, memory_order_acquire),
            ui_shell_core_is_visible(&s->core),
            s->w_pt, s->h_pt, s->head == s->tail,
            ev_buf, written, ev_cap, mono_ns()
        );
    }
    pthread_mutex_unlock(&s->mu);
    return written;
}

uint64_t blood_linux_post_event(uint64_t host, uint64_t kind, uint64_t mods, int64_t a, int64_t b) {
    BORROW_SHELL(s, host);
    if (!s) return 0;
    HostEvent ev = { .kind = (uint32_t)kind, .mods = (uint32_t)mods, .a = (int32_t)a, .b = (int32_t)b, .t_ns = mono_ns() };
    pthread_mutex_lock(&s->mu);
    s->custom_headless = true;
    bool ok = push_locked(s, ev);
    pthread_mutex_unlock(&s->mu);
    if (ok) signal_wake(s);
    return ok ? 1u : 0u;
}

uint64_t blood_linux_poll(uint64_t host, uint64_t wait_ms, HostEvent *ev_buf, uint64_t ev_cap) {
    BORROW_SHELL(s, host);
    if (!s || !ev_buf || ev_cap == 0) return 0;
    if (s->kind == UI_SURFACE_HEADLESS) {
        pthread_mutex_lock(&s->mu);
        bool custom = s->custom_headless;
        bool empty = s->head == s->tail && !s->quit_pending;
        pthread_mutex_unlock(&s->mu);
        if (!custom) return headless_next_event(s, ev_buf);
        if (ui_shell_core_is_closing(&s->core)) return 0;
        if (empty && wait_ms > 0) {
            sleep_or_wake(s, wait_ms > 2000u ? 2000 : (int)wait_ms);
        } else if (!empty) {
            drain_wake(s);
        }
        return drain_inbox(s, ev_buf, ev_cap);
    }
    if (ui_shell_core_is_closing(&s->core)) return 0;
    if (!s->dead && s->kind == UI_SURFACE_XCB) {
        pump_x11(s);
        if (xcb_connection_has_error(s->xcb)) shell_die(s);
    }

    uint64_t now = mono_ns();
    pthread_mutex_lock(&s->mu);
    bool is_dead = atomic_load_explicit(&s->dead, memory_order_acquire);
    bool repaint_ready = s->repaint_pending && !is_dead && ui_shell_core_is_visible(&s->core) && s->w_pt > 0u && s->h_pt > 0u;
    bool empty = s->head == s->tail && !s->quit_pending && !repaint_ready;
    bool drive_ticks = linux_live_drive_ticks(s->animating, s->live_frame_limit, s->live_quit_sent, !ui_shell_core_is_visible(&s->core), is_dead);
    pthread_mutex_unlock(&s->mu);
    if (drive_ticks && s->next_tick_ns == 0uLL) s->next_tick_ns = now;
    if (empty && !ui_shell_core_is_closing(&s->core)) {
        // Termy: an idle window sleeps as long as it was asked to; upstream woke every 2 s.
        int timeout = wait_ms > 60000u ? 60000 : (int)wait_ms;
        if (drive_ticks) {
            int t = ms_until(s->next_tick_ns, now);
            if (t < timeout) timeout = t;
        }
        if (s->rep_active) {
            int t = ms_until(s->rep_next_ns, now);
            if (t < timeout) timeout = t;
        }
        if (s->dead) {
            // Its fd would report hangup at once on every read: sleep out the wait, never spin.
            sleep_or_wake(s, timeout);
        } else if (s->kind == UI_SURFACE_WAYLAND) {
            if (!wayland_wait(s, timeout)) shell_die(s);
        } else {
            x11_wait(s, timeout);
        }
    } else {
        drain_wake(s);
    }
    if (!s->dead) {
        if (s->kind == UI_SURFACE_WAYLAND) {
            wayland_dispatch_pending(s);
        } else {
            pump_x11(s);
            if (xcb_connection_has_error(s->xcb)) shell_die(s);
        }
    }
    now = mono_ns();
    if (s->rep_active && now >= s->rep_next_ns) {
        if (s->rep_rate <= 0) {
            s->rep_active = false;
        } else {
            key_down_repeat(s, s->rep_key, true);
            s->rep_next_ns = now + 1000000000uLL / (uint64_t)s->rep_rate;
        }
    }
    if (drive_ticks && now >= s->next_tick_ns) {
        push(s, (HostEvent){ .kind = EV_TICK, .t_ns = now });
        s->next_tick_ns = now + TICK_NS;
    }
    return drain_inbox(s, ev_buf, ev_cap);
}

// Every slice is lent for this call only: ui_gpu_render copies them, and keeps no pointer.
static uint64_t present_scene(
    const TriInst *tris, uint64_t tri_count,
    uint64_t host,
    const QuadInst *quads, uint64_t quad_count,
    const TextRun *runs, uint64_t run_count,
    const uint8_t *text_bytes, uint64_t text_len,
    const StrokeInst *strokes, uint64_t stroke_count,
    const ImageInst *images, uint64_t image_count,
    const ClipRect *clips, uint64_t clip_count,
    uint64_t flags,
    uint64_t sidebar_w_milli
) {
    BORROW_SHELL(s, host);
    if (!s || !s->gpu || atomic_load_explicit(&s->dead, memory_order_acquire) || ui_shell_core_is_closing(&s->core)) return 0;
    bool offscreen_only = (flags & UI_PRESENT_OFFSCREEN) != 0uLL;
    // On windowed surfaces wgpu_linux only owns a live swapchain until dedicated offscreen_tex
    // support lands there; fail closed rather than presenting an offscreen frame to the screen.
    if (offscreen_only && s->kind != UI_SURFACE_HEADLESS) {
        errno = ENOSYS;
        return 0;
    }
    // A hidden window takes no frame: on Wayland the first buffer would map it.
    if (!ui_shell_core_is_visible(&s->core) && s->kind != UI_SURFACE_HEADLESS) {
        if (!offscreen_only && (flags & 1uLL) == 0uLL) s->animating = false;
        return 0;
    }
    bool limited_live = !offscreen_only && s->kind != UI_SURFACE_HEADLESS && s->live_frame_limit > 0;
    if (limited_live) {
        pthread_mutex_lock(&s->mu);
        bool done = s->live_quit_sent;
        pthread_mutex_unlock(&s->mu);
        if (done) return 0;
    }
    if (!offscreen_only) {
        bool active = (flags & 1uLL) != 0;
        if (active && !s->animating) s->next_tick_ns = mono_ns() + TICK_NS;
        s->animating = active;
    }
    if (s->kind == UI_SURFACE_WAYLAND) {
        // A resize that arrived during the wait is queued, and this scene is laid out for the old size.
        uint32_t w = s->w_pt, h = s->h_pt;
        if (!wayland_frame_ready(s) || s->w_pt != w || s->h_pt != h) return 0;
        wayland_request_frame(s);
    }
    uint32_t qn = (uint32_t)(quad_count < UINT32_MAX ? quad_count : UINT32_MAX);
    uint32_t rn = (uint32_t)(run_count < UINT32_MAX ? run_count : UINT32_MAX);
    uint32_t sn = (uint32_t)(stroke_count < UINT32_MAX ? stroke_count : UINT32_MAX);
    uint32_t in = (uint32_t)(image_count < UINT32_MAX ? image_count : UINT32_MAX);
    uint32_t cn = (uint32_t)(clip_count < UINT32_MAX ? clip_count : UINT32_MAX);
    uint64_t us = ui_gpu_render_scene(s->gpu, tris, (uint32_t)(tri_count < UINT32_MAX ? tri_count : UINT32_MAX), quads, qn, runs, rn, text_bytes, text_len, strokes, sn, images, in, clips, cn, (float)sidebar_w_milli / 256.0f);
    // No frame, no commit: the compositor will never answer this request.
    if (us == 0 && s->kind == UI_SURFACE_WAYLAND) wayland_drop_frame(s);
    if (s->kind == UI_SURFACE_WAYLAND && wl_display_flush(s->wl_dpy) < 0 && errno != EAGAIN) {
        shell_die(s);
    }
    if (limited_live && us > 0uLL) {
        bool send_quit = false;
        pthread_mutex_lock(&s->mu);
        if (!atomic_load_explicit(&s->dead, memory_order_acquire) &&
            linux_live_frame_step(s->live_frame_limit, &s->live_frames_presented, &s->live_quit_sent)) {
            (void)push_locked(s, (HostEvent){ .kind = EV_QUIT, .t_ns = mono_ns() });
            send_quit = true;
        }
        pthread_mutex_unlock(&s->mu);
        if (send_quit) signal_wake(s);
    }
    if (s->kind == UI_SURFACE_HEADLESS) {
        uint64_t kind_bits = flags & 6uLL;
        s->last_quads = qn; s->last_runs = rn; s->last_strokes = sn; s->last_images = in;
        if (kind_bits == 2uLL) s->paint_n++;
        if (kind_bits == 4uLL) s->relayout_n++;
        if (kind_bits == 6uLL) s->rebuild_n++;
        if (s->gpu_n < BENCH_MAX) s->gpu_us[s->gpu_n++] = us;
    }
    return us;
}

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
) {
    return present_scene(NULL, 0, host, quads, quad_count, runs, run_count, text_bytes, text_len,
                         strokes, stroke_count, images, image_count, clips, clip_count, flags, sidebar_w_milli);
}

// Shows or hides the window; 1 when it changed. Wayland unmaps by committing no buffer, and maps

// Shows or hides the window; 1 when it changed. Wayland unmaps by committing no buffer, and maps
// again once the compositor configures the next commit and a present attaches a frame.
uint64_t blood_linux_set_visible(uint64_t host, uint64_t visible) {
    BORROW_SHELL(s, host);
    bool want_visible = visible != 0;
    if (!s || s->dead || s->kind == UI_SURFACE_HEADLESS || ui_shell_core_is_visible(&s->core) == want_visible) return 0;
    ui_shell_core_set_visible(&s->core, want_visible);
    if (s->kind == UI_SURFACE_XCB) {
        x11_set_visible(s);
        return 1;
    }
    if (s->kind == UI_SURFACE_WAYLAND) return wayland_set_visible(s);
    return 1;
}

uint64_t blood_linux_toggle_fullscreen(uint64_t host) {
    BORROW_SHELL(s, host);
    return s ? toggle_fullscreen(s) : 0;
}

uint64_t blood_linux_font(uint64_t host, uint64_t face, const uint8_t *spec, uint64_t spec_len, uint64_t weight) {
    BORROW_SHELL(s, host);
    if (!s || !s->gpu || face > 255u) return 0;
    return ui_gpu_register_face(s->gpu, (uint32_t)face, spec, spec_len, (uint32_t)(weight & 7u)) ? 1u : 0u;
}

uint64_t blood_linux_image(uint64_t host, uint64_t image, const uint8_t *rgba, uint64_t rgba_len, uint64_t w, uint64_t h) {
    BORROW_SHELL(s, host);
    if (!s || !s->gpu || image > UINT32_MAX || w > UINT32_MAX || h > UINT32_MAX) return 0;
    return ui_gpu_upload_image(s->gpu, (uint32_t)image, rgba, rgba_len, (uint32_t)w, (uint32_t)h);
}

uint64_t blood_linux_image_release(uint64_t host, uint64_t image) {
    BORROW_SHELL(s, host);
    if (!s || !s->gpu || image == 0 || image > UINT32_MAX) return 0;
    ui_gpu_release_image(s->gpu, (uint32_t)image);
    return 1;
}

uint64_t blood_linux_screenshot(uint64_t host, const uint8_t *path, uint64_t path_len) {
    BORROW_SHELL(s, host);
    if (!s || !s->gpu || !path || path_len == 0 || path_len >= 4096u) return 0;
    if (memchr(path, 0, (size_t)path_len) != NULL) return 0;
    char cpath[4096];
    memcpy(cpath, path, (size_t)path_len);
    cpath[path_len] = '\0';
    return ui_gpu_save_png(s->gpu, cpath) ? 1u : 0u;
}

uint64_t blood_linux_post_next(uint64_t host, UiLinuxPostPass fn, void *ctx) {
    BORROW_SHELL(s, host);
    return s && s->gpu && ui_gpu_post_next(s->gpu, fn, ctx);
}

uint64_t blood_linux_read_pixels(uint64_t host, uint8_t *dst, uint64_t dst_cap) {
    BORROW_SHELL(s, host);
    if (!s || !s->gpu) return 0uLL;
    return ui_gpu_read_pixels(s->gpu, dst, dst_cap);
}

uint64_t blood_linux_display_at_pointer(uint64_t host, UiDisplayMetrics *out, uint64_t out_cap) {
    BORROW_SHELL(s, host);
    if (!s || s->dead || !out || out_cap < 1u) return 0u;
    // Wayland does not expose global pointer coordinates; report the surface's active wl_output.
    if (s->kind == UI_SURFACE_WAYLAND) return fill_wayland_display(s, out);
    if (s->kind == UI_SURFACE_XCB) return fill_x11_display(s, true, out);
    return 0u;
}

uint64_t blood_linux_window_display(uint64_t host, UiDisplayMetrics *out, uint64_t out_cap) {
    BORROW_SHELL(s, host);
    if (!s || s->dead || !out || out_cap < 1u) return 0u;
    if (s->kind == UI_SURFACE_WAYLAND) return fill_wayland_display(s, out);
    if (s->kind == UI_SURFACE_XCB) return fill_x11_display(s, false, out);
    return 0u;
}

static int cmp_u64(const void *a, const void *b) {
    uint64_t x = *(const uint64_t *)a, y = *(const uint64_t *)b;
    return (x > y) - (x < y);
}

static void destroy_shell(LinuxShell *s, bool save_png) {
    if (!s) return;
    if (save_png && s->kind == UI_SURFACE_HEADLESS && s->gpu && !s->headless_daemon && s->png_path) {
        bool ok = ui_gpu_save_png(s->gpu, s->png_path);
        printf("saved PNG: %s (%s)\n", s->png_path, ok ? "ok" : "FAILED");
        printf("ui headless run (Blood + owned wgpu-native Vulkan + FreeType R8 atlas):\n");
        printf("  last frame: %u quads, %u text runs, %u strokes, %u images, viewport %ux%u@%.0fx\n",
               s->last_quads, s->last_runs, s->last_strokes, s->last_images, s->w_pt, s->h_pt, (double)s->scale);
        printf("  frames: %u paint, %u relayout, %u rebuild\n", s->paint_n, s->relayout_n, s->rebuild_n);
        if (s->gpu_n > 0) {
            qsort(s->gpu_us, s->gpu_n, sizeof(uint64_t), cmp_u64);
            printf("  GPU submit: n=%u min=%llu us p50=%llu us p99=%llu us max=%llu us\n", s->gpu_n,
                   (unsigned long long)s->gpu_us[0], (unsigned long long)s->gpu_us[(s->gpu_n * 50u) / 100u],
                   (unsigned long long)s->gpu_us[(s->gpu_n * 99u) / 100u], (unsigned long long)s->gpu_us[s->gpu_n - 1u]);
        }
    }
    // The renderer goes first: its swapchain presents to the surface torn down below.
#if UI_LINUX_HAS_ATSPI && UI_LINUX_A11Y_ENABLED
    pthread_mutex_lock(&g_linux_a11y_mu);
    ui_linux_a11y_destroy(s->a11y);
    s->a11y = NULL;
    pthread_mutex_unlock(&g_linux_a11y_mu);
#endif
    ui_gpu_destroy(s->gpu);
    teardown_wayland(s);
    teardown_x11(s);
    termy_free(s);
    if (s->compose) xkb_compose_state_unref(s->compose);
    if (s->compose_table) xkb_compose_table_unref(s->compose_table);
    if (s->xkb_ctx) xkb_context_unref(s->xkb_ctx);
    if (s->wake_fds[0] >= 0) close(s->wake_fds[0]);
    if (s->wake_fds[1] >= 0) close(s->wake_fds[1]);
    pthread_mutex_lock(&g_linux_slot_mu);
    for (uint32_t i = 0u; i < UI_MAX_WINDOWS; i++) {
        if (g_linux_shell_at[i] == s) {
            g_linux_shell_at[i] = NULL;
            g_linux_slot_handle[i] = 0uLL;
            g_linux_resize_synthetic[i] = false;
        }
    }
    pthread_mutex_unlock(&g_linux_slot_mu);
    if (s->bar_state != 0u || s->bar_count != 0u) launcher_update(); // Termy: without this window
    if (s->mu_init) pthread_mutex_destroy(&s->mu);
    free(s);
}

static void close_shell_deferred(void *ptr) {
    destroy_shell((LinuxShell *)ptr, true);
}

uint64_t blood_linux_close(uint64_t host) {
    (void)ui_host_table_close(&g_shells, host, wake_shell_for_close, close_shell_deferred);
    return 0;
}


uint64_t blood_ui_capabilities(void) {
#if !UI_LINUX_HAS_WGPU
    return 0uLL;
#endif
#if UI_LINUX_HAS_WGPU
    uint64_t caps = UI_CAP_UI_SCALE;
    // UI_CAP_A11Y stays gated off until a real org.a11y.Bus AT-SPI2 adapter with object
    // registration and siiva{sv} signals is wired (UI_LINUX_A11Y_ENABLED == 0).
#if UI_LINUX_HAS_ATSPI && UI_LINUX_A11Y_ENABLED
    caps |= UI_CAP_A11Y;
#endif
#if UI_LINUX_HAS_TEXT_INPUT
    caps |= UI_CAP_IME;
#endif
    return caps;
#endif
}

static bool match_scripted_headless(void *ptr, void *ctx) {
    (void)ctx;
    LinuxShell *cand = (LinuxShell *)ptr;
    if (cand->kind != UI_SURFACE_HEADLESS) return false;
    pthread_mutex_lock(&cand->mu);
    bool scripted = !cand->custom_headless;
    pthread_mutex_unlock(&cand->mu);
    return scripted;
}

uint64_t blood_ui_now_ns(void) {
    return ui_host_table_for_each(&g_shells, match_scripted_headless, NULL) ? 0uLL : mono_ns();
}

uint64_t blood_ui_open(uint64_t w, uint64_t h, const uint8_t *title, uint64_t title_len, uint64_t kind) {
    return blood_linux_open_kind(w, h, title, title_len, kind);
}
uint64_t blood_ui_close(uint64_t host) { return blood_linux_close(host); }
uint64_t blood_ui_adopt(uint64_t host) {
    if (host == 0uLL || tl_linux_in_live_cb) return 0uLL;
    if (linux_host_slot(host) >= UI_MAX_WINDOWS) return 0uLL;
    BORROW_SHELL(s, host);
    if (!s || atomic_load_explicit(&s->dead, memory_order_acquire) || ui_shell_core_is_closing(&s->core)) return 0uLL;
    if (linux_live_is_active(host, s)) return 0uLL;
#if UI_LINUX_HAS_ATSPI && UI_LINUX_A11Y_ENABLED
    UiLinuxA11y *old_a11y = NULL;
    pthread_mutex_lock(&g_linux_a11y_mu);
#endif
    pthread_mutex_lock(&s->mu);
    if (atomic_load_explicit(&s->dead, memory_order_acquire) ||
        ui_shell_core_is_closing(&s->core) ||
        linux_live_is_active(host, s)) {
        pthread_mutex_unlock(&s->mu);
#if UI_LINUX_HAS_ATSPI && UI_LINUX_A11Y_ENABLED
        pthread_mutex_unlock(&g_linux_a11y_mu);
#endif
        return 0uLL;
    }
    bool focused = s->kind == UI_SURFACE_HEADLESS ? true : s->focused;
#if UI_LINUX_HAS_ATSPI && UI_LINUX_A11Y_ENABLED
    old_a11y = s->a11y;
    s->a11y = NULL;
#endif
    if (s->gpu) (void)ui_gpu_post_next(s->gpu, NULL, NULL);
    if (s->kind == UI_SURFACE_HEADLESS) s->custom_headless = true;
    s->rep_active = false;
#if UI_LINUX_HAS_TEXT_INPUT
    s->ime_preedit_len = 0u;
    s->ime_preedit[0] = '\0';
    s->ime_commits = (UiImeCommitQueue){ 0 };
    s->ti_pending_preedit = false;
    s->ti_pending_commit = false;
    s->ti_preedit_pend_len = 0u;
    s->ti_commit_pend_len = 0u;
#endif
    bool had_pending = s->quit_pending;
    uint32_t saved_mods = s->quit_pending_mods;
    uint64_t saved_ns = s->quit_pending_ns;
    s->quit_pending = false;
    s->quit_pending_mods = 0u;
    s->quit_pending_ns = 0uLL;
    for (uint32_t src = s->head; src != s->tail; src = (src + 1u) % INBOX_CAP) {
        if (s->inbox[src].kind == EV_QUIT) {
            ui_inbox_latch_quit(&s->quit_pending, &s->quit_pending_mods, &s->quit_pending_ns, s->inbox[src].mods, s->inbox[src].t_ns);
        }
    }
    if (had_pending) {
        ui_inbox_latch_quit(&s->quit_pending, &s->quit_pending_mods, &s->quit_pending_ns, saved_mods, saved_ns);
    }
    s->tail = s->head;
    linux_set_resize_synthetic(host, s, false);
    (void)flush_quit_locked(s);
    uint64_t ts = mono_ns();
    bool resize_queued = push_locked(s, (HostEvent){
        .kind = EV_RESIZE,
        .mods = 0u,
        .a = (int32_t)(s->w_pt * 16u),
        .b = (int32_t)(s->h_pt * 16u),
        .t_ns = ts,
    });
    linux_set_resize_synthetic(host, s, resize_queued);
    (void)push_locked(s, (HostEvent){
        .kind = focused ? EV_FOCUS : EV_BLUR,
        .mods = 0u,
        .a = 0,
        .b = 0,
        .t_ns = ts,
    });
    pthread_mutex_unlock(&s->mu);
#if UI_LINUX_HAS_ATSPI && UI_LINUX_A11Y_ENABLED
    pthread_mutex_unlock(&g_linux_a11y_mu);
    if (old_a11y) ui_linux_a11y_destroy(old_a11y);
#endif
#if UI_LINUX_HAS_TEXT_INPUT
    if (s->kind == UI_SURFACE_WAYLAND) (void)wayland_sync_ime_cursor(s, (UiImeCursor){ 0 });
#endif
    signal_wake(s);
    return host;
}
uint64_t blood_ui_set_visible(uint64_t host, uint64_t visible) { return blood_linux_set_visible(host, visible); }

uint64_t blood_ui_set_title(uint64_t host, const uint8_t *title, uint64_t title_len) {
    BORROW_SHELL(s, host);
    if (!s || s->dead || (title_len > 0uLL && !title)) return 0u;
    size_t tl = 0u;
    if (title && title_len > 0uLL) {
        size_t max_t = title_len < (uint64_t)(sizeof(s->title) - 1u) ? (size_t)title_len : (sizeof(s->title) - 1u);
        const uint8_t *nul = memchr(title, 0, max_t);
        if (nul) max_t = (size_t)(nul - title);
        tl = ui_utf8_clamp(title, max_t, max_t);
        if (tl > 0u) memcpy(s->title, title, tl);
    }
    s->title[tl] = '\0';
    if (s->kind == UI_SURFACE_WAYLAND) wayland_set_title(s);
    else if (s->kind == UI_SURFACE_XCB) x11_set_title(s);
    return s->dead ? 0u : 1u;
}

uint64_t blood_ui_set_theme(uint64_t host, uint64_t light) {
    BORROW_SHELL(s, host);
    if (!s || s->dead || light > 1uLL) return 0u;
    return s->kind == UI_SURFACE_HEADLESS ? 1u : 0u;
}

uint64_t blood_ui_set_window_level(uint64_t host, uint64_t level) {
    BORROW_SHELL(s, host);
    if (!s || s->dead || level > UI_WINDOW_LEVEL_SCREEN_SAVER) return 0u;
    if (s->kind == UI_SURFACE_XCB) return x11_set_window_level(s, level);
    return s->kind == UI_SURFACE_HEADLESS ? 1u : 0u;
}

void blood_ui_set_logical_size(uint64_t host, uint32_t w_pt, uint32_t h_pt) {
    BORROW_SHELL(s, host);
    if (!s || s->dead || w_pt < 10u || h_pt < 10u) return;
    if (w_pt > 16384u) w_pt = 16384u;
    if (h_pt > 16384u) h_pt = 16384u;
    uint32_t min_w_u = s->min_w_pt > 0.0f ? (uint32_t)ceilf(s->min_w_pt) : 0u;
    uint32_t min_h_u = s->min_h_pt > 0.0f ? (uint32_t)ceilf(s->min_h_pt) : 0u;
    if (w_pt < min_w_u) w_pt = min_w_u;
    if (h_pt < min_h_u) h_pt = min_h_u;
    if (w_pt > 16384u) w_pt = 16384u;
    if (h_pt > 16384u) h_pt = 16384u;
    s->w_pt = w_pt;
    s->h_pt = h_pt;
    configure_x11_window_size(s);
    resize_gpu_for_shell(s);
    pthread_mutex_lock(&s->mu);
    linux_patch_synthetic_resize_locked(host, s);
    pthread_mutex_unlock(&s->mu);
}

uint64_t blood_ui_set_min_size(uint64_t host, float min_w_pt, float min_h_pt) {
    BORROW_SHELL(s, host);
    if (!s || s->dead || !isfinite(min_w_pt) || !isfinite(min_h_pt)) return 0u;
    s->min_w_pt = !(min_w_pt > 0.0f) ? 0.0f : (min_w_pt > 16384.0f ? 16384.0f : min_w_pt);
    s->min_h_pt = !(min_h_pt > 0.0f) ? 0.0f : (min_h_pt > 16384.0f ? 16384.0f : min_h_pt);
    uint32_t min_w_u = s->min_w_pt > 0.0f ? (uint32_t)ceilf(s->min_w_pt) : 0u;
    uint32_t min_h_u = s->min_h_pt > 0.0f ? (uint32_t)ceilf(s->min_h_pt) : 0u;
    if (min_w_u > s->w_pt || min_h_u > s->h_pt) {
        if (min_w_u > s->w_pt) s->w_pt = min_w_u;
        if (min_h_u > s->h_pt) s->h_pt = min_h_u;
        configure_x11_window_size(s);
        resize_gpu_for_shell(s);
        pthread_mutex_lock(&s->mu);
        linux_patch_synthetic_resize_locked(host, s);
        pthread_mutex_unlock(&s->mu);
    }
    sync_wayland_min_size(s);
    sync_x11_min_size(s);
    return 1u;
}

uint64_t blood_ui_set_overlay_hits(uint64_t host, const ClipRect *rects, uint64_t rects_len, uint64_t blocking_len) {
    if (blocking_len > rects_len) return 0uLL;
    if (rects_len > (uint64_t)UI_OVERLAY_HIT_CAP || (rects_len > 0uLL && !rects)) return 0uLL;
    BORROW_SHELL(s, host);
    if (!s || s->dead) return 0uLL;
    return 1uLL;
}

uint64_t blood_ui_toggle_fullscreen(uint64_t host) { return blood_linux_toggle_fullscreen(host); }
uint64_t blood_ui_post_event(uint64_t host, uint64_t kind, uint64_t mods, int64_t a, int64_t b) {
    return blood_linux_post_event(host, kind, mods, a, b);
}
uint64_t blood_ui_poll(uint64_t host, uint64_t wait_ms, HostEvent *ev_buf, uint64_t ev_cap) {
    if (tl_linux_in_live_cb) return 0u;
    return blood_linux_poll(host, wait_ms, ev_buf, ev_cap);
}
uint64_t blood_ui_poll_live(
    uint64_t host, uint64_t wait_ms, HostEvent *ev_buf, uint64_t ev_cap,
    UiLiveEventFn on_live, uint64_t ctx
) {
    if (!ev_buf || ev_cap == 0 || tl_linux_in_live_cb) return 0u;
    bool live_entered = on_live ? linux_live_enter(host) : false;
    uint64_t n = blood_linux_poll(host, wait_ms, ev_buf, ev_cap);
    if (!on_live || n == 0u) {
        if (live_entered) linux_live_leave(host);
        return n;
    }
    uint64_t dst = 0u;
    for (uint64_t i = 0u; i < n; i++) {
        HostEvent ev = ev_buf[i];
        if (ev.kind == EV_RESIZE) {
            bool live = false;
            {
                BORROW_SHELL(s, host);
                if (s) {
                    live = true;
                    if (!atomic_load_explicit(&s->dead, memory_order_acquire)) {
                        float rw = (float)ev.a / 16.0f;
                        float rh = (float)ev.b / 16.0f;
                        if (s->kind == UI_SURFACE_HEADLESS) {
                            if (rw < 10.0f) rw = 10.0f;
                            if (rh < 10.0f) rh = 10.0f;
                            if (s->min_w_pt > rw) rw = s->min_w_pt;
                            if (s->min_h_pt > rh) rh = s->min_h_pt;
                            if (rw > 16384.0f) rw = 16384.0f;
                            if (rh > 16384.0f) rh = 16384.0f;
                            uint32_t nw = (uint32_t)lroundf(rw);
                            uint32_t nh = (uint32_t)lroundf(rh);
                            if (nw != s->w_pt || nh != s->h_pt) {
                                s->w_pt = nw;
                                s->h_pt = nh;
                                resize_gpu_for_shell(s);
                            }
                        } else {
                            if (rw < 1.0f) rw = 1.0f;
                            if (rh < 1.0f) rh = 1.0f;
                            if (rw > 16384.0f) rw = 16384.0f;
                            if (rh > 16384.0f) rh = 16384.0f;
                        }
                        ev.a = (int32_t)lroundf(rw * 16.0f);
                        ev.b = (int32_t)lroundf(rh * 16.0f);
                    }
                }
            }
            if (!live) {
                if (live_entered) linux_live_leave(host);
                return dst;
            }
            bool inner_entered = linux_live_enter(host);
            tl_linux_in_live_cb = true;
            uint64_t handled = on_live(host, &ev, ctx);
            tl_linux_in_live_cb = false;
            if (inner_entered) linux_live_leave(host);
            if (handled != 0u) continue;
        }
        ev_buf[dst++] = ev;
    }
    if (live_entered) linux_live_leave(host);
    return dst;
}

uint64_t blood_ui_present_frame(
    uint64_t host, const QuadInst *quads, uint64_t quad_count, const TriInst *tris, uint64_t tri_count,
    const IconRun *icons, uint64_t icon_count, const TextRun *runs, uint64_t run_count,
    const uint8_t *text_bytes, uint64_t text_len, const StrokeInst *strokes, uint64_t stroke_count,
    const ImageInst *images, uint64_t image_count, const ClipRect *clips, uint64_t clip_count,
    uint64_t flags, uint64_t sidebar_w_milli
) {
    // Full CAP_TRIS requires analytic edge antialiasing too.
    (void)icons; (void)icon_count;
    return present_scene(tris, tri_count,
        host, quads, quad_count, runs, run_count, text_bytes, text_len,
        strokes, stroke_count, images, image_count, clips, clip_count, flags, sidebar_w_milli
    );
}

uint64_t blood_ui_font(uint64_t host, uint64_t face, const uint8_t *spec, uint64_t spec_len, uint64_t weight) {
    return blood_linux_font(host, face, spec, spec_len, weight);
}
float blood_ui_measure_text(
    uint64_t host, const uint8_t *text, uint64_t text_len, float size_pt, uint64_t weight,
    const uint8_t *family, uint64_t family_len
) {
    BORROW_SHELL(s, host);
    if (!s || !s->gpu) return 0.0f;
    // Termy: a face is measured as it is drawn, fallback faces included.
    if (family_len == 0u) return ui_text_width(ui_gpu_text(s->gpu), text, text_len, size_pt, (uint32_t)(weight < UI_FACE_SLOTS ? weight : 0u));
    return ui_text_measure(
        ui_gpu_text(s->gpu), effective_scale(s), text, text_len, size_pt,
        (uint32_t)(weight < UI_FACE_SLOTS ? weight : 0u), family, family_len
    );
}
uint64_t blood_ui_font_metrics(uint64_t host, float size_pt, uint64_t face, float *out, uint64_t out_cap) {
    BORROW_SHELL(s, host);
    if (!s || !s->gpu || !out || out_cap < 4uLL || face > (uint64_t)UINT32_MAX) return 0uLL;
    UiText *t = ui_gpu_text(s->gpu);
    if (!t) return 0uLL;
    float m[4] = { 0 };
    if (!ui_text_font_metrics(t, size_pt, (uint32_t)face, m)) return 0uLL;
    memcpy(out, m, sizeof m);
    return 4uLL;
}
uint64_t blood_ui_text_ink(uint64_t host, const uint8_t *text, uint64_t text_len, float size_pt, uint64_t face, float line_h, float *out, uint64_t out_cap) {
    BORROW_SHELL(s, host);
    if (!s || !s->gpu || !out || out_cap < 4uLL || face > 255uLL) return 0uLL;
    return ui_text_ink(ui_gpu_text(s->gpu), text, text_len, size_pt, (uint32_t)face, line_h, out) ? 4uLL : 0uLL;
}
uint64_t blood_ui_image(uint64_t host, uint64_t image, const uint8_t *rgba, uint64_t rgba_len, uint64_t w, uint64_t h) {
    return blood_linux_image(host, image, rgba, rgba_len, w, h);
}
uint64_t blood_ui_image_release(uint64_t host, uint64_t image) { return blood_linux_image_release(host, image); }
uint64_t blood_ui_screenshot(uint64_t host, const uint8_t *path, uint64_t path_len) {
    return blood_linux_screenshot(host, path, path_len);
}
uint64_t blood_ui_read_pixels(uint64_t host, uint8_t *dst, uint64_t dst_cap) {
    return blood_linux_read_pixels(host, dst, dst_cap);
}
uint64_t blood_ui_display_at_pointer(uint64_t host, UiDisplayMetrics *out, uint64_t out_cap) {
    return blood_linux_display_at_pointer(host, out, out_cap);
}
uint64_t blood_ui_window_display(uint64_t host, UiDisplayMetrics *out, uint64_t out_cap) {
    return blood_linux_window_display(host, out, out_cap);
}

uint64_t blood_ui_set_ui_scale(uint64_t host, uint64_t scale_milli) {
    BORROW_SHELL(s, host);
    if (!s || s->dead || scale_milli == 0uLL) return 0u;
    if (scale_milli < 750uLL) scale_milli = 750uLL;
    if (scale_milli > 1600uLL) scale_milli = 1600uLL;
    float next_ui = (float)scale_milli / 1000.0f;
    if (fabsf(next_ui - ui_scale_of(s)) < 0.0005f) return 1u;
    s->ui_scale = next_ui;
    sync_wayland_min_size(s);
    sync_x11_min_size(s);
    configure_x11_window_size(s);
    resize_gpu_for_shell(s);
    return 1u;
}

float blood_ui_ui_scale(uint64_t host) {
    BORROW_SHELL(s, host);
    return ui_scale_of(s);
}

// Capability-gated hooks (return 0 cleanly while their UI_CAP_* bits are unset on Linux).
uint64_t blood_ui_register_hotkey(uint64_t host, uint64_t id, uint64_t key_code, uint64_t mods) {
    (void)host; (void)id; (void)key_code; (void)mods; return 0u;
}
uint64_t blood_ui_unregister_hotkey(uint64_t host, uint64_t id) { (void)host; (void)id; return 0u; }
uint64_t blood_ui_set_glass(uint64_t host, const GlassKnobs *knobs, uint64_t count) {
    (void)host; (void)knobs; (void)count; return 0u;
}
uint64_t blood_ui_upload_external_pixels(
    uint64_t host, uint64_t slot, const uint8_t *pixels, uint64_t pixels_len,
    uint64_t w, uint64_t h, uint64_t row_bytes, uint64_t order
) {
    (void)host; (void)slot; (void)pixels; (void)pixels_len; (void)w; (void)h; (void)row_bytes; (void)order;
    return 0u;
}
uint64_t blood_ui_clear_external_texture(uint64_t host, uint64_t slot) { (void)host; (void)slot; return 0u; }
// This backend has no external texture leases.
uint64_t blood_ui_gpu_fence(uint64_t host, uint64_t token) { (void)host; (void)token; return 0u; }
uint64_t blood_ui_evict_icon(uint64_t host, const uint8_t *key, uint64_t key_len) {
    (void)host; (void)key; (void)key_len; return 0u;
}
uint64_t blood_ui_haptic(uint64_t host, uint64_t kind) { (void)host; (void)kind; return 0u; }
uint64_t blood_ui_set_screen_share_private(uint64_t host, uint64_t hidden) { (void)host; (void)hidden; return 0u; }
uint64_t blood_ui_set_dock_icon_visible(uint64_t host, uint64_t visible) { (void)host; (void)visible; return 0u; }
uint64_t blood_ui_panel_has_key_focus(uint64_t host) { (void)host; return 0u; }
uint64_t blood_ui_panel_origin(uint64_t host, float *xy_out, uint64_t xy_cap) {
    (void)host; (void)xy_out; (void)xy_cap; return 0u;
}
uint64_t blood_ui_set_panel_origin(uint64_t host, float x, float y) { (void)host; (void)x; (void)y; return 0u; }
uint64_t blood_ui_hide_to_app(uint64_t host, int32_t target_pid) { (void)host; (void)target_pid; return 0u; }
int32_t  blood_ui_launch_prev_pid(uint64_t host) { (void)host; return 0; }
uint64_t blood_ui_reload_shaders(uint64_t host, const uint8_t *msl_src, uint64_t msl_len) {
    (void)host; (void)msl_src; (void)msl_len; return 0u;
}
uint64_t blood_ui_shader_reload_status(uint64_t host, uint8_t *msg_out, uint64_t msg_cap) {
    (void)host; (void)msg_out; (void)msg_cap; return 0u;
}
uint64_t blood_ui_a11y_update(
    uint64_t host,
    const UiA11yNode *nodes, uint64_t node_count,
    const uint64_t *removed, uint64_t removed_count,
    const uint8_t *text_bytes, uint64_t text_len,
    uint64_t focus_id, uint64_t focus_changed
) {
#if UI_LINUX_HAS_ATSPI && UI_LINUX_A11Y_ENABLED
    BORROW_SHELL(s, host);
    if (!s || s->dead) return 0u;
    pthread_mutex_lock(&g_linux_a11y_mu);
    if (!s->a11y) s->a11y = ui_linux_a11y_create(s->title);
    uint64_t ok = 0u;
    if (s->a11y) {
        ok = ui_linux_a11y_update(
            s->a11y, nodes, node_count, removed, removed_count, text_bytes, text_len,
            focus_id, focus_changed != 0uLL
        ) ? 1u : 0u;
    }
    pthread_mutex_unlock(&g_linux_a11y_mu);
    return ok;
#endif
#if !(UI_LINUX_HAS_ATSPI && UI_LINUX_A11Y_ENABLED)
    (void)host; (void)nodes; (void)node_count; (void)removed; (void)removed_count;
    (void)text_bytes; (void)text_len; (void)focus_id; (void)focus_changed;
    errno = ENOSYS;
    return 0u;
#endif
}
// Termy: until the adapter is written nobody is served, so no tree is built.
uint64_t blood_ui_a11y_wanted(void) { return UI_A11Y_WANTED_NONE; }
uint64_t blood_ui_a11y_announce(uint64_t host, const uint8_t *text, uint64_t text_len, uint64_t polite) {
#if UI_LINUX_HAS_ATSPI && UI_LINUX_A11Y_ENABLED
    BORROW_SHELL(s, host);
    if (!s || s->dead || !text || text_len == 0u) return 0u;
    pthread_mutex_lock(&g_linux_a11y_mu);
    if (!s->a11y) s->a11y = ui_linux_a11y_create(s->title);
    uint64_t ok = 0u;
    if (s->a11y) ok = ui_linux_a11y_announce(s->a11y, text, text_len, polite != 0uLL) ? 1u : 0u;
    pthread_mutex_unlock(&g_linux_a11y_mu);
    return ok;
#endif
#if !(UI_LINUX_HAS_ATSPI && UI_LINUX_A11Y_ENABLED)
    (void)host; (void)text; (void)text_len; (void)polite;
    errno = ENOSYS;
    return 0u;
#endif
}

uint64_t blood_ui_set_ime_cursor(uint64_t host, const UiImeCursor *cursor, uint64_t count) {
    BORROW_SHELL(s, host);
    if (!s || s->dead || !cursor || count == 0u) return 0u;
#if UI_LINUX_HAS_TEXT_INPUT
    UiImeCursor next = cursor[0];
    if (next.active == 0u) {
        pthread_mutex_lock(&s->mu);
        s->ime_preedit_len = 0u;
        s->ime_preedit[0] = '\0';
        pthread_mutex_unlock(&s->mu);
    }
    if (s->kind == UI_SURFACE_WAYLAND) return wayland_sync_ime_cursor(s, next);
    if (s->kind == UI_SURFACE_XCB) return x11_ime_set_cursor(s, next);
    return 0u;
#endif
#if !UI_LINUX_HAS_TEXT_INPUT
    return 0u;
#endif
}
uint64_t blood_ui_ime_preedit(uint64_t host, uint8_t *out, uint64_t out_cap) {
#if UI_LINUX_HAS_TEXT_INPUT
    BORROW_SHELL(s, host);
    if (!s || s->dead || !out || out_cap == 0u) return 0u;
    size_t cap = out_cap > (uint64_t)UI_IME_BUF_CAP ? (size_t)UI_IME_BUF_CAP : (size_t)out_cap;
    uint64_t n = 0u;
    pthread_mutex_lock(&s->mu);
    if (s->ime_preedit_len > 0u) {
        n = (uint64_t)ui_utf8_clamp((const uint8_t *)s->ime_preedit, s->ime_preedit_len, cap);
        if (n > 0u) memcpy(out, s->ime_preedit, (size_t)n);
        if (n < cap) out[n] = 0u;
    }
    pthread_mutex_unlock(&s->mu);
    return n;
#endif
#if !UI_LINUX_HAS_TEXT_INPUT
    (void)host; (void)out; (void)out_cap;
    return 0u;
#endif
}
uint64_t blood_ui_ime_commit(uint64_t host, uint8_t *out, uint64_t out_cap) {
#if UI_LINUX_HAS_TEXT_INPUT
    BORROW_SHELL(s, host);
    if (!s || s->dead || !out || out_cap == 0u) return 0u;
    size_t cap = out_cap > (uint64_t)UI_IME_BUF_CAP ? (size_t)UI_IME_BUF_CAP : (size_t)out_cap;
    uint64_t n = 0u;
    pthread_mutex_lock(&s->mu);
    n = (uint64_t)ui_ime_commit_queue_pop(&s->ime_commits, out, cap);
    pthread_mutex_unlock(&s->mu);
    return n;
#endif
#if !UI_LINUX_HAS_TEXT_INPUT
    (void)host; (void)out; (void)out_cap;
    return 0u;
#endif
}
uint64_t blood_ui_watch_fd(uint64_t host, int32_t fd, uint32_t event_kind) {
    (void)host; (void)fd; (void)event_kind; return 0u;
}
uint64_t blood_ui_rearm_fd(uint64_t watch) { (void)watch; return 0u; }
uint64_t blood_ui_unwatch_fd(uint64_t watch) { (void)watch; return 0u; }
uint64_t blood_ui_font_features(uint64_t host, uint64_t face, const uint8_t *features, uint64_t features_len) {
    (void)host; (void)face; (void)features; (void)features_len; return 0uLL;
}

#ifndef UI_LINUX_SHELL_UNITY
UI_LINUX_INTERNAL uint64_t wayland_clipboard_read(LinuxShell *s, uint8_t *out, uint64_t cap);
UI_LINUX_INTERNAL uint64_t wayland_clipboard_write(LinuxShell *s, const uint8_t *text, size_t len);
UI_LINUX_INTERNAL uint64_t x11_clipboard_read(LinuxShell *s, uint8_t *out, uint64_t cap);
UI_LINUX_INTERNAL uint64_t x11_clipboard_write(LinuxShell *s, const uint8_t *text, size_t len);
#endif

// Windowed hosts delegate to Wayland wl_data_device or X11 CLIPBOARD (with a per-window local
// buffer while owning the selection or when the protocol is unavailable). Headless shells return 0
// to match macOS (!s->window) and Windows (s->headless) data-loss guards.
uint64_t blood_ui_clipboard_read(uint64_t host, uint8_t *out, uint64_t cap) {
    BORROW_SHELL(s, host);
    if (!s || s->dead) return 0uLL;
    if (s->kind == UI_SURFACE_WAYLAND) return wayland_clipboard_read(s, out, cap);
    if (s->kind == UI_SURFACE_XCB) return x11_clipboard_read(s, out, cap);
    return 0uLL;
}

uint64_t blood_ui_clipboard_write(uint64_t host, const uint8_t *text, uint64_t len) {
    BORROW_SHELL(s, host);
    if (!s || s->dead || (len > 0uLL && !text) || len > (64uLL * 1024uLL * 1024uLL)) return 0uLL;
    if (len > 0uLL && ui_utf8_clamp(text, (size_t)len, (size_t)len) != (size_t)len) return 0uLL;
    if (s->kind == UI_SURFACE_WAYLAND) return wayland_clipboard_write(s, text, (size_t)len);
    if (s->kind == UI_SURFACE_XCB) return x11_clipboard_write(s, text, (size_t)len);
    return 0uLL;
}


#else
#include <errno.h>
#include <stdio.h>

uint64_t blood_linux_open_kind(uint64_t w, uint64_t h, const uint8_t *title, uint64_t title_len, uint64_t kind) {
    (void)w; (void)h; (void)title; (void)title_len; (void)kind;
    fprintf(stderr, "ui linux: built without Wayland/XCB/xkbcommon headers; native window host unavailable\n");
    errno = ENOSYS;
    return 0;
}

uint64_t blood_linux_open(uint64_t w, uint64_t h, const uint8_t *title, uint64_t title_len) {
    return blood_linux_open_kind(w, h, title, title_len, 0);
}

uint64_t blood_linux_set_visible(uint64_t host, uint64_t visible) {
    (void)host; (void)visible;
    errno = ENOSYS;
    return 0;
}

uint64_t blood_linux_post_event(uint64_t host, uint64_t kind, uint64_t mods, int64_t a, int64_t b) {
    (void)host; (void)kind; (void)mods; (void)a; (void)b;
    errno = ENOSYS;
    return 0;
}

uint64_t blood_linux_poll(uint64_t host, uint64_t wait_ms, HostEvent *ev_buf, uint64_t ev_cap) {
    (void)host; (void)wait_ms; (void)ev_buf; (void)ev_cap;
    errno = ENOSYS;
    return 0;
}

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
) {
    (void)host; (void)quads; (void)quad_count; (void)runs; (void)run_count;
    (void)text_bytes; (void)text_len; (void)strokes; (void)stroke_count;
    (void)images; (void)image_count; (void)clips; (void)clip_count; (void)flags; (void)sidebar_w_milli;
    errno = ENOSYS;
    return 0;
}

uint64_t blood_linux_toggle_fullscreen(uint64_t host) {
    (void)host;
    errno = ENOSYS;
    return 0;
}

uint64_t blood_linux_font(uint64_t host, uint64_t face, const uint8_t *spec, uint64_t spec_len, uint64_t weight) {
    (void)host; (void)face; (void)spec; (void)spec_len; (void)weight;
    errno = ENOSYS;
    return 0;
}

uint64_t blood_linux_image(uint64_t host, uint64_t image, const uint8_t *rgba, uint64_t rgba_len, uint64_t w, uint64_t h) {
    (void)host; (void)image; (void)rgba; (void)rgba_len; (void)w; (void)h;
    errno = ENOSYS;
    return 0;
}

uint64_t blood_linux_image_release(uint64_t host, uint64_t image) {
    (void)host; (void)image;
    errno = ENOSYS;
    return 0;
}

uint64_t blood_linux_screenshot(uint64_t host, const uint8_t *path, uint64_t path_len) {
    (void)host; (void)path; (void)path_len;
    errno = ENOSYS;
    return 0;
}

uint64_t blood_linux_post_next(uint64_t host, UiLinuxPostPass fn, void *ctx) {
    (void)host; (void)fn; (void)ctx;
    return 0;
}
uint64_t blood_linux_read_pixels(uint64_t host, uint8_t *dst, uint64_t dst_cap) {
    (void)host; (void)dst; (void)dst_cap;
    errno = ENOSYS;
    return 0uLL;
}

uint64_t blood_linux_display_at_pointer(uint64_t host, UiDisplayMetrics *out, uint64_t out_cap) {
    (void)host; (void)out; (void)out_cap;
    errno = ENOSYS;
    return 0;
}

uint64_t blood_linux_window_display(uint64_t host, UiDisplayMetrics *out, uint64_t out_cap) {
    (void)host; (void)out; (void)out_cap;
    errno = ENOSYS;
    return 0;
}

uint64_t blood_linux_close(uint64_t host) {
    if (host != 0) errno = ENOSYS;
    return 0;
}

// Unified WindowHost ABI (blood_ui_*, headless build without Wayland/XCB headers).
uint64_t blood_ui_capabilities(void) { return 0uLL; }
uint64_t blood_ui_now_ns(void) { return 0uLL; }
uint64_t blood_ui_open(uint64_t w, uint64_t h, const uint8_t *title, uint64_t title_len, uint64_t kind) {
    return blood_linux_open_kind(w, h, title, title_len, kind);
}
uint64_t blood_ui_close(uint64_t host) { return blood_linux_close(host); }
uint64_t blood_ui_adopt(uint64_t host) { (void)host; errno = ENOSYS; return 0uLL; }
uint64_t blood_ui_set_visible(uint64_t host, uint64_t visible) { return blood_linux_set_visible(host, visible); }
uint64_t blood_ui_set_title(uint64_t host, const uint8_t *title, uint64_t title_len) {
    (void)host; (void)title; (void)title_len; errno = ENOSYS; return 0u;
}
uint64_t blood_ui_set_theme(uint64_t host, uint64_t light) {
    (void)host; (void)light; errno = ENOSYS; return 0u;
}
uint64_t blood_ui_set_window_level(uint64_t host, uint64_t level) {
    (void)host; (void)level; errno = ENOSYS; return 0u;
}
void blood_ui_set_logical_size(uint64_t host, uint32_t w_pt, uint32_t h_pt) {
    (void)host; (void)w_pt; (void)h_pt; errno = ENOSYS;
}
uint64_t blood_ui_set_min_size(uint64_t host, float min_w_pt, float min_h_pt) {
    (void)host; (void)min_w_pt; (void)min_h_pt; errno = ENOSYS; return 0u;
}
uint64_t blood_ui_set_cursor(uint64_t host, uint32_t kind) {
    (void)host; (void)kind; errno = ENOSYS; return 0u;
}
uint64_t blood_ui_set_overlay_hits(uint64_t host, const ClipRect *rects, uint64_t rects_len, uint64_t blocking_len) {
    (void)host; (void)rects; (void)rects_len; (void)blocking_len; errno = ENOSYS; return 0uLL;
}
uint64_t blood_ui_toggle_fullscreen(uint64_t host) { return blood_linux_toggle_fullscreen(host); }
uint64_t blood_ui_post_event(uint64_t host, uint64_t kind, uint64_t mods, int64_t a, int64_t b) {
    return blood_linux_post_event(host, kind, mods, a, b);
}
uint64_t blood_ui_poll(uint64_t host, uint64_t wait_ms, HostEvent *ev_buf, uint64_t ev_cap) {
    return blood_linux_poll(host, wait_ms, ev_buf, ev_cap);
}
uint64_t blood_ui_poll_live(
    uint64_t host, uint64_t wait_ms, HostEvent *ev_buf, uint64_t ev_cap,
    UiLiveEventFn on_live, uint64_t ctx
) {
    (void)on_live; (void)ctx;
    return blood_linux_poll(host, wait_ms, ev_buf, ev_cap);
}
uint64_t blood_ui_present_frame(
    uint64_t host, const QuadInst *quads, uint64_t quad_count, const TriInst *tris, uint64_t tri_count,
    const IconRun *icons, uint64_t icon_count, const TextRun *runs, uint64_t run_count,
    const uint8_t *text_bytes, uint64_t text_len, const StrokeInst *strokes, uint64_t stroke_count,
    const ImageInst *images, uint64_t image_count, const ClipRect *clips, uint64_t clip_count,
    uint64_t flags, uint64_t sidebar_w_milli
) {
    (void)tris; (void)tri_count; (void)icons; (void)icon_count;
    return blood_linux_present(
        host, quads, quad_count, runs, run_count, text_bytes, text_len,
        strokes, stroke_count, images, image_count, clips, clip_count, flags, sidebar_w_milli
    );
}
uint64_t blood_ui_font(uint64_t host, uint64_t face, const uint8_t *spec, uint64_t spec_len, uint64_t weight) {
    return blood_linux_font(host, face, spec, spec_len, weight);
}
float blood_ui_measure_text(
    uint64_t host, const uint8_t *text, uint64_t text_len, float size_pt, uint64_t weight,
    const uint8_t *family, uint64_t family_len
) {
    (void)host; (void)text; (void)text_len; (void)size_pt; (void)weight; (void)family; (void)family_len;
    errno = ENOSYS;
    return 0.0f;
}
uint64_t blood_ui_font_metrics(uint64_t host, float size_pt, uint64_t face, float *out, uint64_t out_cap) {
    (void)host; (void)size_pt; (void)face; (void)out; (void)out_cap;
    errno = ENOSYS;
    return 0;
}
uint64_t blood_ui_text_ink(uint64_t host, const uint8_t *text, uint64_t text_len, float size_pt, uint64_t face, float line_h, float *out, uint64_t out_cap) {
    (void)host; (void)text; (void)text_len; (void)size_pt; (void)face; (void)line_h; (void)out; (void)out_cap;
    return 0uLL;
}
uint64_t blood_ui_image(uint64_t host, uint64_t image, const uint8_t *rgba, uint64_t rgba_len, uint64_t w, uint64_t h) {
    return blood_linux_image(host, image, rgba, rgba_len, w, h);
}
uint64_t blood_ui_image_release(uint64_t host, uint64_t image) { return blood_linux_image_release(host, image); }
uint64_t blood_ui_screenshot(uint64_t host, const uint8_t *path, uint64_t path_len) {
    return blood_linux_screenshot(host, path, path_len);
}
uint64_t blood_ui_read_pixels(uint64_t host, uint8_t *dst, uint64_t dst_cap) {
    return blood_linux_read_pixels(host, dst, dst_cap);
}
uint64_t blood_ui_display_at_pointer(uint64_t host, UiDisplayMetrics *out, uint64_t out_cap) {
    return blood_linux_display_at_pointer(host, out, out_cap);
}
uint64_t blood_ui_window_display(uint64_t host, UiDisplayMetrics *out, uint64_t out_cap) {
    return blood_linux_window_display(host, out, out_cap);
}
uint64_t blood_ui_set_ui_scale(uint64_t host, uint64_t scale_milli) {
    (void)host; (void)scale_milli; errno = ENOSYS; return 0u;
}
float blood_ui_ui_scale(uint64_t host) {
    if (host != 0) errno = ENOSYS;
    return 1.0f;
}
uint64_t blood_ui_register_hotkey(uint64_t host, uint64_t id, uint64_t key_code, uint64_t mods) {
    (void)host; (void)id; (void)key_code; (void)mods; return 0u;
}
uint64_t blood_ui_unregister_hotkey(uint64_t host, uint64_t id) { (void)host; (void)id; return 0u; }
uint64_t blood_ui_set_glass(uint64_t host, const GlassKnobs *knobs, uint64_t count) {
    (void)host; (void)knobs; (void)count; return 0u;
}
uint64_t blood_ui_upload_external_pixels(
    uint64_t host, uint64_t slot, const uint8_t *pixels, uint64_t pixels_len,
    uint64_t w, uint64_t h, uint64_t row_bytes, uint64_t order
) {
    (void)host; (void)slot; (void)pixels; (void)pixels_len; (void)w; (void)h; (void)row_bytes; (void)order;
    return 0u;
}
uint64_t blood_ui_clear_external_texture(uint64_t host, uint64_t slot) { (void)host; (void)slot; return 0u; }
// This backend has no external texture leases.
uint64_t blood_ui_gpu_fence(uint64_t host, uint64_t token) { (void)host; (void)token; return 0u; }
uint64_t blood_ui_evict_icon(uint64_t host, const uint8_t *key, uint64_t key_len) {
    (void)host; (void)key; (void)key_len; return 0u;
}
uint64_t blood_ui_haptic(uint64_t host, uint64_t kind) { (void)host; (void)kind; return 0u; }
uint64_t blood_ui_set_screen_share_private(uint64_t host, uint64_t hidden) { (void)host; (void)hidden; return 0u; }
uint64_t blood_ui_set_dock_icon_visible(uint64_t host, uint64_t visible) { (void)host; (void)visible; return 0u; }
uint64_t blood_ui_panel_has_key_focus(uint64_t host) { (void)host; return 0u; }
uint64_t blood_ui_panel_origin(uint64_t host, float *xy_out, uint64_t xy_cap) {
    (void)host; (void)xy_out; (void)xy_cap; return 0u;
}
uint64_t blood_ui_set_panel_origin(uint64_t host, float x, float y) { (void)host; (void)x; (void)y; return 0u; }
uint64_t blood_ui_hide_to_app(uint64_t host, int32_t target_pid) { (void)host; (void)target_pid; return 0u; }
int32_t  blood_ui_launch_prev_pid(uint64_t host) { (void)host; return 0; }
uint64_t blood_ui_reload_shaders(uint64_t host, const uint8_t *msl_src, uint64_t msl_len) {
    (void)host; (void)msl_src; (void)msl_len; return 0u;
}
uint64_t blood_ui_shader_reload_status(uint64_t host, uint8_t *msg_out, uint64_t msg_cap) {
    (void)host; (void)msg_out; (void)msg_cap; return 0u;
}
uint64_t blood_ui_a11y_update(
    uint64_t host,
    const UiA11yNode *nodes, uint64_t node_count,
    const uint64_t *removed, uint64_t removed_count,
    const uint8_t *text_bytes, uint64_t text_len,
    uint64_t focus_id, uint64_t focus_changed
) {
    (void)host; (void)nodes; (void)node_count; (void)removed; (void)removed_count;
    (void)text_bytes; (void)text_len; (void)focus_id; (void)focus_changed;
    errno = ENOSYS;
    return 0u;
}
// Termy: until the adapter is written nobody is served, so no tree is built.
uint64_t blood_ui_a11y_wanted(void) { return UI_A11Y_WANTED_NONE; }
uint64_t blood_ui_a11y_announce(uint64_t host, const uint8_t *text, uint64_t text_len, uint64_t polite) {
    (void)host; (void)text; (void)text_len; (void)polite;
    errno = ENOSYS;
    return 0u;
}
uint64_t blood_ui_set_ime_cursor(uint64_t host, const UiImeCursor *cursor, uint64_t count) {
    (void)host; (void)cursor; (void)count;
    errno = ENOSYS;
    return 0u;
}
uint64_t blood_ui_ime_preedit(uint64_t host, uint8_t *out, uint64_t out_cap) {
    (void)host; (void)out; (void)out_cap;
    errno = ENOSYS;
    return 0u;
}
uint64_t blood_ui_ime_commit(uint64_t host, uint8_t *out, uint64_t out_cap) {
    (void)host; (void)out; (void)out_cap;
    errno = ENOSYS;
    return 0u;
}
uint64_t blood_ui_watch_fd(uint64_t host, int32_t fd, uint32_t event_kind) {
    (void)host; (void)fd; (void)event_kind; return 0u;
}
uint64_t blood_ui_rearm_fd(uint64_t watch) { (void)watch; return 0u; }
uint64_t blood_ui_unwatch_fd(uint64_t watch) { (void)watch; return 0u; }
uint64_t blood_ui_font_features(uint64_t host, uint64_t face, const uint8_t *features, uint64_t features_len) {
    (void)host; (void)face; (void)features; (void)features_len; return 0uLL;
}
void blood_ui_wait(uint64_t wait_ms) { (void)wait_ms; }
uint64_t blood_ui_clipboard_read(uint64_t host, uint8_t *out, uint64_t cap) {
    (void)host; (void)out; (void)cap;
    errno = ENOSYS;
    return 0uLL;
}
uint64_t blood_ui_clipboard_write(uint64_t host, const uint8_t *text, uint64_t len) {
    (void)host; (void)text; (void)len;
    errno = ENOSYS;
    return 0uLL;
}
#endif

// Linux has no native caret map: pkg/ui/field_offsets.blood lays the line out in Blood
// over blood_ui_measure_text when this returns 0.
uint64_t blood_ui_field_offsets(uint64_t host, const uint8_t *text, uint64_t len, float size,
                                uint64_t face, const uint64_t *bytes, uint64_t count,
                                float *out, uint64_t cap) {
    (void)host; (void)text; (void)len; (void)size; (void)face; (void)bytes; (void)count; (void)out; (void)cap;
    return 0uLL;
}
