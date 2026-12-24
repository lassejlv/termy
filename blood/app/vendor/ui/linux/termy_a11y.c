// Termy: the window's side of a11y_linux.c: what a screen reader is told of it, and what it asks of
// the app. Included by shell_linux.c.

#if UI_LINUX_HAS_ATSPI

static void a11y_wake_windows(void) {
    uint64_t hosts[UI_MAX_WINDOWS];
    pthread_mutex_lock(&g_linux_slot_mu);
    memcpy(hosts, g_linux_slot_handle, sizeof(hosts));
    pthread_mutex_unlock(&g_linux_slot_mu);
    for (uint32_t i = 0u; i < UI_MAX_WINDOWS; i++) {
        BORROW_SHELL(s, hosts[i]);
        if (s && !s->dead) signal_wake(s);
    }
}

static void a11y_press(uint64_t host, uint64_t id) {
    BORROW_SHELL(s, host);
    if (!s || s->dead) return;
    push(s, (HostEvent){ .kind = UI_EV_A11Y_ACTION, .mods = UI_A11Y_ACT_PRESS, .a = (int32_t)(uint32_t)id, .b = (int32_t)(uint32_t)(id >> 32), .t_ns = mono_ns() });
    signal_wake(s);
}

static void a11y_click(uint64_t host, double x, double y) {
    BORROW_SHELL(s, host);
    if (!s || s->dead) return;
    push_point(s, EV_MOVE, 0u, x, y);
    push_point(s, EV_DOWN, 0u, x, y);
    push_point(s, EV_UP, 0u, x, y);
    // The real pointer is elsewhere, and says so when it moves.
    push_point(s, EV_MOVE, 0u, -1.0, -1.0);
    signal_wake(s);
}

static void a11y_edit(uint64_t host, const char *key, const char *text, int32_t from, int32_t to) {
    BORROW_SHELL(s, host);
    if (!s || s->dead) return;
    size_t k = strlen(key) + 1u, t = text ? strlen(text) + 1u : 0u;
    char *both = malloc(k + t);
    if (!both) return;
    memcpy(both, key, k);
    if (t > 0u) memcpy(both + k, text, t);
    termy_note(s, UI_NOTE_ACCESS, from, to, both, k + t);
    free(both);
}

static void a11y_begin(void) {
    ui_linux_a11y_start((UiLinuxA11yHooks){ .wake = a11y_wake_windows, .press = a11y_press, .click = a11y_click, .edit = a11y_edit });
}

// Under g_linux_a11y_mu.
static void a11y_tell_frame_locked(LinuxShell *s, bool moved) {
    if (moved && s->kind == UI_SURFACE_XCB) {
        xcb_translate_coordinates_reply_t *t = xcb_translate_coordinates_reply(s->xcb, xcb_translate_coordinates(s->xcb, s->xwin, s->xroot, 0, 0), NULL);
        if (t) {
            s->a11y_at[0] = t->dst_x;
            s->a11y_at[1] = t->dst_y;
        }
        free(t);
    }
    double px = effective_scale(s);
    double size[2] = { s->w_pt * px, s->h_pt * px };
    ui_linux_a11y_frame(s->a11y, s->title, s->focused, size, s->a11y_at, px);
}

// The window's title, size, place or keyboard changed. Nothing to do before somebody reads.
static void a11y_tell_frame(LinuxShell *s, bool moved) {
    pthread_mutex_lock(&g_linux_a11y_mu);
    if (s->a11y) a11y_tell_frame_locked(s, moved);
    pthread_mutex_unlock(&g_linux_a11y_mu);
}

static bool a11y_open(LinuxShell *s, uint64_t host) {
    if (!s->a11y && ui_linux_a11y_wanted() != UI_A11Y_WANTED_NONE) {
        s->a11y = ui_linux_a11y_create(host);
        if (s->a11y) a11y_tell_frame_locked(s, true);
    }
    return s->a11y != NULL;
}

uint64_t blood_ui_a11y_wanted(void) { return ui_linux_a11y_wanted(); }

uint64_t blood_ui_a11y_update(
    uint64_t host,
    const UiA11yNode *nodes, uint64_t node_count,
    const uint64_t *removed, uint64_t removed_count,
    const uint8_t *text_bytes, uint64_t text_len,
    uint64_t focus_id, uint64_t focus_changed
) {
    // Whole trees come here (stage_a11y), and the app names the field the keyboard is in.
    (void)removed; (void)removed_count; (void)focus_id; (void)focus_changed;
    BORROW_SHELL(s, host);
    if (!s || s->dead) return 0u;
    pthread_mutex_lock(&g_linux_a11y_mu);
    // With nobody left to read it, it is taken and dropped.
    bool ok = true;
    if (a11y_open(s, host)) {
        a11y_tell_frame_locked(s, false);
        ok = ui_linux_a11y_update(s->a11y, nodes, node_count, text_bytes, text_len);
    }
    pthread_mutex_unlock(&g_linux_a11y_mu);
    return ok ? 1u : 0u;
}

uint64_t blood_ui_a11y_announce(uint64_t host, const uint8_t *text, uint64_t text_len, uint64_t polite) {
    BORROW_SHELL(s, host);
    if (!s || s->dead) return 0u;
    pthread_mutex_lock(&g_linux_a11y_mu);
    bool ok = a11y_open(s, host) && ui_linux_a11y_announce(s->a11y, text, text_len, polite != 0uLL);
    pthread_mutex_unlock(&g_linux_a11y_mu);
    return ok ? 1u : 0u;
}

#else

static void a11y_tell_frame(LinuxShell *s, bool moved) { (void)s; (void)moved; }
static void a11y_begin(void) {}
uint64_t blood_ui_a11y_wanted(void) { return UI_A11Y_WANTED_NONE; }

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

uint64_t blood_ui_a11y_announce(uint64_t host, const uint8_t *text, uint64_t text_len, uint64_t polite) {
    (void)host; (void)text; (void)text_len; (void)polite;
    errno = ENOSYS;
    return 0u;
}

#endif
