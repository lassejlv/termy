// Termy: what a terminal asks of an X11 window beyond x11_linux.c: the display's scale, pointer
// shapes, moving and raising the window, its states and place, a see-through visual, and files
// dropped on it (XDND 5). Behaves as winit, which Rune's X11 window is.
// Included by x11_linux.c ahead of open_x11, for the selection states above it.

static void x11_termy_atoms(LinuxShell *s) {
    s->x.max_h = intern(s->xcb, "_NET_WM_STATE_MAXIMIZED_HORZ");
    s->x.max_v = intern(s->xcb, "_NET_WM_STATE_MAXIMIZED_VERT");
    s->x.hidden = intern(s->xcb, "_NET_WM_STATE_HIDDEN");
    s->x.moveresize = intern(s->xcb, "_NET_WM_MOVERESIZE");
    s->x.active = intern(s->xcb, "_NET_ACTIVE_WINDOW");
    s->x.change_state = intern(s->xcb, "WM_CHANGE_STATE");
    s->x.frame_extents = intern(s->xcb, "_NET_FRAME_EXTENTS");
    s->x.user_time = intern(s->xcb, "_NET_WM_USER_TIME");
    s->x.startup_begin = intern(s->xcb, "_NET_STARTUP_INFO_BEGIN");
    s->x.startup_more = intern(s->xcb, "_NET_STARTUP_INFO");
    s->x.dnd_enter = intern(s->xcb, "XdndEnter");
    s->x.dnd_position = intern(s->xcb, "XdndPosition");
    s->x.dnd_status = intern(s->xcb, "XdndStatus");
    s->x.dnd_leave = intern(s->xcb, "XdndLeave");
    s->x.dnd_drop = intern(s->xcb, "XdndDrop");
    s->x.dnd_finished = intern(s->xcb, "XdndFinished");
    s->x.dnd_types = intern(s->xcb, "XdndTypeList");
    s->x.dnd_copy = intern(s->xcb, "XdndActionCopy");
    s->x.uri_list = intern(s->xcb, "text/uri-list");
    s->x.xsettings = intern(s->xcb, "_XSETTINGS_S0");
    s->x.xsettings_prop = intern(s->xcb, "_XSETTINGS_SETTINGS");
}

// A message to 'to', the root for the window manager.
static void x11_message(LinuxShell *s, xcb_window_t to, xcb_window_t about, xcb_atom_t type, const uint32_t data[5]) {
    xcb_client_message_event_t cm = { .response_type = XCB_CLIENT_MESSAGE, .format = 32, .window = about, .type = type };
    memcpy(cm.data.data32, data, sizeof(cm.data.data32));
    uint32_t mask = to == s->xroot ? (XCB_EVENT_MASK_SUBSTRUCTURE_REDIRECT | XCB_EVENT_MASK_SUBSTRUCTURE_NOTIFY) : XCB_EVENT_MASK_NO_EVENT;
    xcb_send_event(s->xcb, 0, to, mask, (const char *)&cm);
    xcb_flush(s->xcb);
}

// --- The display's scale -----------------------------------------------------------------------

// "Xft/DPI" in the XSETTINGS block, in 1024ths; 0 when it is not there.
static double xsettings_dpi(const uint8_t *d, size_t len) {
    if (len < 12u) return 0.0;
    bool big = d[0] == 1u; // MSBFirst
#define U16(p) (big ? ((uint32_t)(p)[0] << 8 | (p)[1]) : ((uint32_t)(p)[1] << 8 | (p)[0]))
#define U32(p) (big ? (U16(p) << 16 | U16((p) + 2)) : (U16((p) + 2) << 16 | U16(p)))
    uint32_t n = U32(d + 8);
    size_t at = 12u;
    for (uint32_t i = 0u; i < n; i++) {
        if (len - at < 4u) return 0.0;
        uint8_t type = d[at];
        size_t name_len = U16(d + at + 2);
        size_t name_at = at + 4u;
        at = name_at + ((name_len + 3u) & ~(size_t)3u) + 4u;
        if (at > len) return 0.0;
        bool dpi = name_len == 7u && memcmp(d + name_at, "Xft/DPI", 7u) == 0;
        if (type == 0u) {
            if (len - at < 4u) return 0.0;
            if (dpi) return (double)(int32_t)U32(d + at) / 1024.0;
            at += 4u;
        } else if (type == 1u) {
            if (len - at < 4u) return 0.0;
            at += 4u + (((size_t)U32(d + at) + 3u) & ~(size_t)3u);
        } else if (type == 2u) {
            at += 8u;
        } else {
            return 0.0;
        }
        if (at > len) return 0.0;
    }
#undef U16
#undef U32
    return 0.0;
}

// The value of "Xft.dpi:" in the resource database the session put on the root window.
static double xresources_dpi(const char *text, size_t len) {
    const char *end = text + len;
    for (const char *line = text; line < end;) {
        const char *stop = memchr(line, '\n', (size_t)(end - line));
        size_t n = (size_t)((stop ? stop : end) - line);
        if (n > 8u && memcmp(line, "Xft.dpi:", 8u) == 0) {
            char num[32];
            size_t m = n - 8u < sizeof(num) - 1u ? n - 8u : sizeof(num) - 1u;
            memcpy(num, line + 8, m);
            num[m] = '\0';
            return strtod(num, NULL);
        }
        if (!stop) break;
        line = stop + 1;
    }
    return 0.0;
}

static double x11_font_dpi(LinuxShell *s) {
    double dpi = 0.0;
    xcb_get_selection_owner_reply_t *own = xcb_get_selection_owner_reply(s->xcb, xcb_get_selection_owner(s->xcb, s->x.xsettings), NULL);
    xcb_window_t win = own ? own->owner : XCB_WINDOW_NONE;
    free(own);
    if (win != XCB_WINDOW_NONE) {
        if (s->x.xsettings_win != win) {
            uint32_t mask = XCB_EVENT_MASK_PROPERTY_CHANGE;
            xcb_change_window_attributes(s->xcb, win, XCB_CW_EVENT_MASK, &mask);
            s->x.xsettings_win = win;
        }
        xcb_get_property_reply_t *r = xcb_get_property_reply(s->xcb, xcb_get_property(s->xcb, 0, win, s->x.xsettings_prop, s->x.xsettings_prop, 0u, 65536u), NULL);
        if (r) dpi = xsettings_dpi(xcb_get_property_value(r), (size_t)xcb_get_property_value_length(r));
        free(r);
    }
    if (dpi > 0.0) return dpi;
    xcb_get_property_reply_t *r = xcb_get_property_reply(s->xcb, xcb_get_property(s->xcb, 0, s->xroot, XCB_ATOM_RESOURCE_MANAGER, XCB_ATOM_STRING, 0u, 65536u), NULL);
    if (r) dpi = xresources_dpi(xcb_get_property_value(r), (size_t)xcb_get_property_value_length(r));
    free(r);
    return dpi;
}

typedef struct {
    int32_t  x, y, w, h;
    uint32_t mm_w, mm_h;
    bool     primary;
    char     name[64];
} X11Display;

static uint32_t x11_displays(xcb_connection_t *c, xcb_window_t root, X11Display *out, uint32_t cap) {
    uint32_t n = 0u;
#if UI_LINUX_HAS_XRANDR
    xcb_randr_get_screen_resources_current_reply_t *sr = xcb_randr_get_screen_resources_current_reply(c, xcb_randr_get_screen_resources_current(c, root), NULL);
    if (!sr) return 0u;
    xcb_randr_get_output_primary_reply_t *pr = xcb_randr_get_output_primary_reply(c, xcb_randr_get_output_primary(c, root), NULL);
    xcb_randr_output_t primary = pr ? pr->output : 0u;
    free(pr);
    xcb_randr_crtc_t *crtcs = xcb_randr_get_screen_resources_current_crtcs(sr);
    int nc = xcb_randr_get_screen_resources_current_crtcs_length(sr);
    for (int i = 0; i < nc && n < cap; i++) {
        xcb_randr_get_crtc_info_reply_t *ci = xcb_randr_get_crtc_info_reply(c, xcb_randr_get_crtc_info(c, crtcs[i], sr->config_timestamp), NULL);
        if (!ci) continue;
        if (ci->width > 0u && ci->height > 0u && xcb_randr_get_crtc_info_outputs_length(ci) > 0) {
            xcb_randr_output_t *outs = xcb_randr_get_crtc_info_outputs(ci);
            X11Display *d = &out[n++];
            *d = (X11Display){ .x = ci->x, .y = ci->y, .w = ci->width, .h = ci->height };
            for (int j = 0; j < xcb_randr_get_crtc_info_outputs_length(ci); j++) d->primary |= primary != 0u && outs[j] == primary;
            xcb_randr_get_output_info_reply_t *oi = xcb_randr_get_output_info_reply(c, xcb_randr_get_output_info(c, outs[0], sr->config_timestamp), NULL);
            if (oi) {
                d->mm_w = oi->mm_width;
                d->mm_h = oi->mm_height;
                int len = xcb_randr_get_output_info_name_length(oi);
                snprintf(d->name, sizeof(d->name), "%.*s", len, (const char *)xcb_randr_get_output_info_name(oi));
            }
            free(oi);
        }
        free(ci);
    }
    free(sr);
#else
    (void)c; (void)root; (void)out; (void)cap;
#endif
    return n;
}

// The scale a display's size in millimetres suggests, in twelfths, never under 1.
static double randr_scale(const X11Display *d) {
    if (d->mm_w == 0u || d->mm_h == 0u) return 1.0;
    double ppmm = sqrt(((double)d->w * (double)d->h) / ((double)d->mm_w * (double)d->mm_h));
    double k = fmax(round(ppmm * (12.0 * 25.4 / 96.0)) / 12.0, 1.0);
    return k <= 20.0 ? k : 1.0;
}

static float display_scale(LinuxShell *s, const X11Display *d) {
    const char *env = getenv("WINIT_X11_SCALE_FACTOR");
    bool randr = env && strcasecmp(env, "randr") == 0;
    if (env && env[0] && !randr) {
        double k = strtod(env, NULL);
        s->x.one_scale = isfinite(k) && k > 0.0;
        if (s->x.one_scale) return (float)k;
    }
    double dpi = randr ? 0.0 : x11_font_dpi(s);
    s->x.one_scale = dpi > 0.0;
    double k = dpi > 0.0 ? dpi / 96.0 : (d ? randr_scale(d) : 1.0);
    return k >= 0.25 && k <= 20.0 ? (float)k : 1.0f;
}

// The display with the most of the window on it, or the primary before there is a window.
static const X11Display *x11_display_of(const X11Display *all, uint32_t n, bool has, int32_t x, int32_t y, int32_t w, int32_t h) {
    const X11Display *best = NULL;
    int64_t most = 0;
    for (uint32_t i = 0u; i < n; i++) {
        const X11Display *d = &all[i];
        int64_t across = (int64_t)(x + w < d->x + d->w ? x + w : d->x + d->w) - (x > d->x ? x : d->x);
        int64_t down = (int64_t)(y + h < d->y + d->h ? y + h : d->y + d->h) - (y > d->y ? y : d->y);
        if (has && across > 0 && down > 0 && across * down > most) { most = across * down; best = d; }
    }
    for (uint32_t i = 0u; !best && i < n; i++) if (all[i].primary) best = &all[i];
    return best ? best : (n > 0u ? &all[0] : NULL);
}

static float x11_scale(LinuxShell *s) {
    X11Display all[16];
    uint32_t n = x11_displays(s->xcb, s->xroot, all, 16u);
    int32_t x = s->place_x, y = s->place_y, w = (int32_t)s->place_w, h = (int32_t)s->place_h;
    bool has = s->placed;
    if (s->xwin) {
        xcb_get_geometry_reply_t *g = xcb_get_geometry_reply(s->xcb, xcb_get_geometry(s->xcb, s->xwin), NULL);
        xcb_translate_coordinates_reply_t *t = xcb_translate_coordinates_reply(s->xcb, xcb_translate_coordinates(s->xcb, s->xwin, s->xroot, 0, 0), NULL);
        has = g && t;
        if (has) { x = t->dst_x; y = t->dst_y; w = g->width; h = g->height; }
        free(g);
        free(t);
    }
    return display_scale(s, x11_display_of(all, n, has, x, y, w, h));
}

// The display settings changed, or the window is on another display: the window keeps its size in
// points, as winit does.
static void x11_rescale(LinuxShell *s) {
    float next = x11_scale(s);
    if (fabsf(next - s->scale) < 0.001f) return;
    s->scale = next;
    configure_x11_window_size(s);
    sync_x11_min_size(s);
    resize_gpu_for_shell(s);
    ui_linux_push(s, (HostEvent){ .kind = EV_RESIZE, .a = (int32_t)(s->w_pt * 16u), .b = (int32_t)(s->h_pt * 16u), .t_ns = mono_ns() });
}

// --- Opening -----------------------------------------------------------------------------------

// The screen's own visual, or one with 8 bits of alpha for a window that is see-through.
static void x11_pick_visual(LinuxShell *s, const xcb_screen_t *scr) {
    s->x.visual = scr->root_visual;
    s->x.depth = scr->root_depth;
    for (xcb_depth_iterator_t d = xcb_screen_allowed_depths_iterator(scr); s->transparent && d.rem; xcb_depth_next(&d)) {
        if (d.data->depth != 32u) continue;
        for (xcb_visualtype_iterator_t v = xcb_depth_visuals_iterator(d.data); v.rem; xcb_visualtype_next(&v)) {
            if (v.data->_class != XCB_VISUAL_CLASS_TRUE_COLOR || v.data->red_mask != 0xFF0000u) continue;
            s->x.visual = v.data->visual_id;
            s->x.depth = 32u;
            break;
        }
    }
    s->x.cmap = xcb_generate_id(s->xcb);
    xcb_create_colormap(s->xcb, XCB_COLORMAP_ALLOC_NONE, s->x.cmap, scr->root, s->x.visual);
}

static uint64_t x11_apply_cursor(LinuxShell *s);

// Before the window is mapped: it takes drops, and opens in the state and with the focus asked for.
static void x11_termy_open(LinuxShell *s) {
    uint32_t version = 5u, zero = 0u;
    xcb_change_property(s->xcb, XCB_PROP_MODE_REPLACE, s->xwin, intern(s->xcb, "XdndAware"), XCB_ATOM_ATOM, 32, 1, &version);
    if (s->inactive) xcb_change_property(s->xcb, XCB_PROP_MODE_REPLACE, s->xwin, s->x.user_time, XCB_ATOM_CARDINAL, 32, 1, &zero);
    if (!s->is_panel) {
        xcb_atom_t states[3];
        uint32_t n = 0u;
        if (s->open_maximized) { states[n++] = s->x.max_h; states[n++] = s->x.max_v; }
        if (s->open_full) states[n++] = s->net_full;
        if (n > 0u) xcb_change_property(s->xcb, XCB_PROP_MODE_REPLACE, s->xwin, s->net_state, XCB_ATOM_ATOM, 32, n, states);
    }
    if (s->placed) sync_x11_min_size(s);
    (void)x11_apply_cursor(s);
}

static void x11_termy_close(LinuxShell *s) {
    if (!s->xcb) return;
    for (uint32_t i = 0u; i <= UI_CURSOR_LAST; i++) {
        if (s->x.cursors[i]) xcb_free_cursor(s->xcb, s->x.cursors[i]);
        s->x.cursors[i] = XCB_CURSOR_NONE;
    }
#if UI_LINUX_HAS_XCB_CURSOR
    if (s->x.cursor_ctx) xcb_cursor_context_free(s->x.cursor_ctx);
    s->x.cursor_ctx = NULL;
#endif
}

// --- Pointer shapes ----------------------------------------------------------------------------

static uint64_t x11_apply_cursor(LinuxShell *s) {
    xcb_cursor_t *slot = &s->x.cursors[s->cursor];
    if (*slot == XCB_CURSOR_NONE && s->cursor == UI_CURSOR_HIDDEN) {
        xcb_pixmap_t bits = xcb_generate_id(s->xcb);
        xcb_gcontext_t gc = xcb_generate_id(s->xcb);
        uint32_t black = 0u;
        xcb_create_pixmap(s->xcb, 1, bits, s->xroot, 1, 1);
        xcb_create_gc(s->xcb, gc, bits, XCB_GC_FOREGROUND, &black);
        xcb_poly_fill_rectangle(s->xcb, bits, gc, 1, &(xcb_rectangle_t){ 0, 0, 1, 1 });
        *slot = xcb_generate_id(s->xcb);
        xcb_create_cursor(s->xcb, *slot, bits, bits, 0, 0, 0, 0, 0, 0, 0, 0);
        xcb_free_gc(s->xcb, gc);
        xcb_free_pixmap(s->xcb, bits);
    }
#if UI_LINUX_HAS_XCB_CURSOR
    if (*slot == XCB_CURSOR_NONE) {
        if (!s->x.cursor_ctx) {
            xcb_screen_iterator_t it = xcb_setup_roots_iterator(xcb_get_setup(s->xcb));
            while (it.rem && it.data->root != s->xroot) xcb_screen_next(&it);
            if (!it.rem || xcb_cursor_context_new(s->xcb, it.data, &s->x.cursor_ctx) < 0) return 0u;
        }
        for (const char *const *name = termy_cursor_names(s->cursor); *name && *slot == XCB_CURSOR_NONE; name++) {
            *slot = xcb_cursor_load_cursor(s->x.cursor_ctx, *name);
        }
    }
#endif
    // A shape the theme lacks is the default pointer.
    uint32_t use = *slot != XCB_CURSOR_NONE ? *slot : s->x.cursors[UI_CURSOR_DEFAULT];
    xcb_change_window_attributes(s->xcb, s->xwin, XCB_CW_CURSOR, &use);
    xcb_flush(s->xcb);
    return 1u;
}

// --- Moving, raising and states ----------------------------------------------------------------

static uint64_t x11_start_drag(LinuxShell *s) {
    xcb_query_pointer_reply_t *p = xcb_query_pointer_reply(s->xcb, xcb_query_pointer(s->xcb, s->xroot), NULL);
    if (!p) return 0u;
    xcb_ungrab_pointer(s->xcb, XCB_CURRENT_TIME);
    x11_message(s, s->xroot, s->xwin, s->x.moveresize, (uint32_t[5]){ (uint32_t)p->root_x, (uint32_t)p->root_y, 8u, XCB_BUTTON_INDEX_1, 1u });
    free(p);
    return 1u;
}

static uint64_t x11_toggle_maximized(LinuxShell *s) {
    x11_message(s, s->xroot, s->xwin, s->net_state, (uint32_t[5]){ 2u, s->x.max_h, s->x.max_v, 1u, 0u });
    return 1u;
}

static uint64_t x11_minimize(LinuxShell *s) {
    x11_message(s, s->xroot, s->xwin, s->x.change_state, (uint32_t[5]){ 3u, 0u, 0u, 0u, 0u });
    return 1u;
}

static uint64_t x11_raise(LinuxShell *s) {
    x11_message(s, s->xroot, s->xwin, s->x.active, (uint32_t[5]){ 1u, XCB_CURRENT_TIME, 0u, 0u, 0u });
    return 1u;
}

// When the launch 'token' names was asked for, in the X server's time: the digits after its last
// _TIME; 0 when it does not say.
static uint32_t startup_time(const char *token) {
    const char *at = NULL;
    for (const char *p = strstr(token, "_TIME"); p; p = strstr(p + 1, "_TIME")) at = p + 5;
    uint64_t t = 0u;
    for (; at && *at; at++) {
        if (*at < '0' || *at > '9' || (t = t * 10u + (uint64_t)(*at - '0')) > UINT32_MAX) return 0u;
    }
    return (uint32_t)t;
}

// As Rune's platform/x11/activation.rs: forward as of the time of the launch, then the startup
// notification protocol's "remove: ID=", which ends the launcher's busy pointer, 20 bytes a message.
static uint64_t x11_activate(LinuxShell *s, const char *token) {
    x11_message(s, s->xroot, s->xwin, s->x.active, (uint32_t[5]){ 1u, startup_time(token), 0u, 0u, 0u });
    static const char head[] = "remove: ID=";
    size_t n = sizeof(head) - 1u;
    char *text = calloc(1, n + 2u * strlen(token) + 23u);
    if (!text) return 1u;
    memcpy(text, head, n);
    bool quoted = strpbrk(token, " \t\n\v\f\r\"\\") != NULL;
    if (quoted) text[n++] = '"';
    for (const char *p = token; *p; p++) {
        if (*p == '"' || *p == '\\') text[n++] = '\\';
        text[n++] = *p;
    }
    if (quoted) text[n++] = '"';
    n++; // the zero that ends it
    // Messages of one sender belong together, so this one has a window of its own, never shown.
    xcb_window_t from = xcb_generate_id(s->xcb);
    uint32_t yes = 1u;
    xcb_create_window(s->xcb, XCB_COPY_FROM_PARENT, from, s->xroot, -100, -100, 1, 1, 0, XCB_WINDOW_CLASS_INPUT_OUTPUT, XCB_COPY_FROM_PARENT, XCB_CW_OVERRIDE_REDIRECT, &yes);
    xcb_client_message_event_t cm = { .response_type = XCB_CLIENT_MESSAGE, .format = 8, .window = from, .type = s->x.startup_begin };
    for (size_t i = 0u; i < n; i += 20u) {
        memcpy(cm.data.data8, text + i, 20u);
        xcb_send_event(s->xcb, 0, s->xroot, XCB_EVENT_MASK_PROPERTY_CHANGE, (const char *)&cm);
        cm.type = s->x.startup_more;
    }
    xcb_destroy_window(s->xcb, from);
    xcb_flush(s->xcb);
    free(text);
    return 1u;
}

// The urgency hint, which window managers show in the taskbar.
static uint64_t x11_request_attention(LinuxShell *s, bool on) {
    uint32_t hints[9] = { 0u };
    xcb_get_property_reply_t *r = xcb_get_property_reply(s->xcb, xcb_get_property(s->xcb, 0, s->xwin, XCB_ATOM_WM_HINTS, XCB_ATOM_WM_HINTS, 0u, 9u), NULL);
    if (r && r->format == 32u) memcpy(hints, xcb_get_property_value(r), (size_t)xcb_get_property_value_length(r));
    free(r);
    if (on) hints[0] |= 256u;
    else hints[0] &= ~256u;
    xcb_change_property(s->xcb, XCB_PROP_MODE_REPLACE, s->xwin, XCB_ATOM_WM_HINTS, XCB_ATOM_WM_HINTS, 32, 9, hints);
    xcb_flush(s->xcb);
    return 1u;
}

static void x11_read_state(LinuxShell *s) {
    xcb_get_property_reply_t *r = xcb_get_property_reply(s->xcb, xcb_get_property(s->xcb, 0, s->xwin, s->net_state, XCB_ATOM_ATOM, 0u, 64u), NULL);
    if (!r) return;
    const xcb_atom_t *atoms = xcb_get_property_value(r);
    int n = r->format == 32u ? xcb_get_property_value_length(r) / 4 : 0;
    bool full = false, h = false, v = false, hidden = false;
    for (int i = 0; i < n; i++) {
        full |= atoms[i] == s->net_full;
        h |= atoms[i] == s->x.max_h;
        v |= atoms[i] == s->x.max_v;
        hidden |= atoms[i] == s->x.hidden;
    }
    free(r);
    if (full == s->fullscreen && (h && v) == s->maximized && hidden == s->minimized) return;
    s->fullscreen = full;
    s->maximized = h && v;
    s->minimized = hidden;
    termy_note(s, UI_NOTE_MOVED, 0, 0, NULL, 0u);
}

static void x11_moved(LinuxShell *s) {
    if (!s->x.one_scale) x11_rescale(s);
    a11y_tell_frame(s, true);
    termy_note(s, UI_NOTE_MOVED, 0, 0, NULL, 0u);
}

static void put_rect(int64_t *out, int64_t x, int64_t y, int64_t w, int64_t h) {
    out[0] = x; out[1] = y; out[2] = w; out[3] = h;
}

static uint64_t x11_placement(LinuxShell *s, int64_t *out) {
    xcb_get_geometry_reply_t *g = xcb_get_geometry_reply(s->xcb, xcb_get_geometry(s->xcb, s->xwin), NULL);
    xcb_translate_coordinates_reply_t *t = xcb_translate_coordinates_reply(s->xcb, xcb_translate_coordinates(s->xcb, s->xwin, s->xroot, 0, 0), NULL);
    xcb_get_property_reply_t *f = xcb_get_property_reply(s->xcb, xcb_get_property(s->xcb, 0, s->xwin, s->x.frame_extents, XCB_ATOM_CARDINAL, 0u, 4u), NULL);
    uint64_t wrote = 0u;
    if (g && t) {
        int64_t left = 0, top = 0;
        if (f && f->format == 32u && xcb_get_property_value_length(f) == 16) {
            const uint32_t *e = xcb_get_property_value(f);
            left = e[0];
            top = e[2];
        }
        memset(out, 0, 20u * sizeof(out[0]));
        put_rect(out, t->dst_x - left, t->dst_y - top, t->dst_x, t->dst_y);
        out[4] = g->width;
        out[5] = g->height;
        out[6] = llround((double)s->scale * 1.0e6);
        out[7] = (s->maximized ? 1 : 0) | (s->minimized ? 2 : 0) | (s->fullscreen ? 4 : 0);
        UiDisplayMetrics m;
        if (fill_x11_display(s, false, &m) != 0u) {
            double k = s->scale;
            out[7] |= 16 | 32;
            put_rect(out + 12, llround(m.frame[0] * k), llround(m.frame[1] * k), llround(m.frame[2] * k), llround(m.frame[3] * k));
            put_rect(out + 16, llround(m.visible[0] * k), llround(m.visible[1] * k), llround(m.visible[2] * k), llround(m.visible[3] * k));
        }
        wrote = 20u;
    }
    free(g);
    free(t);
    free(f);
    return wrote;
}

// --- Files dropped on the window ---------------------------------------------------------------

static bool x11_dnd_has_files(LinuxShell *s, const xcb_client_message_event_t *cm) {
    if ((cm->data.data32[1] & 1u) == 0u) {
        for (uint32_t i = 2u; i < 5u; i++) if (cm->data.data32[i] == s->x.uri_list) return true;
        return false;
    }
    bool found = false;
    xcb_get_property_reply_t *r = xcb_get_property_reply(s->xcb, xcb_get_property(s->xcb, 0, cm->data.data32[0], s->x.dnd_types, XCB_ATOM_ATOM, 0u, 1024u), NULL);
    const xcb_atom_t *atoms = r ? xcb_get_property_value(r) : NULL;
    for (int i = 0; r && r->format == 32u && i < xcb_get_property_value_length(r) / 4; i++) found |= atoms[i] == s->x.uri_list;
    free(r);
    return found;
}

static void x11_dnd_message(LinuxShell *s, const xcb_client_message_event_t *cm) {
    if (cm->type == s->x.dnd_enter) {
        s->x.dnd_from = cm->data.data32[0];
        s->x.dnd_version = cm->data.data32[1] >> 24;
        s->x.dnd_files = x11_dnd_has_files(s, cm);
        s->x.dnd_dropped = false;
    } else if (cm->type == s->x.dnd_position && cm->data.data32[0] == s->x.dnd_from) {
        xcb_translate_coordinates_reply_t *t = xcb_translate_coordinates_reply(
            s->xcb, xcb_translate_coordinates(s->xcb, s->xroot, s->xwin, (int16_t)(cm->data.data32[2] >> 16), (int16_t)(cm->data.data32[2] & 0xFFFFu)), NULL);
        if (t) { s->x.dnd_x = t->dst_x; s->x.dnd_y = t->dst_y; }
        free(t);
        x11_message(s, s->x.dnd_from, s->x.dnd_from, s->x.dnd_status,
                    (uint32_t[5]){ s->xwin, s->x.dnd_files ? 1u : 0u, 0u, 0u, s->x.dnd_files ? s->x.dnd_copy : XCB_ATOM_NONE });
    } else if (cm->type == s->x.dnd_leave) {
        s->x.dnd_from = XCB_WINDOW_NONE;
    } else if (cm->type == s->x.dnd_drop && cm->data.data32[0] == s->x.dnd_from) {
        X11ClipState *cs = x11_clip_find(s, X11_SEL_DND);
        s->x.dnd_dropped = true;
        if (!cs || !s->x.dnd_files) {
            if (cs) { cs->reading = true; cs->read_done = true; cs->read_ok = false; }
            return;
        }
        free(cs->read_buf);
        cs->read_buf = NULL;
        cs->read_len = 0u;
        cs->read_cap = 0u;
        cs->reading = true;
        cs->read_done = false;
        cs->read_ok = false;
        cs->read_incr = false;
        cs->read_target = s->x.uri_list;
        xcb_convert_selection(s->xcb, s->xwin, cs->atom_clipboard, s->x.uri_list, cs->atom_prop, cm->data.data32[2]);
        xcb_flush(s->xcb);
    }
}

// Once the list of files has arrived: tells the app, and the program they came from.
static void x11_dnd_finish(LinuxShell *s, X11ClipState *cs) {
    if (!cs || !s->x.dnd_dropped || !cs->read_done) return;
    float es = effective_scale(s);
    if (cs->read_ok) termy_note_uris(s, cs->read_buf, cs->read_len, (double)s->x.dnd_x / es, (double)s->x.dnd_y / es);
    x11_message(s, s->x.dnd_from, s->x.dnd_from, s->x.dnd_finished, (uint32_t[5]){ s->xwin, cs->read_ok ? 1u : 0u, cs->read_ok ? s->x.dnd_copy : XCB_ATOM_NONE, 0u, 0u });
    free(cs->read_buf);
    cs->read_buf = NULL;
    cs->read_len = 0u;
    cs->read_cap = 0u;
    cs->reading = false;
    s->x.dnd_dropped = false;
    s->x.dnd_from = XCB_WINDOW_NONE;
}
