// Internal shared types and backend contracts for pkg/ui/linux/{shell,wayland,x11}_linux.c.
#pragma once
#ifndef _POSIX_C_SOURCE
#define _POSIX_C_SOURCE 200809L
#endif
#include "ui_linux.h"
#include "../ui_ime.h"
#include "../ui_inbox.h"

#if UI_LINUX_HAS_SHELL
#include "third_party/xdg-shell-client-protocol.h"
#include "third_party/xdg-decoration-unstable-v1-client-protocol.h"
#if UI_LINUX_HAS_TEXT_INPUT
#include "third_party/text-input-unstable-v3-client-protocol.h"
#endif
// Termy.
#include "third_party/cursor-shape-v1-client-protocol.h"
#include "third_party/tablet-unstable-v2-client-protocol.h"
#include "third_party/primary-selection-unstable-v1-client-protocol.h"
#include "third_party/xdg-activation-v1-client-protocol.h"
#include "third_party/fractional-scale-v1-client-protocol.h"
#include "third_party/viewporter-client-protocol.h"
#include "third_party/ext-background-effect-v1-client-protocol.h"
#include "third_party/org-kde-kwin-blur-client-protocol.h"
#include "../ui_host_table.h"
#include "../ui_shell_core.h"
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <math.h>
#include <poll.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/uio.h>
#include <time.h>
#include <unistd.h>
#include <wayland-client.h>
#include <xcb/xcb.h>
#include <xcb/xcbext.h>
// Termy: themed pointer shapes.
#if defined(__has_include)
#  if __has_include(<xcb/xcb_cursor.h>)
#    define UI_LINUX_HAS_XCB_CURSOR 1
#    include <xcb/xcb_cursor.h>
#  endif
#  if __has_include(<wayland-cursor.h>)
#    define UI_LINUX_HAS_WL_CURSOR 1
#    include <wayland-cursor.h>
#  endif
#endif
#ifndef UI_LINUX_HAS_XCB_CURSOR
#  define UI_LINUX_HAS_XCB_CURSOR 0
#endif
#ifndef UI_LINUX_HAS_WL_CURSOR
#  define UI_LINUX_HAS_WL_CURSOR 0
#endif
#if !defined(UI_LINUX_HAS_XRANDR) && defined(__has_include)
#  if __has_include(<xcb/randr.h>)
#    define UI_LINUX_HAS_XRANDR 1
#    include <xcb/randr.h>
#  endif
#endif
#ifndef UI_LINUX_HAS_XRANDR
#  define UI_LINUX_HAS_XRANDR 0
#endif
#include <xkbcommon/xkbcommon.h>
#include <xkbcommon/xkbcommon-compose.h>
#include <xkbcommon/xkbcommon-keysyms.h>


// When shell_linux.c unity-includes wayland_linux.c and x11_linux.c (default so package.blood
// requires no extra c_sources), internal helpers stay translation-unit static. Compiling each .c
// standalone (or with -DUI_LINUX_SHELL_SEPARATE_TU) gives them external linkage with zero warnings.
#ifdef UI_LINUX_SHELL_UNITY
#  define UI_LINUX_INTERNAL static
#else
#  define UI_LINUX_INTERNAL
#endif

#define INBOX_CAP   256u
#define BENCH_MAX   512u
#define MAX_OUTPUTS 8u
#define TICK_NS     8333333uLL
#define WL_FRAME_WAIT_NS 100000000uLL

#define EV_TICK   1u
#define EV_RESIZE 2u
#define EV_MOVE   3u
#define EV_DOWN   4u
#define EV_UP     5u
#define EV_SCROLL 6u
#define EV_KEY    7u
#define EV_TEXT   8u
#define EV_QUIT   10u
#define EV_BLUR   12u
#define EV_FOCUS  13u
#define EV_MODS   14u

// HostEvent.mods, as the Mac host sends them.
#define MOD_PRIMARY 1u
#define MOD_SHIFT   2u
#define MOD_ALT     4u
#define MOD_SUPER   8u
#define MOD_REPEAT  16u
// Termy: lock state on key events, and the pointer button of EV_DOWN and EV_UP.
#define MOD_CAPS_LOCK 32u
#define MOD_NUM_LOCK  64u
#define BUTTON_RIGHT   (1u << 16)
#define BUTTON_MIDDLE  (2u << 16)
#define BUTTON_BACK    (3u << 16)
#define BUTTON_FORWARD (4u << 16)
_Static_assert(MOD_REPEAT == UI_MOD_REPEAT, "MOD_REPEAT must match UI_MOD_REPEAT");

typedef struct LinuxShell {
    UiSurfaceKind kind;
    UiGpu        *gpu;
    uint32_t      w_pt, h_pt;
    float         scale;
    float         ui_scale;
    float         min_w_pt;
    float         min_h_pt;
    bool          fullscreen;
    bool          animating;
    atomic_bool   dead;
    bool          focused;
    bool          is_panel;
    bool          is_overlay;
    bool          no_key;
    bool          ignores_mouse;
    bool          activating;
    uint64_t      next_tick_ns;
    char          title[256];

    // Headless: the PNG close writes, and how many events the input script runs before it quits.
    bool          custom_headless;
    bool          headless_daemon;
    const char   *png_path;
    char          png_buf[1024];
    int           script_step;
    int           script_len;
    // Live windowed --frames N limit (0 = unlimited).
    int           live_frame_limit;
    uint32_t      live_frames_presented;
    bool          live_quit_sent;

    // Wayland
    struct wl_display    *wl_dpy;
    struct wl_registry   *wl_reg;
    struct wl_compositor *wl_comp;
    uint32_t              wl_comp_ver;
    int32_t               wl_buffer_scale;
    struct xdg_wm_base   *xdg_base;
    struct zxdg_decoration_manager_v1 *deco_mgr;
    struct zxdg_toplevel_decoration_v1 *deco;
    struct wl_seat       *wl_seat;
    uint32_t              wl_seat_ver;
    struct wl_keyboard   *wl_kbd;
    struct wl_pointer    *wl_ptr;
    struct wl_output     *wl_out[MAX_OUTPUTS];
    int32_t               out_x[MAX_OUTPUTS];
    int32_t               out_y[MAX_OUTPUTS];
    int32_t               out_w_px[MAX_OUTPUTS];
    int32_t               out_h_px[MAX_OUTPUTS];
    int32_t               out_scale[MAX_OUTPUTS];
    uint32_t              out_n;
    uint32_t              active_out;
    bool                  has_active_out;
    struct wl_surface    *wl_surf;
    struct xdg_surface   *xdg_surf;
    struct xdg_toplevel  *xdg_top;
#if UI_LINUX_HAS_TEXT_INPUT
    struct zwp_text_input_manager_v3 *ti_mgr;
    struct zwp_text_input_v3         *ti;
    bool                              ti_pending_preedit;
    bool                              ti_pending_commit;
    char                              ti_preedit_pend[UI_IME_BUF_CAP];
    uint32_t                          ti_preedit_pend_len;
    int32_t                           ti_preedit_pend_begin;
    int32_t                           ti_preedit_pend_end;
    char                              ti_commit_pend[UI_IME_BUF_CAP];
    uint32_t                          ti_commit_pend_len;
#endif
    struct wl_callback   *frame_cb;
    bool                  frame_skipped;
    bool                  configured;
    int32_t               pending_w, pending_h;
    bool                  pending_full;
    double                ptr_x, ptr_y;
    bool                  axis_fine;
    double                axis_by[2];    // Termy: since the last wl_pointer.frame, by wl_pointer.axis
    int32_t               axis_steps[2];

    // Keyboard: xkbcommon state, and key repeat on Wayland (X11 repeats on its own).
    struct xkb_context   *xkb_ctx;
    struct xkb_keymap    *xkb_map;
    struct xkb_state     *xkb_st;
    // Termy: dead keys and Compose, and the keycode of the key event in hand.
    struct xkb_compose_table *compose_table;
    struct xkb_compose_state *compose;
    uint32_t              cur_kc;
    // Termy: the keys whose press reached the app, so one an input method took has no release.
    uint8_t               down[32];
    // Termy: the X11 input method connection and context, and the modifiers last reported.
    void                 *xim;
    uint16_t              xic;
    bool                  xic_ready;
    bool                  ime_on;
    int16_t               ime_x, ime_y;
    uint32_t              x11_mods;
    int32_t               rep_rate;
    int32_t               rep_delay_ms;
    bool                  rep_active;
    uint32_t              rep_key;
    uint64_t              rep_next_ns;

    // X11
    xcb_connection_t *xcb;
    // Termy: Vulkan presents over a connection of its own. Its threads read what comes in, and an
    // event of the window's they read would wait in memory while the window sleeps on the socket.
    xcb_connection_t *xcb_gpu;
    xcb_window_t      xwin;
    // Termy: an event read ahead to tell an auto-repeat's release from the last one.
    xcb_generic_event_t *x11_ahead;
    xcb_window_t      xroot;
    uint16_t          xscr_w, xscr_h;
    xcb_atom_t        wm_protocols, wm_delete, net_state, net_full, net_above, net_workarea;
    uint32_t          x11_last_rel_time;
    uint8_t           x11_last_rel_detail;
    bool              x11_has_rel;
    // Latched by X11 expose/map and Wayland frame_done on skipped frames; drained as EV_RESIZE
    // with the current dimensions.
    bool              repaint_pending;
    bool              x11_has_xkb;
    bool              x11_mods_valid;
    bool              x11_mods_dirty;
    bool              x11_lock_map_empty;
    bool              x11_xkb_shifted_caps_only;
    uint8_t           x11_xkb_ev;
    uint8_t           x11_xkb_core_dev;
    xcb_atom_t        xkb_rules_names;
    xcb_keysym_t     *x11_syms;
    uint8_t           x11_min_kc;
    uint8_t           x11_max_kc;
    uint8_t           x11_syms_per_kc;
    uint8_t           x11_mod_num_lock;
    uint8_t           x11_mod_mode_switch;
    uint8_t           x11_mod_level3;
    uint8_t           x11_mod_level5;
    uint8_t           x11_mod_preserve;
    uint8_t           x11_lock_mode;
    uint8_t           x11_xkb_mod_num;
    uint8_t           x11_xkb_mod_level3;
    uint8_t           x11_xkb_mod_level5;
    uint64_t          x11_mod_kc_bits[4];
    char             *x11_xkb_names;
    uint16_t          x11_xkb_names_len;

    pthread_mutex_t mu;
    bool            mu_init;
    int             wake_fds[2];
    UiShellCore     core;
    HostEvent inbox[INBOX_CAP];
    uint32_t  head, tail;
    bool      quit_pending;
    uint32_t  quit_pending_mods;
    uint64_t  quit_pending_ns;
#if UI_LINUX_HAS_ATSPI
    UiLinuxA11y *a11y;
    double       a11y_at[2]; // the window's place on the screen, as a reader was told it
#endif
#if UI_LINUX_HAS_TEXT_INPUT
    char         ime_preedit[UI_IME_BUF_CAP];
    uint32_t     ime_preedit_len;
    UiImeCommitQueue ime_commits;
#endif

    // Termy: what the app has not been told yet (termy_linux.c), oldest first.
    struct TermyNote *notes, *notes_last;
    // Termy: the pointer's shape, and window states beside full screen.
    uint32_t cursor;
    bool     maximized, minimized;
    // Termy: how the window opened (blood_ui_next_window).
    bool     placed, inactive, transparent, open_maximized, open_full;
    int32_t  place_x, place_y;
    uint32_t place_w, place_h;
    // Termy: the window's part of the launcher icon (termy_dbus.c).
    uint32_t bar_state, bar_percent, bar_count;
    // Termy: X11 (termy_x11.c).
    struct {
        xcb_atom_t max_h, max_v, hidden, moveresize, active, change_state, frame_extents, user_time, startup_begin, startup_more;
        xcb_atom_t dnd_enter, dnd_position, dnd_status, dnd_leave, dnd_drop, dnd_finished, dnd_types, dnd_copy, uri_list;
        xcb_atom_t xsettings, xsettings_prop;
        xcb_window_t xsettings_win;
        xcb_cursor_t cursors[UI_CURSOR_LAST + 1u];
#if UI_LINUX_HAS_XCB_CURSOR
        xcb_cursor_context_t *cursor_ctx;
#endif
        // The session named a font size, so every display has one scale.
        bool           one_scale;
        xcb_colormap_t cmap;
        xcb_visualid_t visual;
        uint8_t        depth;
        xcb_window_t   dnd_from;
        uint32_t       dnd_version;
        bool           dnd_files, dnd_dropped;
        int32_t        dnd_x, dnd_y;
    } x;
    // Termy: Wayland (termy_wayland.c).
    struct {
        struct wp_cursor_shape_manager_v1 *shape_mgr;
        struct wp_cursor_shape_device_v1  *shape_dev;
#if UI_LINUX_HAS_WL_CURSOR
        struct wl_shm           *shm;
        struct wl_cursor_theme  *theme;
        int32_t                  theme_scale;
        struct wl_surface       *cursor_surf;
#endif
        uint32_t ptr_serial, press_serial;
        bool     ptr_inside;
        struct xdg_activation_v1 *activation;
        bool     attention;
        struct wp_fractional_scale_manager_v1 *frac_mgr;
        struct wp_fractional_scale_v1         *frac;
        struct wp_viewporter    *viewporter;
        struct wp_viewport      *viewport;
        uint32_t frac_120;
        struct ext_background_effect_manager_v1 *effect_mgr;
        struct ext_background_effect_surface_v1 *effect;
        bool     effect_blurs;
        struct org_kde_kwin_blur_manager *kwin_mgr;
        struct org_kde_kwin_blur         *kwin_blur;
        bool     blur;
        struct zwp_primary_selection_device_manager_v1 *prim_mgr;
        struct zwp_primary_selection_device_v1 *prim_dev;
        struct zwp_primary_selection_source_v1 *prim_src;
        struct zwp_primary_selection_offer_v1  *prim_offer;
        char     prim_mime[64];
        int      prim_rank;
        uint8_t *prim_buf;
        size_t   prim_len;
        struct wl_data_offer *dnd;
        bool     dnd_files;
        double   dnd_x, dnd_y;
        bool     pending_max;
        // The compositor draws no frame, so the app does; the sides it is tiled at (top, right,
        // bottom, left: bits 0..3), and whether it may minimize and maximize.
        bool     own_frame;
        uint8_t  tiled, pending_tiled;
        bool     no_minimize, no_maximize;
        // The size in points it last had as a window of its own, not filling the screen or a tile.
        uint32_t float_w, float_h;
    } w;

    // Headless telemetry: frames by kind, and GPU submit samples (microseconds).
    uint32_t  paint_n, relayout_n, rebuild_n;
    uint64_t  gpu_us[BENCH_MAX];
    uint32_t  gpu_n;
    uint32_t  last_quads, last_runs, last_strokes, last_images;
} LinuxShell;

static inline void ui_linux_scrub(uint8_t *buf, size_t len) {
    if (!buf || len == 0u) return;
    volatile uint8_t *p = (volatile uint8_t *)buf;
    for (size_t i = 0u; i < len; i++) p[i] = 0u;
}

// Core dispatcher helpers (shell_linux.c).
UI_LINUX_INTERNAL uint64_t mono_ns(void);
#if UI_LINUX_HAS_TEXT_INPUT
UI_LINUX_INTERNAL bool     ui_linux_push_locked(LinuxShell *s, HostEvent ev);
#endif
UI_LINUX_INTERNAL void     ui_linux_push(LinuxShell *s, HostEvent ev);
UI_LINUX_INTERNAL void     ui_linux_request_repaint(LinuxShell *s);
UI_LINUX_INTERNAL void     drain_wake(LinuxShell *s);
UI_LINUX_INTERNAL void     set_focus(LinuxShell *s, bool on);
UI_LINUX_INTERNAL int32_t  clamp_fp16(double v);
UI_LINUX_INTERNAL void     push_point(LinuxShell *s, uint32_t kind, uint32_t mods, double x_pt, double y_pt);
UI_LINUX_INTERNAL void     key_up(LinuxShell *s, uint32_t key);
UI_LINUX_INTERNAL float    ui_scale_of(const LinuxShell *s);
UI_LINUX_INTERNAL float    effective_scale(const LinuxShell *s);
UI_LINUX_INTERNAL void     ui_linux_wayland_gpu_dims(LinuxShell *s, float es, uint32_t *gw_out, uint32_t *gh_out, float *es_out);
UI_LINUX_INTERNAL void     resize_gpu_for_shell(LinuxShell *s);
UI_LINUX_INTERNAL void     set_size(LinuxShell *s, uint32_t w, uint32_t h);
UI_LINUX_INTERNAL void     shell_die(LinuxShell *s);
UI_LINUX_INTERNAL uint32_t xkb_mods(struct xkb_state *st);
UI_LINUX_INTERNAL void     key_down(LinuxShell *s, uint32_t key);
UI_LINUX_INTERNAL void     key_down_sym_repeat(LinuxShell *s, xkb_keysym_t sym, uint32_t text_ch, bool is_repeat);
UI_LINUX_INTERNAL void     key_down_repeat(LinuxShell *s, uint32_t key, bool is_repeat);
#if UI_LINUX_HAS_TEXT_INPUT
UI_LINUX_INTERNAL void     ui_linux_ime_queue_commit_locked(LinuxShell *s, const uint8_t *bytes, uint32_t len, bool composed, uint64_t ts);
#endif

// Wayland backend (wayland_linux.c).
UI_LINUX_INTERNAL void     sync_wayland_min_size(LinuxShell *s);
UI_LINUX_INTERNAL void     teardown_wayland(LinuxShell *s);
UI_LINUX_INTERNAL bool     open_wayland(LinuxShell *s);
UI_LINUX_INTERNAL bool     wayland_wait(LinuxShell *s, int timeout);
UI_LINUX_INTERNAL void     wayland_dispatch_pending(LinuxShell *s);
UI_LINUX_INTERNAL void     wayland_request_frame(LinuxShell *s);
UI_LINUX_INTERNAL void     wayland_drop_frame(LinuxShell *s);
UI_LINUX_INTERNAL bool     wayland_frame_ready(LinuxShell *s);
UI_LINUX_INTERNAL uint64_t wayland_set_visible(LinuxShell *s);
UI_LINUX_INTERNAL uint64_t wayland_toggle_fullscreen(LinuxShell *s);
UI_LINUX_INTERNAL void     wayland_set_title(LinuxShell *s);
UI_LINUX_INTERNAL uint64_t fill_wayland_display(const LinuxShell *s, UiDisplayMetrics *out);
#if UI_LINUX_HAS_TEXT_INPUT
UI_LINUX_INTERNAL uint64_t wayland_sync_ime_cursor(LinuxShell *s, UiImeCursor next);
#endif

// Termy: input methods over XIM (x11_ime.c).
#if defined(__has_include) && UI_LINUX_HAS_TEXT_INPUT
#  if __has_include(<xcb-imdkit/imclient.h>)
#    define UI_LINUX_HAS_XIM 1
#  endif
#endif
#ifndef UI_LINUX_HAS_XIM
#  define UI_LINUX_HAS_XIM 0
#endif
UI_LINUX_INTERNAL void     x11_ime_open(LinuxShell *s, int screen);
UI_LINUX_INTERNAL void     x11_ime_close(LinuxShell *s);
UI_LINUX_INTERNAL bool     x11_ime_filter(LinuxShell *s, xcb_generic_event_t *ev);
UI_LINUX_INTERNAL bool     x11_ime_forward(LinuxShell *s, xcb_key_press_event_t *ev);
UI_LINUX_INTERNAL void     x11_ime_focus(LinuxShell *s, bool on);
UI_LINUX_INTERNAL uint64_t x11_ime_set_cursor(LinuxShell *s, UiImeCursor cursor);
UI_LINUX_INTERNAL void     x11_key_event(LinuxShell *s, const xcb_key_press_event_t *kp, bool synthetic);

// X11/XCB backend (x11_linux.c).
UI_LINUX_INTERNAL void     configure_x11_window_size(LinuxShell *s);
UI_LINUX_INTERNAL void     sync_x11_min_size(LinuxShell *s);
UI_LINUX_INTERNAL bool     open_x11(LinuxShell *s);
UI_LINUX_INTERNAL void     teardown_x11(LinuxShell *s);
UI_LINUX_INTERNAL void     pump_x11(LinuxShell *s);
UI_LINUX_INTERNAL void     x11_wait(LinuxShell *s, int timeout);
UI_LINUX_INTERNAL void     x11_set_visible(LinuxShell *s);
UI_LINUX_INTERNAL uint64_t x11_set_window_level(LinuxShell *s, uint64_t level);
UI_LINUX_INTERNAL uint64_t x11_toggle_fullscreen(LinuxShell *s);
UI_LINUX_INTERNAL void     x11_set_title(LinuxShell *s);
UI_LINUX_INTERNAL uint64_t fill_x11_display(LinuxShell *s, bool at_pointer, UiDisplayMetrics *out);

// Termy (termy_linux.c, termy_x11.c, termy_wayland.c, termy_dbus.c).
UI_LINUX_INTERNAL void     termy_note(LinuxShell *s, uint32_t kind, int32_t a, int32_t b, const char *strings, size_t len);
UI_LINUX_INTERNAL void     termy_note_uris(LinuxShell *s, const uint8_t *list, size_t len, double x_pt, double y_pt);
UI_LINUX_INTERNAL void     termy_free(LinuxShell *s);
UI_LINUX_INTERNAL const char *termy_app_id(void);
UI_LINUX_INTERNAL const char *const *termy_cursor_names(uint32_t kind);

#endif // UI_LINUX_HAS_SHELL
