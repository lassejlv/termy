// Termy: the window calls of window/termy.blood on Linux, sent to X11 or Wayland.
// Included by shell_linux.c after both.

#define TERMY_DISPATCH(host, x11, wayland)                                                       \
    BORROW_SHELL(s, host);                                                                       \
    if (!s || s->dead) return 0u;                                                                \
    if (s->kind == UI_SURFACE_XCB) return x11;                                                   \
    if (s->kind == UI_SURFACE_WAYLAND) {                                                         \
        uint64_t done = wayland;                                                                 \
        if (wl_display_flush(s->wl_dpy) < 0 && errno != EAGAIN) shell_die(s);                    \
        return done;                                                                             \
    }                                                                                            \
    return 0u

uint64_t blood_ui_set_cursor(uint64_t host, uint32_t kind) {
    if (kind > UI_CURSOR_LAST) return 0u;
    BORROW_SHELL(s, host);
    if (!s || s->dead) return 0u;
    s->cursor = kind;
    if (s->kind == UI_SURFACE_XCB) return x11_apply_cursor(s);
    if (s->kind == UI_SURFACE_WAYLAND) {
        uint64_t done = wl_apply_cursor(s);
        if (wl_display_flush(s->wl_dpy) < 0 && errno != EAGAIN) shell_die(s);
        return done;
    }
    return 1u;
}

uint64_t blood_ui_primary_read(uint64_t host, uint8_t *out, uint64_t cap) {
    TERMY_DISPATCH(host, x11_primary_read(s, out, cap), wl_primary_read(s, out, cap));
}

uint64_t blood_ui_primary_write(uint64_t host, const uint8_t *text, uint64_t len) {
    if ((len > 0u && !text) || len > (uint64_t)X11_CLIP_MAX) return 0u;
    TERMY_DISPATCH(host, x11_primary_write(s, text, (size_t)len), wl_primary_write(s, text, (size_t)len));
}

uint64_t blood_ui_start_drag(uint64_t host) {
    BORROW_SHELL(s, host);
    if (!s || s->dead) return 0u;
    uint64_t done = s->kind == UI_SURFACE_XCB ? x11_start_drag(s) : (s->kind == UI_SURFACE_WAYLAND ? wl_start_drag(s) : 0u);
    if (s->kind == UI_SURFACE_WAYLAND) (void)wl_display_flush(s->wl_dpy);
    // The window system has the pointer now and keeps the release, so the press ends here, away
    // from everything it could click.
    if (done != 0u) push_point(s, EV_UP, 0u, -4096.0, -4096.0);
    return done;
}

// As start_drag, for the edges of a window that draws its own frame.
uint64_t blood_ui_start_resize(uint64_t host, uint64_t edge) {
    BORROW_SHELL(s, host);
    if (!s || s->dead || s->kind != UI_SURFACE_WAYLAND || edge == 0u || edge > 10u) return 0u;
    uint64_t done = wl_start_resize(s, (uint32_t)edge);
    (void)wl_display_flush(s->wl_dpy);
    if (done != 0u) push_point(s, EV_UP, 0u, -4096.0, -4096.0);
    return done;
}

uint64_t blood_ui_window_menu(uint64_t host) {
    TERMY_DISPATCH(host, 0u, wl_window_menu(s));
}

uint64_t blood_ui_titlebar_double_click(uint64_t host) {
    TERMY_DISPATCH(host, x11_toggle_maximized(s), wl_toggle_maximized(s));
}

uint64_t blood_ui_minimize(uint64_t host) {
    TERMY_DISPATCH(host, x11_minimize(s), wl_minimize(s));
}

uint64_t blood_ui_raise(uint64_t host) {
    TERMY_DISPATCH(host, x11_raise(s), wl_activate(s, true));
}

static uint64_t activate_with(uint64_t host, const char *token) {
    TERMY_DISPATCH(host, x11_activate(s, token), wl_activate_with(s, token));
}

uint64_t blood_ui_activate(uint64_t host, const uint8_t *bytes, uint64_t len) {
    if (!bytes || len == 0u || len >= 4096u || memchr(bytes, 0, (size_t)len)) return 0u;
    char *token = strndup((const char *)bytes, (size_t)len);
    if (!token) return 0u;
    uint64_t done = activate_with(host, token);
    free(token);
    return done;
}

uint64_t blood_ui_request_attention(uint64_t host, uint64_t on) {
    TERMY_DISPATCH(host, x11_request_attention(s, on != 0u), on != 0u ? wl_activate(s, false) : 1u);
}

// The frame the app draws, as window_state says it: bit 3 that there is one; three buttons of 2 bits
// from bit 4 (1 minimize, 2 maximize, 3 close), from the titlebar's middle outward, without those
// the compositor refuses; bit 10 that they sit at the left; bits 11..14 the top, right, bottom and
// left sides that resize it. In full screen it has neither.
static uint64_t own_frame_bits(const LinuxShell *s) {
    uint64_t bits = 8u;
    if (s->fullscreen) return bits;
    ButtonLayout layout = prefs_buttons();
    uint32_t n = 0u;
    for (uint32_t i = 0u; i < 3u; i++) {
        uint8_t b = layout.buttons[i];
        if (b == 0u || (b == 1u && s->w.no_minimize) || (b == 2u && s->w.no_maximize)) continue;
        bits |= (uint64_t)b << (4u + 2u * n++);
    }
    if (layout.leading) bits |= 1u << 10;
    if (!s->maximized) bits |= (uint64_t)(~s->w.tiled & 15u) << 11;
    return bits;
}

uint64_t blood_ui_window_state(uint64_t host, float *out, uint64_t cap) {
    BORROW_SHELL(s, host);
    if (!s || !out || cap < 4u) return 0u;
    // The window manager draws the frame: its buttons take nothing from the content.
    out[0] = 0.0f;
    out[1] = 0.0f;
    out[2] = 0.0f;
    out[3] = s->scale;
    return 1u | (s->fullscreen ? 2u : 0u) | (s->maximized ? 4u : 0u) | (s->kind == UI_SURFACE_WAYLAND && s->w.own_frame ? own_frame_bits(s) : 0u);
}

uint64_t blood_ui_placement(uint64_t host, int64_t *out, uint64_t cap) {
    if (!out || cap < 20u) return 0u;
    // Wayland tells no window where it is.
    TERMY_DISPATCH(host, x11_placement(s, out), 0u);
}

// The app is about to open a window: what that waits for starts now, on threads of its own.
void blood_ui_warm(void) {
    ui_text_warm(NULL, 0u);
    prefs_begin();
}

// A family list the app will ask for.
void blood_ui_warm_font(const uint8_t *spec, uint64_t len) {
    if (spec && len > 0u) ui_text_warm(spec, len);
}

// The displays, before there is a window too: on Wayland over a connection of its own, for the answer
// only, on X11 over the one the next window takes.
uint64_t blood_ui_displays(int64_t *out, uint64_t cap, uint8_t *names, uint64_t names_cap) {
    if (!out) return 0u;
    const char *wl = getenv("WAYLAND_DISPLAY"), *x = getenv("DISPLAY");
    uint64_t n = 0u, used = 0u;
    LinuxShell *s = calloc(1, sizeof(*s));
    if (!s) return 0u;
    if (wl && wl[0] && (s->wl_dpy = wl_display_connect(NULL)) != NULL) {
        s->wl_reg = wl_display_get_registry(s->wl_dpy);
        if (s->wl_reg) {
            s->no_key = true;
            s->ignores_mouse = true;
            wl_registry_add_listener(s->wl_reg, &reg_l, s);
            (void)wl_display_roundtrip(s->wl_dpy);
            (void)wl_display_roundtrip(s->wl_dpy);
        }
        for (uint32_t i = 0u; i < s->out_n && (n + 1u) * 6u <= cap; i++) {
            if (s->out_w_px[i] <= 0) continue;
            int64_t *d = out + 6u * n++;
            put_rect(d, s->out_x[i], s->out_y[i], s->out_w_px[i], s->out_h_px[i]);
            d[4] = (int64_t)(s->out_scale[i] > 0 ? s->out_scale[i] : 1) * 1000000;
            d[5] = 0;
        }
        teardown_wayland(s);
    } else if (x && x[0]) {
        int screen = 0;
        s->xcb = x11_connect(&screen);
        if (s->xcb && !xcb_connection_has_error(s->xcb)) {
            xcb_screen_iterator_t it = xcb_setup_roots_iterator(xcb_get_setup(s->xcb));
            for (int i = 0; i < screen && it.rem; i++) xcb_screen_next(&it);
            X11Display all[16];
            s->xroot = it.data->root;
            x11_termy_atoms(s);
            uint32_t found = x11_displays(s->xcb, s->xroot, all, 16u);
            for (uint32_t i = 0u; i < found && (n + 1u) * 6u <= cap; i++) {
                int64_t *d = out + 6u * n++;
                size_t len = strlen(all[i].name);
                if (!names || used + len > names_cap) len = 0u;
                if (len > 0u) memcpy(names + used, all[i].name, len);
                used += len;
                put_rect(d, all[i].x, all[i].y, all[i].w, all[i].h);
                d[4] = llround((double)display_scale(s, &all[i]) * 1.0e6);
                d[5] = (int64_t)(len * 2u) + (all[i].primary ? 1 : 0);
            }
        }
        if (s->xcb) x11_keep(s->xcb, screen);
    }
    free(s);
    return n;
}

// What the renderer leaves out shows what is behind the window: when the app asks for it, and under
// a blur the compositor granted. An X11 window can only when it opened that way (x11_pick_visual),
// as in winit.
static uint64_t apply_transparent(LinuxShell *s) {
    bool can = s->gpu && ui_gpu_can_be_transparent(s->gpu) && (s->kind != UI_SURFACE_XCB || s->x.depth == 32u);
    if (s->gpu) ui_gpu_set_transparent(s->gpu, can && (s->transparent || s->w.blur));
    ui_linux_request_repaint(s);
    return can ? 1u : 0u;
}

uint64_t blood_ui_set_transparent(uint64_t host, uint64_t on) {
    BORROW_SHELL(s, host);
    if (!s || s->dead) return 0u;
    s->transparent = on != 0u;
    return apply_transparent(s);
}

uint64_t blood_ui_set_backdrop(uint64_t host, uint64_t kind) {
    BORROW_SHELL(s, host);
    if (!s || s->dead || s->kind != UI_SURFACE_WAYLAND) return 0u;
    uint64_t granted = wl_set_blur(s, kind != 0u);
    (void)apply_transparent(s);
    if (wl_display_flush(s->wl_dpy) < 0 && errno != EAGAIN) shell_die(s);
    return granted;
}

// What only the Mac has.
uint64_t blood_ui_set_represented_file(uint64_t host, const uint8_t *path, uint64_t len) { (void)host; (void)path; (void)len; return 0u; }
uint64_t blood_ui_set_option_as_alt(uint64_t host, uint64_t mode) { (void)host; (void)mode; return 0u; }
uint64_t blood_ui_window_tab(uint64_t host, uint64_t op, int64_t arg) { (void)host; (void)op; (void)arg; return 0u; }
uint64_t blood_ui_tabs_in_titlebar(uint64_t host, uint64_t rgba) { (void)host; (void)rgba; return 0u; }
uint64_t blood_ui_set_menu(const uint8_t *items, uint64_t len) { (void)items; (void)len; return 0u; }
uint64_t blood_ui_popup_menu(uint64_t host, float x, float y, const uint8_t *items, uint64_t len) { (void)host; (void)x; (void)y; (void)items; (void)len; return 0u; }
uint64_t blood_ui_alert(uint64_t host, const uint8_t *strings, uint64_t len) { (void)host; (void)strings; (void)len; return 0u; }

// Sleeps until a window has something to say, or 'wait_ms' passed: one wait for all of them, so
// several idle windows cost as little as one. On the thread that polls them.
void blood_ui_wait(uint64_t wait_ms) {
    if (wait_ms == 0uLL || tl_linux_in_live_cb) return;
    struct pollfd fds[UI_MAX_WINDOWS * 2u];
    uint64_t hosts[UI_MAX_WINDOWS];
    nfds_t n = 0u;
    int timeout = wait_ms > 60000uLL ? 60000 : (int)wait_ms;
    pthread_mutex_lock(&g_linux_slot_mu);
    memcpy(hosts, g_linux_slot_handle, sizeof(hosts));
    pthread_mutex_unlock(&g_linux_slot_mu);
    for (uint32_t i = 0u; i < UI_MAX_WINDOWS; i++) {
        BORROW_SHELL(s, hosts[i]);
        if (!s) continue;
        if (!s->dead && s->kind == UI_SURFACE_XCB) {
            pump_x11(s); // events a reply brought along are in memory, where poll does not see them
            fds[n++] = (struct pollfd){ .fd = xcb_get_file_descriptor(s->xcb), .events = POLLIN };
        } else if (!s->dead && s->kind == UI_SURFACE_WAYLAND) {
            wayland_dispatch_pending(s);
            fds[n++] = (struct pollfd){ .fd = wl_display_get_fd(s->wl_dpy), .events = POLLIN };
        }
        if (s->wake_fds[0] >= 0) fds[n++] = (struct pollfd){ .fd = s->wake_fds[0], .events = POLLIN };
        uint64_t now = mono_ns();
        if (s->rep_active && ms_until(s->rep_next_ns, now) < timeout) timeout = ms_until(s->rep_next_ns, now);
        if (s->animating && ms_until(s->next_tick_ns, now) < timeout) timeout = ms_until(s->next_tick_ns, now);
        pthread_mutex_lock(&s->mu);
        if (s->head != s->tail || s->quit_pending || s->repaint_pending) timeout = 0;
        pthread_mutex_unlock(&s->mu);
    }
    (void)poll(fds, n, timeout);
}
