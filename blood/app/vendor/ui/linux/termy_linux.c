// Termy: what the Linux host has to say beyond input events (notes), and what the app decides
// before a window opens: its place, focus, transparency and id.
// Included by shell_linux.c ahead of the window systems.

// --- Notes ---------------------------------------------------------------------------------------

typedef struct TermyNote {
    struct TermyNote *next;
    uint32_t kind;
    size_t   len;
    uint8_t  bytes[];
} TermyNote;

static void put_u32(uint8_t *p, uint32_t v) {
    p[0] = (uint8_t)v; p[1] = (uint8_t)(v >> 8); p[2] = (uint8_t)(v >> 16); p[3] = (uint8_t)(v >> 24);
}

// Queues a note and wakes the window with it. 'strings' are already ended by zero bytes. A window
// that has moved says so once, however often it moved since it was last asked.
UI_LINUX_INTERNAL void termy_note(LinuxShell *s, uint32_t kind, int32_t a, int32_t b, const char *strings, size_t len) {
    if (!s) return;
    pthread_mutex_lock(&s->mu);
    for (const TermyNote *n = s->notes; kind == UI_NOTE_MOVED && n; n = n->next) {
        if (n->kind == kind) { pthread_mutex_unlock(&s->mu); return; }
    }
    TermyNote *n = malloc(sizeof(*n) + 12u + len);
    if (n) {
        *n = (TermyNote){ .kind = kind, .len = 12u + len };
        put_u32(n->bytes, kind);
        put_u32(n->bytes + 4, (uint32_t)a);
        put_u32(n->bytes + 8, (uint32_t)b);
        if (len > 0u) memcpy(n->bytes + 12, strings, len);
        if (s->notes_last) s->notes_last->next = n;
        else s->notes = n;
        s->notes_last = n;
        (void)push_locked(s, (HostEvent){ .kind = UI_EV_HOTKEY, .a = UI_NOTE_HOTKEY, .t_ns = mono_ns() });
    }
    pthread_mutex_unlock(&s->mu);
    if (n) signal_wake(s);
}

uint64_t blood_ui_take_note(uint64_t host, uint8_t *out, uint64_t cap) {
    BORROW_SHELL(s, host);
    if (!s) return 0u;
    pthread_mutex_lock(&s->mu);
    TermyNote *n = s->notes;
    uint64_t len = n ? n->len : 0u;
    bool take = n && out && cap >= len;
    if (take) {
        memcpy(out, n->bytes, (size_t)len);
        s->notes = n->next;
        if (!s->notes) s->notes_last = NULL;
    }
    pthread_mutex_unlock(&s->mu);
    if (take) free(n);
    return len;
}

UI_LINUX_INTERNAL void termy_free(LinuxShell *s) {
    while (s->notes) {
        TermyNote *n = s->notes;
        s->notes = n->next;
        free(n);
    }
    s->notes_last = NULL;
}

static int hex_digit(uint8_t c) {
    if (c >= '0' && c <= '9') return c - '0';
    c |= 32u;
    return c >= 'a' && c <= 'f' ? c - 'a' + 10 : -1;
}

// A text/uri-list as a drop: the paths of its file: URLs, percent signs decoded.
UI_LINUX_INTERNAL void termy_note_uris(LinuxShell *s, const uint8_t *list, size_t len, double x_pt, double y_pt) {
    char *paths = malloc(len + 1u);
    if (!paths) return;
    size_t n = 0u;
    for (size_t at = 0u; at < len;) {
        size_t end = at;
        while (end < len && list[end] != '\n' && list[end] != '\r') end++;
        const uint8_t *line = list + at;
        size_t left = end - at;
        at = end + 1u;
        if (left < 6u || memcmp(line, "file:", 5u) != 0) continue;
        line += 5;
        left -= 5u;
        if (left >= 2u && line[0] == '/' && line[1] == '/') {
            line += 2;
            left -= 2u;
            while (left > 0u && line[0] != '/') { line++; left--; }
        }
        size_t from = n;
        for (size_t i = 0u; i < left; i++) {
            int hi = i + 2u < left && line[i] == '%' ? hex_digit(line[i + 1u]) : -1;
            int lo = hi >= 0 ? hex_digit(line[i + 2u]) : -1;
            char c = lo >= 0 ? (char)(hi << 4 | lo) : (char)line[i];
            if (lo >= 0) i += 2u;
            if (c != '\0') paths[n++] = c;
        }
        if (n > from) paths[n++] = '\0';
    }
    if (n > 0u) termy_note(s, UI_NOTE_DROP, clamp_fp16(x_pt), clamp_fp16(y_pt), paths, n);
    free(paths);
}

// --- Before a window opens -------------------------------------------------------------------

static pthread_mutex_t g_termy_mu = PTHREAD_MUTEX_INITIALIZER;
static int64_t g_next_window[5];
static char    g_app_id[128];

uint64_t blood_ui_next_window(const int64_t *options, uint64_t n) {
    if (!options || n < 5u) return 0u;
    pthread_mutex_lock(&g_termy_mu);
    memcpy(g_next_window, options, sizeof(g_next_window));
    pthread_mutex_unlock(&g_termy_mu);
    return 1u;
}

uint64_t blood_ui_set_app_id(const uint8_t *id, uint64_t len) {
    if (!id || len == 0u || len >= sizeof(g_app_id) || memchr(id, 0, (size_t)len)) return 0u;
    pthread_mutex_lock(&g_termy_mu);
    memcpy(g_app_id, id, (size_t)len);
    g_app_id[len] = '\0';
    pthread_mutex_unlock(&g_termy_mu);
    return 1u;
}

// The app's id, or NULL. It is set once, before the first window.
UI_LINUX_INTERNAL const char *termy_app_id(void) {
    return g_app_id[0] ? g_app_id : NULL;
}

static uint32_t clamp_px(int64_t v) {
    return v < 1 ? 0u : (v > 65535 ? 65535u : (uint32_t)v);
}

static void termy_take_options(LinuxShell *s) {
    pthread_mutex_lock(&g_termy_mu);
    int64_t o[5];
    memcpy(o, g_next_window, sizeof(o));
    memset(g_next_window, 0, sizeof(g_next_window));
    pthread_mutex_unlock(&g_termy_mu);
    s->placed = (o[0] & 1) != 0;
    s->inactive = (o[0] & 2) != 0;
    s->transparent = (o[0] & 4) != 0;
    s->open_maximized = (o[0] & 8) != 0;
    s->open_full = (o[0] & 16) != 0;
    s->place_x = (int32_t)(o[1] < INT16_MIN ? INT16_MIN : (o[1] > INT16_MAX ? INT16_MAX : o[1]));
    s->place_y = (int32_t)(o[2] < INT16_MIN ? INT16_MIN : (o[2] > INT16_MAX ? INT16_MAX : o[2]));
    s->place_w = clamp_px(o[3]);
    s->place_h = clamp_px(o[4]);
}

// --- Pointer shapes ----------------------------------------------------------------------------

// A theme's names for each shape of ui.PointerCursor: the one CSS gives it, then what older themes
// call it (the cursor-icon crate's list, which winit uses).
UI_LINUX_INTERNAL const char *const *termy_cursor_names(uint32_t kind) {
    static const char *const names[UI_CURSOR_LAST + 1u][6] = {
        { "default", "left_ptr", "arrow", "top_left_arrow", "left_arrow" },
        { "pointer", "hand2", "hand1", "hand", "pointing_hand" },
        { "text", "xterm", "ibeam" },
        { "ew-resize", "h_double_arrow", "size_hor" },
        { "ns-resize", "v_double_arrow", "size_ver" },
        { NULL },
        { "alias", "link" },
        { "cell", "plus" },
        { "copy" },
        { "crosshair", "cross" },
        { "n-resize", "top_side" },
        { "s-resize", "bottom_side" },
        { "e-resize", "right_side" },
        { "w-resize", "left_side" },
        { "nesw-resize", "fd_double_arrow", "size_bdiag" },
        { "nwse-resize", "bd_double_arrow", "size_fdiag" },
        { "col-resize", "split_h", "h_double_arrow", "sb_h_double_arrow" },
        { "row-resize", "split_v", "v_double_arrow", "sb_v_double_arrow" },
        { "grab", "openhand", "fleur" },
        { "grabbing", "closedhand" },
        { "help", "question_arrow", "whats_this" },
        { "move" },
        { "not-allowed", "crossed_circle", "forbidden" },
        { "progress", "left_ptr_watch", "half-busy" },
        { "wait", "watch" },
        { "zoom-in" },
        { "zoom-out" },
    };
    return names[kind <= UI_CURSOR_LAST ? kind : 0u];
}
