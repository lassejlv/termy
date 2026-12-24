// Termy: what a terminal asks of a Wayland window beyond wayland_linux.c: fractional scales,
// pointer shapes, moving, raising and flashing the window, a blur behind it, the primary selection,
// and files dropped on it.
// Included by wayland_linux.c after its clipboard, whose data device also brings the drops.

// --- Scale -------------------------------------------------------------------------------------

// The compositor's scale in 120ths; with one, buffers keep scale 1 and the viewport says how large
// the surface is.
static void wl_frac_preferred(void *d, struct wp_fractional_scale_v1 *f, uint32_t scale) {
    (void)f;
    LinuxShell *s = d;
    if (scale == 0u || scale == s->w.frac_120) return;
    s->w.frac_120 = scale;
    s->scale = (float)scale / 120.0f;
    resize_gpu_for_shell(s);
    ui_linux_push(s, (HostEvent){ .kind = EV_RESIZE, .a = (int32_t)(s->w_pt * 16u), .b = (int32_t)(s->h_pt * 16u), .t_ns = mono_ns() });
}
static const struct wp_fractional_scale_v1_listener wl_frac_l = { .preferred_scale = wl_frac_preferred };

// The window moved to an output with another whole-number scale, where there are no fractional ones.
static void wl_output_scale_changed(LinuxShell *s) {
    if (s->w.frac || s->wl_comp_ver < 3u || !s->has_active_out || s->active_out >= s->out_n) return;
    int32_t k = s->out_scale[s->active_out];
    if (k < 1 || k > 4 || (float)k == s->scale) return;
    s->scale = (float)k;
    resize_gpu_for_shell(s);
    ui_linux_push(s, (HostEvent){ .kind = EV_RESIZE, .a = (int32_t)(s->w_pt * 16u), .b = (int32_t)(s->h_pt * 16u), .t_ns = mono_ns() });
}

// --- Pointer shapes ----------------------------------------------------------------------------

static uint32_t wl_shape_of(uint32_t kind) {
    static const uint32_t shapes[UI_CURSOR_LAST + 1u] = {
        WP_CURSOR_SHAPE_DEVICE_V1_SHAPE_DEFAULT, WP_CURSOR_SHAPE_DEVICE_V1_SHAPE_POINTER, WP_CURSOR_SHAPE_DEVICE_V1_SHAPE_TEXT,
        WP_CURSOR_SHAPE_DEVICE_V1_SHAPE_EW_RESIZE, WP_CURSOR_SHAPE_DEVICE_V1_SHAPE_NS_RESIZE, 0u,
        WP_CURSOR_SHAPE_DEVICE_V1_SHAPE_ALIAS, WP_CURSOR_SHAPE_DEVICE_V1_SHAPE_CELL, WP_CURSOR_SHAPE_DEVICE_V1_SHAPE_COPY,
        WP_CURSOR_SHAPE_DEVICE_V1_SHAPE_CROSSHAIR, WP_CURSOR_SHAPE_DEVICE_V1_SHAPE_N_RESIZE, WP_CURSOR_SHAPE_DEVICE_V1_SHAPE_S_RESIZE,
        WP_CURSOR_SHAPE_DEVICE_V1_SHAPE_E_RESIZE, WP_CURSOR_SHAPE_DEVICE_V1_SHAPE_W_RESIZE, WP_CURSOR_SHAPE_DEVICE_V1_SHAPE_NESW_RESIZE,
        WP_CURSOR_SHAPE_DEVICE_V1_SHAPE_NWSE_RESIZE, WP_CURSOR_SHAPE_DEVICE_V1_SHAPE_COL_RESIZE, WP_CURSOR_SHAPE_DEVICE_V1_SHAPE_ROW_RESIZE,
        WP_CURSOR_SHAPE_DEVICE_V1_SHAPE_GRAB, WP_CURSOR_SHAPE_DEVICE_V1_SHAPE_GRABBING, WP_CURSOR_SHAPE_DEVICE_V1_SHAPE_HELP,
        WP_CURSOR_SHAPE_DEVICE_V1_SHAPE_MOVE, WP_CURSOR_SHAPE_DEVICE_V1_SHAPE_NOT_ALLOWED, WP_CURSOR_SHAPE_DEVICE_V1_SHAPE_PROGRESS,
        WP_CURSOR_SHAPE_DEVICE_V1_SHAPE_WAIT, WP_CURSOR_SHAPE_DEVICE_V1_SHAPE_ZOOM_IN, WP_CURSOR_SHAPE_DEVICE_V1_SHAPE_ZOOM_OUT,
    };
    return shapes[kind <= UI_CURSOR_LAST ? kind : 0u];
}

// Gives the pointer its shape, which Wayland asks for again on every entry: by name where the
// compositor draws it, else from the theme.
static uint64_t wl_apply_cursor(LinuxShell *s) {
    if (!s->wl_ptr || !s->w.ptr_inside) return 1u;
    if (s->cursor == UI_CURSOR_HIDDEN) {
        wl_pointer_set_cursor(s->wl_ptr, s->w.ptr_serial, NULL, 0, 0);
        return 1u;
    }
    if (s->w.shape_mgr && !s->w.shape_dev) s->w.shape_dev = wp_cursor_shape_manager_v1_get_pointer(s->w.shape_mgr, s->wl_ptr);
    if (s->w.shape_dev) {
        wp_cursor_shape_device_v1_set_shape(s->w.shape_dev, s->w.ptr_serial, wl_shape_of(s->cursor));
        return 1u;
    }
#if UI_LINUX_HAS_WL_CURSOR
    int32_t k = s->wl_comp_ver >= 3u ? (int32_t)ceilf(s->scale) : 1;
    if (!s->w.shm) return 0u;
    if (!s->w.theme || s->w.theme_scale != k) {
        const char *env = getenv("XCURSOR_SIZE");
        long size = env ? strtol(env, NULL, 10) : 0;
        if (size < 1 || size > 256) size = 24;
        if (s->w.theme) wl_cursor_theme_destroy(s->w.theme);
        s->w.theme = wl_cursor_theme_load(getenv("XCURSOR_THEME"), (int)size * k, s->w.shm);
        s->w.theme_scale = k;
    }
    if (!s->w.theme) return 0u;
    struct wl_cursor *found = NULL;
    for (const char *const *name = termy_cursor_names(s->cursor); *name && !found; name++) found = wl_cursor_theme_get_cursor(s->w.theme, *name);
    for (const char *const *name = termy_cursor_names(UI_CURSOR_DEFAULT); *name && !found; name++) found = wl_cursor_theme_get_cursor(s->w.theme, *name);
    if (!found || found->image_count == 0u) return 0u;
    if (!s->w.cursor_surf) s->w.cursor_surf = wl_compositor_create_surface(s->wl_comp);
    struct wl_cursor_image *image = found->images[0];
    struct wl_buffer *buffer = wl_cursor_image_get_buffer(image);
    if (!s->w.cursor_surf || !buffer) return 0u;
    if (s->wl_comp_ver >= 3u) wl_surface_set_buffer_scale(s->w.cursor_surf, k);
    wl_surface_attach(s->w.cursor_surf, buffer, 0, 0);
    wl_surface_damage(s->w.cursor_surf, 0, 0, INT32_MAX, INT32_MAX);
    wl_surface_commit(s->w.cursor_surf);
    wl_pointer_set_cursor(s->wl_ptr, s->w.ptr_serial, s->w.cursor_surf, (int32_t)image->hotspot_x / k, (int32_t)image->hotspot_y / k);
    return 1u;
#else
    return 0u;
#endif
}

// --- Moving, states, activation ------------------------------------------------------------------

static uint64_t wl_start_drag(LinuxShell *s) {
    if (!s->xdg_top || !s->wl_seat || s->w.press_serial == 0u) return 0u;
    xdg_toplevel_move(s->xdg_top, s->wl_seat, s->w.press_serial);
    return 1u;
}

// GNOME draws no frame around a window and offers no zxdg_decoration_manager_v1. RUNE_LINUX_FRAME, as
// in the Rust app: 0 never draws one, 1 always does.
static bool wl_wants_own_frame(bool server_draws) {
    const char *forced = getenv("RUNE_LINUX_FRAME");
    if (forced && strcmp(forced, "0") == 0) return false;
    if (forced && strcmp(forced, "1") == 0) return true;
    return !server_draws;
}

// 'edge' is xdg_toplevel's: 1 top, 2 bottom, 4 left, 8 right, a corner both of its sides.
static uint64_t wl_start_resize(LinuxShell *s, uint32_t edge) {
    if (!s->xdg_top || !s->wl_seat || s->w.press_serial == 0u) return 0u;
    xdg_toplevel_resize(s->xdg_top, s->wl_seat, s->w.press_serial, edge);
    return 1u;
}

// The compositor's own menu for the window, at the pointer.
static uint64_t wl_window_menu(LinuxShell *s) {
    if (!s->xdg_top || !s->wl_seat || s->w.press_serial == 0u) return 0u;
    double us = (double)ui_scale_of(s);
    xdg_toplevel_show_window_menu(s->xdg_top, s->wl_seat, s->w.press_serial, (int32_t)lround(s->ptr_x * us), (int32_t)lround(s->ptr_y * us));
    return 1u;
}

static uint64_t wl_toggle_maximized(LinuxShell *s) {
    if (!s->xdg_top) return 0u;
    if (s->maximized) xdg_toplevel_unset_maximized(s->xdg_top);
    else xdg_toplevel_set_maximized(s->xdg_top);
    return 1u;
}

static uint64_t wl_minimize(LinuxShell *s) {
    if (!s->xdg_top) return 0u;
    xdg_toplevel_set_minimized(s->xdg_top);
    return 1u;
}

static void wl_token_done(void *d, struct xdg_activation_token_v1 *t, const char *token) {
    LinuxShell *s = d;
    if (s->w.activation && s->wl_surf) xdg_activation_v1_activate(s->w.activation, token, s->wl_surf);
    xdg_activation_token_v1_destroy(t);
    s->w.attention = false;
}
static const struct xdg_activation_token_v1_listener wl_token_l = { .done = wl_token_done };

// Asks the compositor to bring the window forward. It does so when the person's last input backs
// the request, and marks the window as wanting attention when it does not.
static uint64_t wl_activate(LinuxShell *s, bool with_input) {
    if (!s->w.activation || !s->wl_surf) return 0u;
    if (s->w.attention) return 1u;
    struct xdg_activation_token_v1 *t = xdg_activation_v1_get_activation_token(s->w.activation);
    if (!t) return 0u;
    WlClipState *cs = wl_clip_find(s);
    s->w.attention = true;
    xdg_activation_token_v1_add_listener(t, &wl_token_l, s);
    if (with_input && s->wl_seat && cs && cs->has_serial) xdg_activation_token_v1_set_serial(t, cs->last_serial, s->wl_seat);
    xdg_activation_token_v1_set_surface(t, s->wl_surf);
    xdg_activation_token_v1_commit(t);
    return 1u;
}

// Brings the window forward with a launch's own token; before its first frame too, as winit does.
static uint64_t wl_activate_with(LinuxShell *s, const char *token) {
    if (!s->w.activation || !s->wl_surf) return 0u;
    xdg_activation_v1_activate(s->w.activation, token, s->wl_surf);
    return 1u;
}

// --- Blur ----------------------------------------------------------------------------------------

static void wl_effect_caps(void *d, struct ext_background_effect_manager_v1 *m, uint32_t flags) {
    (void)m;
    ((LinuxShell *)d)->w.effect_blurs = (flags & EXT_BACKGROUND_EFFECT_MANAGER_V1_CAPABILITY_BLUR) != 0u;
}
static const struct ext_background_effect_manager_v1_listener wl_effect_l = { .capabilities = wl_effect_caps };

// Blurs what is behind the whole window; whether the compositor can.
static uint64_t wl_set_blur(LinuxShell *s, bool on) {
    if (!s->wl_surf) return 0u;
    bool can = false;
    if (s->w.effect_mgr && s->w.effect_blurs) {
        can = true;
        if (on && !s->w.effect) s->w.effect = ext_background_effect_manager_v1_get_background_effect(s->w.effect_mgr, s->wl_surf);
        if (s->w.effect) {
            struct wl_region *all = on ? wl_compositor_create_region(s->wl_comp) : NULL;
            if (all) wl_region_add(all, 0, 0, INT32_MAX, INT32_MAX);
            ext_background_effect_surface_v1_set_blur_region(s->w.effect, all);
            if (all) wl_region_destroy(all);
        }
    } else if (s->w.kwin_mgr) {
        can = true;
        if (on && !s->w.kwin_blur) {
            s->w.kwin_blur = org_kde_kwin_blur_manager_create(s->w.kwin_mgr, s->wl_surf);
            if (s->w.kwin_blur) {
                org_kde_kwin_blur_set_region(s->w.kwin_blur, NULL);
                org_kde_kwin_blur_commit(s->w.kwin_blur);
            }
        } else if (!on && s->w.kwin_blur) {
            org_kde_kwin_blur_manager_unset(s->w.kwin_mgr, s->wl_surf);
            org_kde_kwin_blur_release(s->w.kwin_blur);
            s->w.kwin_blur = NULL;
        }
    }
    s->w.blur = on && can;
    ui_linux_request_repaint(s); // both take effect with the surface's next commit
    return s->w.blur ? 1u : 0u;
}

// --- Primary selection ---------------------------------------------------------------------------

static void wl_prim_offer_mime(void *d, struct zwp_primary_selection_offer_v1 *o, const char *mime) {
    (void)o;
    LinuxShell *s = d;
    wl_clip_record_mime(s->w.prim_mime, sizeof(s->w.prim_mime), &s->w.prim_rank, mime);
}
static const struct zwp_primary_selection_offer_v1_listener wl_prim_offer_l = { .offer = wl_prim_offer_mime };

static void wl_prim_data_offer(void *d, struct zwp_primary_selection_device_v1 *dev, struct zwp_primary_selection_offer_v1 *o) {
    (void)dev;
    LinuxShell *s = d;
    if (s->w.prim_offer) zwp_primary_selection_offer_v1_destroy(s->w.prim_offer);
    s->w.prim_offer = o;
    s->w.prim_mime[0] = '\0';
    s->w.prim_rank = 0;
    if (o) zwp_primary_selection_offer_v1_add_listener(o, &wl_prim_offer_l, s);
}
static void wl_prim_selection(void *d, struct zwp_primary_selection_device_v1 *dev, struct zwp_primary_selection_offer_v1 *o) {
    (void)dev;
    LinuxShell *s = d;
    if (!o && s->w.prim_offer) {
        zwp_primary_selection_offer_v1_destroy(s->w.prim_offer);
        s->w.prim_offer = NULL;
    }
}
static const struct zwp_primary_selection_device_v1_listener wl_prim_device_l = { .data_offer = wl_prim_data_offer, .selection = wl_prim_selection };

static void wl_prim_drop_source(LinuxShell *s) {
    if (s->w.prim_src) zwp_primary_selection_source_v1_destroy(s->w.prim_src);
    s->w.prim_src = NULL;
    free(s->w.prim_buf);
    s->w.prim_buf = NULL;
    s->w.prim_len = 0u;
}
static void wl_prim_send(void *d, struct zwp_primary_selection_source_v1 *src, const char *mime, int32_t fd) {
    LinuxShell *s = d;
    if (s->w.prim_src == src && wl_clip_mime_rank(mime) > 0) wl_clip_write_fd(fd, s->w.prim_buf, s->w.prim_len);
    if (fd >= 0) close(fd);
}
static void wl_prim_cancelled(void *d, struct zwp_primary_selection_source_v1 *src) {
    LinuxShell *s = d;
    if (s->w.prim_src == src) wl_prim_drop_source(s);
    else zwp_primary_selection_source_v1_destroy(src);
}
static const struct zwp_primary_selection_source_v1_listener wl_prim_source_l = { .send = wl_prim_send, .cancelled = wl_prim_cancelled };

static void wl_prim_ensure_device(LinuxShell *s) {
    if (!s->w.prim_mgr || !s->wl_seat || s->w.prim_dev) return;
    s->w.prim_dev = zwp_primary_selection_device_manager_v1_get_device(s->w.prim_mgr, s->wl_seat);
    if (s->w.prim_dev) zwp_primary_selection_device_v1_add_listener(s->w.prim_dev, &wl_prim_device_l, s);
}

static uint64_t wl_primary_write(LinuxShell *s, const uint8_t *text, size_t len) {
    WlClipState *cs = wl_clip_find(s);
    if (!s->w.prim_mgr || !s->w.prim_dev || !cs || !cs->has_serial) return 0u;
    uint8_t *dup = len > 0u ? malloc(len) : NULL;
    if (len > 0u && !dup) return 0u;
    if (dup) memcpy(dup, text, len);
    wl_prim_drop_source(s);
    if (len > 0u) {
        s->w.prim_src = zwp_primary_selection_device_manager_v1_create_source(s->w.prim_mgr);
        if (!s->w.prim_src) { free(dup); return 0u; }
        s->w.prim_buf = dup;
        s->w.prim_len = len;
        zwp_primary_selection_source_v1_add_listener(s->w.prim_src, &wl_prim_source_l, s);
        zwp_primary_selection_source_v1_offer(s->w.prim_src, "text/plain;charset=utf-8");
        zwp_primary_selection_source_v1_offer(s->w.prim_src, "UTF8_STRING");
        zwp_primary_selection_source_v1_offer(s->w.prim_src, "text/plain");
    }
    zwp_primary_selection_device_v1_set_selection(s->w.prim_dev, s->w.prim_src, cs->last_serial);
    return wl_display_flush(s->wl_dpy) < 0 && errno != EAGAIN ? 0u : 1u;
}

// Reads a pipe to its end, malloc'd: NULL when the other side says nothing for a tenth of a second,
// takes over half a second, or sends more than the clipboard holds.
static uint8_t *wl_read_pipe(int fd, size_t *len_out) {
    uint8_t *buf = NULL;
    size_t len = 0u, cap = 0u;
    uint64_t start = mono_ns(), deadline = start + WL_CLIP_TIMEOUT_NS;
    int fl = fcntl(fd, F_GETFL, 0);
    if (fl >= 0) (void)fcntl(fd, F_SETFL, fl | O_NONBLOCK);
    for (;;) {
        if (cap - len < 4096u) {
            size_t next = cap > 0u ? cap * 2u : 8192u;
            uint8_t *more = next > WL_CLIP_MAX ? NULL : realloc(buf, next);
            if (!more) break;
            buf = more;
            cap = next;
        }
        ssize_t n = read(fd, buf + len, cap - len);
        if (n > 0) {
            len += (size_t)n;
            uint64_t next = mono_ns() + WL_CLIP_TIMEOUT_NS, end = start + WL_CLIP_HARD_TIMEOUT_NS;
            deadline = next < end ? next : end;
            continue;
        }
        if (n == 0) { *len_out = len; return buf; }
        if (errno == EINTR) continue;
        uint64_t now = mono_ns();
        if ((errno != EAGAIN && errno != EWOULDBLOCK) || now >= deadline) break;
        struct pollfd p = { .fd = fd, .events = POLLIN };
        (void)poll(&p, 1, (int)((deadline - now) / 1000000uLL) + 1);
    }
    free(buf);
    *len_out = 0u;
    return NULL;
}

static uint64_t wl_primary_read(LinuxShell *s, uint8_t *out, uint64_t cap) {
    if (wl_display_dispatch_pending(s->wl_dpy) < 0 || !wayland_wait(s, 0) || wl_display_dispatch_pending(s->wl_dpy) < 0) {
        shell_die(s);
        return 0u;
    }
    if (s->w.prim_src) return wl_clip_copy_out(s->w.prim_buf, s->w.prim_len, out, cap);
    if (!s->w.prim_offer || s->w.prim_rank == 0) return 0u;
    int fds[2];
    if (pipe(fds) != 0) return 0u;
    for (int i = 0; i < 2; i++) (void)fcntl(fds[i], F_SETFD, FD_CLOEXEC);
    zwp_primary_selection_offer_v1_receive(s->w.prim_offer, s->w.prim_mime, fds[1]);
    close(fds[1]);
    (void)wl_display_flush(s->wl_dpy);
    size_t len = 0u;
    uint8_t *got = wl_read_pipe(fds[0], &len);
    close(fds[0]);
    uint64_t n = wl_clip_copy_out(got, len, out, cap);
    free(got);
    return n;
}

// --- Files dropped on the window -----------------------------------------------------------------

static void wl_dnd_at(LinuxShell *s, wl_fixed_t x, wl_fixed_t y) {
    double us = (double)ui_scale_of(s);
    s->w.dnd_x = wl_fixed_to_double(x) / us;
    s->w.dnd_y = wl_fixed_to_double(y) / us;
}

static void wl_dnd_enter(LinuxShell *s, struct wl_data_offer *offer, uint32_t serial, bool files, wl_fixed_t x, wl_fixed_t y) {
    s->w.dnd = offer;
    s->w.dnd_files = files;
    wl_dnd_at(s, x, y);
    if (!offer) return;
    wl_data_offer_accept(offer, serial, files ? "text/uri-list" : NULL);
    if (wl_data_offer_get_version(offer) >= WL_DATA_OFFER_SET_ACTIONS_SINCE_VERSION) {
        uint32_t copy = files ? WL_DATA_DEVICE_MANAGER_DND_ACTION_COPY : WL_DATA_DEVICE_MANAGER_DND_ACTION_NONE;
        wl_data_offer_set_actions(offer, copy, copy);
    }
}

static void wl_dnd_drop(LinuxShell *s) {
    if (!s->w.dnd || !s->w.dnd_files) return;
    int fds[2];
    if (pipe(fds) != 0) return;
    for (int i = 0; i < 2; i++) (void)fcntl(fds[i], F_SETFD, FD_CLOEXEC);
    wl_data_offer_receive(s->w.dnd, "text/uri-list", fds[1]);
    close(fds[1]);
    (void)wl_display_flush(s->wl_dpy);
    size_t len = 0u;
    uint8_t *list = wl_read_pipe(fds[0], &len);
    close(fds[0]);
    if (list) {
        termy_note_uris(s, list, len, s->w.dnd_x, s->w.dnd_y);
        if (wl_data_offer_get_version(s->w.dnd) >= WL_DATA_OFFER_FINISH_SINCE_VERSION) wl_data_offer_finish(s->w.dnd);
    }
    free(list);
}

// --- Binding and letting go ----------------------------------------------------------------------

static bool wl_termy_global(LinuxShell *s, struct wl_registry *reg, uint32_t name, const char *iface, uint32_t ver) {
#define TERMY_BIND(field, type, version)                                                            \
    if (strcmp(iface, type##_interface.name) == 0 && !(field)) {                                    \
        (field) = wl_registry_bind(reg, name, &type##_interface, ver < (version) ? ver : (version)); \
        return true;                                                                                \
    }
    TERMY_BIND(s->w.shape_mgr, wp_cursor_shape_manager_v1, 1u)
    TERMY_BIND(s->w.activation, xdg_activation_v1, 1u)
    TERMY_BIND(s->w.frac_mgr, wp_fractional_scale_manager_v1, 1u)
    TERMY_BIND(s->w.viewporter, wp_viewporter, 1u)
    TERMY_BIND(s->w.kwin_mgr, org_kde_kwin_blur_manager, 1u)
#if UI_LINUX_HAS_WL_CURSOR
    TERMY_BIND(s->w.shm, wl_shm, 1u)
#endif
    if (strcmp(iface, ext_background_effect_manager_v1_interface.name) == 0 && !s->w.effect_mgr) {
        s->w.effect_mgr = wl_registry_bind(reg, name, &ext_background_effect_manager_v1_interface, 1u);
        if (s->w.effect_mgr) ext_background_effect_manager_v1_add_listener(s->w.effect_mgr, &wl_effect_l, s);
        return true;
    }
    if (strcmp(iface, zwp_primary_selection_device_manager_v1_interface.name) == 0 && !s->w.prim_mgr) {
        s->w.prim_mgr = wl_registry_bind(reg, name, &zwp_primary_selection_device_manager_v1_interface, 1u);
        wl_prim_ensure_device(s);
        return true;
    }
    return false;
#undef TERMY_BIND
}

// For the new surface, before its first commit.
static void wl_termy_open(LinuxShell *s) {
    if (s->w.frac_mgr && s->w.viewporter) {
        s->w.viewport = wp_viewporter_get_viewport(s->w.viewporter, s->wl_surf);
        s->w.frac = wp_fractional_scale_manager_v1_get_fractional_scale(s->w.frac_mgr, s->wl_surf);
        if (s->w.frac) wp_fractional_scale_v1_add_listener(s->w.frac, &wl_frac_l, s);
        wl_surface_set_buffer_scale(s->wl_surf, 1);
        s->wl_buffer_scale = 1;
    }
    if (s->placed && s->place_w > 0u && s->place_h > 0u) {
        s->w_pt = (uint32_t)fmaxf(1.0f, roundf((float)s->place_w / s->scale));
        s->h_pt = (uint32_t)fmaxf(1.0f, roundf((float)s->place_h / s->scale));
    }
    if (s->open_maximized) xdg_toplevel_set_maximized(s->xdg_top);
    if (s->open_full) xdg_toplevel_set_fullscreen(s->xdg_top, NULL);
}

static void wl_termy_close_pointer(LinuxShell *s) {
    if (s->w.shape_dev) wp_cursor_shape_device_v1_destroy(s->w.shape_dev);
    s->w.shape_dev = NULL;
    s->w.ptr_inside = false;
}

static void wl_termy_close(LinuxShell *s) {
    wl_termy_close_pointer(s);
    wl_prim_drop_source(s);
#define TERMY_DROP(field, destroy) if (field) { destroy(field); (field) = NULL; }
    TERMY_DROP(s->w.prim_offer, zwp_primary_selection_offer_v1_destroy)
    TERMY_DROP(s->w.prim_dev, zwp_primary_selection_device_v1_destroy)
    TERMY_DROP(s->w.prim_mgr, zwp_primary_selection_device_manager_v1_destroy)
    TERMY_DROP(s->w.effect, ext_background_effect_surface_v1_destroy)
    TERMY_DROP(s->w.effect_mgr, ext_background_effect_manager_v1_destroy)
    TERMY_DROP(s->w.kwin_blur, org_kde_kwin_blur_release)
    TERMY_DROP(s->w.kwin_mgr, org_kde_kwin_blur_manager_destroy)
    TERMY_DROP(s->w.frac, wp_fractional_scale_v1_destroy)
    TERMY_DROP(s->w.viewport, wp_viewport_destroy)
    TERMY_DROP(s->w.frac_mgr, wp_fractional_scale_manager_v1_destroy)
    TERMY_DROP(s->w.viewporter, wp_viewporter_destroy)
    TERMY_DROP(s->w.activation, xdg_activation_v1_destroy)
    TERMY_DROP(s->w.shape_mgr, wp_cursor_shape_manager_v1_destroy)
#if UI_LINUX_HAS_WL_CURSOR
    TERMY_DROP(s->w.cursor_surf, wl_surface_destroy)
    TERMY_DROP(s->w.theme, wl_cursor_theme_destroy)
    TERMY_DROP(s->w.shm, wl_shm_destroy)
#endif
#undef TERMY_DROP
    s->w.frac_120 = 0u;
}
