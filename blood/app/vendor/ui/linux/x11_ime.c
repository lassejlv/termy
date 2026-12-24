// Termy: input methods on X11 over XIM, which ibus and fcitx5 both serve. Every key goes to the
// input method first; the ones it does not use come back through forward_event. Composition and
// committed text take the same path as Wayland's text-input-v3 (EV_PREEDIT, EV_COMMIT).
// Included by shell_linux.c after x11_linux.c.
#if UI_LINUX_HAS_XIM
#include <xcb-imdkit/encoding.h>
#include <xcb-imdkit/imclient.h>
UI_LINUX_DEP_LIB("xcb-imdkit");

static void xim_preedit(LinuxShell *s, const char *text, uint32_t len, uint32_t caret) {
    pthread_mutex_lock(&s->mu);
    uint32_t n = (uint32_t)ui_utf8_clamp((const uint8_t *)text, len, UI_IME_BUF_CAP - 1u);
    if (n > 0u) memcpy(s->ime_preedit, text, n);
    s->ime_preedit[n] = '\0';
    s->ime_preedit_len = n;
    if (caret > n) caret = n;
    (void)ui_linux_push_locked(s, (HostEvent){ .kind = UI_EV_PREEDIT, .mods = n, .a = (int32_t)caret, .b = (int32_t)caret, .t_ns = mono_ns() });
    pthread_mutex_unlock(&s->mu);
}

// The text of a XIM reply in UTF-8, malloc'd, or NULL.
static char *xim_utf8(xcb_xim_t *im, const char *text, uint32_t len, size_t *out_len) {
    if (xcb_xim_get_encoding(im) == XCB_XIM_UTF8_STRING) {
        char *dup = malloc((size_t)len + 1u);
        if (!dup) return NULL;
        memcpy(dup, text, len);
        dup[len] = '\0';
        *out_len = len;
        return dup;
    }
    return xcb_compound_text_to_utf8(text, len, out_len);
}

static void xim_commit(xcb_xim_t *im, xcb_xic_t ic, uint32_t flag, char *str, uint32_t length,
                       uint32_t *keysym, size_t n_keysym, void *user) {
    (void)ic;
    LinuxShell *s = user;
    size_t len = 0u;
    char *text = (flag & XCB_XIM_LOOKUP_CHARS) != 0u ? xim_utf8(im, str, length, &len) : NULL;
    if (text && len > 0u) {
        pthread_mutex_lock(&s->mu);
        ui_linux_ime_queue_commit_locked(s, (const uint8_t *)text, (uint32_t)len, s->ime_preedit_len > 0u, mono_ns());
        pthread_mutex_unlock(&s->mu);
    }
    free(text);
    if ((flag & XCB_XIM_LOOKUP_KEYSYM) != 0u) {
        for (size_t i = 0u; i < n_keysym; i++) key_down_sym_repeat(s, keysym[i], xkb_keysym_to_utf32(keysym[i]), false);
    }
}

static void xim_forward(xcb_xim_t *im, xcb_xic_t ic, xcb_key_press_event_t *ev, void *user) {
    (void)im; (void)ic;
    x11_key_event(user, ev, false);
}

static void xim_preedit_draw(xcb_xim_t *im, xcb_xic_t ic, xcb_im_preedit_draw_fr_t *frame, void *user) {
    (void)ic;
    size_t len = 0u;
    char *text = (frame->status & 1u) == 0u ? xim_utf8(im, (const char *)frame->preedit_string, frame->length_of_preedit_string, &len) : NULL;
    // The caret counts characters, HostEvent bytes.
    uint32_t caret = 0u, chars = 0u;
    while (text && caret < len && chars < frame->caret) {
        caret++;
        while (caret < len && ((uint8_t)text[caret] & 0xC0u) == 0x80u) caret++;
        chars++;
    }
    xim_preedit(user, text ? text : "", (uint32_t)len, caret);
    free(text);
}

static void xim_preedit_done(xcb_xim_t *im, xcb_xic_t ic, void *user) {
    (void)im; (void)ic;
    LinuxShell *s = user;
    if (s->ime_preedit_len > 0u) xim_preedit(s, "", 0u, 0u);
}

static void xim_created(xcb_xim_t *im, xcb_xic_t ic, void *user) {
    LinuxShell *s = user;
    s->xic = ic;
    s->xic_ready = ic != 0u;
    if (s->xic_ready && s->focused) xcb_xim_set_ic_focus(im, ic);
}

static void xim_opened(xcb_xim_t *im, void *user) {
    LinuxShell *s = user;
    uint32_t style = XCB_IM_PreeditCallbacks | XCB_IM_StatusNothing;
    xcb_xim_create_ic(im, xim_created, s,
        XCB_XIM_XNInputStyle, &style, XCB_XIM_XNClientWindow, &s->xwin, XCB_XIM_XNFocusWindow, &s->xwin, NULL);
}

static void xim_gone(xcb_xim_t *im, void *user) {
    (void)im;
    LinuxShell *s = user;
    s->xic_ready = false;
    s->xic = 0u;
    if (s->ime_preedit_len > 0u) xim_preedit(s, "", 0u, 0u);
}

UI_LINUX_INTERNAL void x11_ime_open(LinuxShell *s, int screen) {
    static const xcb_xim_im_callback cb = {
        .forward_event = xim_forward, .commit_string = xim_commit, .preedit_draw = xim_preedit_draw,
        .preedit_done = xim_preedit_done, .disconnected = xim_gone,
    };
    xcb_compound_text_init();
    xcb_xim_t *im = xcb_xim_create(s->xcb, screen, NULL);
    if (!im) return;
    s->xim = im;
    xcb_xim_set_use_compound_text(im, true);
    xcb_xim_set_use_utf8_string(im, true);
    xcb_xim_set_im_callback(im, &cb, s);
    (void)xcb_xim_open(im, xim_opened, true, s);
    xcb_flush(s->xcb);
}

UI_LINUX_INTERNAL void x11_ime_close(LinuxShell *s) {
    if (!s->xim) return;
    if (s->xic_ready) xcb_xim_destroy_ic(s->xim, s->xic, NULL, NULL);
    xcb_xim_close(s->xim);
    xcb_xim_destroy(s->xim);
    s->xim = NULL;
    s->xic_ready = false;
}

UI_LINUX_INTERNAL bool x11_ime_filter(LinuxShell *s, xcb_generic_event_t *ev) {
    return s->xim && xcb_xim_filter_event(s->xim, ev);
}

UI_LINUX_INTERNAL bool x11_ime_forward(LinuxShell *s, xcb_key_press_event_t *ev) {
    if (!s->xim || !s->xic_ready || !s->ime_on || s->no_key) return false;
    if (!xcb_xim_forward_event(s->xim, s->xic, ev)) return false;
    xcb_flush(s->xcb);
    return true;
}

UI_LINUX_INTERNAL void x11_ime_focus(LinuxShell *s, bool on) {
    if (!s->xim || !s->xic_ready) return;
    if (on) xcb_xim_set_ic_focus(s->xim, s->xic);
    else xcb_xim_unset_ic_focus(s->xim, s->xic);
    xcb_flush(s->xcb);
}

// Where the candidate window goes: below the cursor cell.
UI_LINUX_INTERNAL uint64_t x11_ime_set_cursor(LinuxShell *s, UiImeCursor cursor) {
    s->ime_on = cursor.active != 0u;
    if (!s->xim || !s->xic_ready || !s->ime_on) return s->ime_on ? 1u : 0u;
    float es = effective_scale(s);
    int16_t x = (int16_t)lroundf(cursor.x * es), y = (int16_t)lroundf((cursor.y + cursor.h) * es);
    if (x == s->ime_x && y == s->ime_y) return 1u;
    s->ime_x = x;
    s->ime_y = y;
    xcb_point_t spot = { .x = x, .y = y };
    xcb_xim_nested_list nested = xcb_xim_create_nested_list(s->xim, XCB_XIM_XNSpotLocation, &spot, NULL);
    xcb_xim_set_ic_values(s->xim, s->xic, NULL, NULL, XCB_XIM_XNPreeditAttributes, &nested, NULL);
    free(nested.data);
    xcb_flush(s->xcb);
    return 1u;
}
#else
UI_LINUX_INTERNAL void x11_ime_open(LinuxShell *s, int screen) { (void)s; (void)screen; }
UI_LINUX_INTERNAL void x11_ime_close(LinuxShell *s) { (void)s; }
UI_LINUX_INTERNAL bool x11_ime_filter(LinuxShell *s, xcb_generic_event_t *ev) { (void)s; (void)ev; return false; }
UI_LINUX_INTERNAL bool x11_ime_forward(LinuxShell *s, xcb_key_press_event_t *ev) { (void)s; (void)ev; return false; }
UI_LINUX_INTERNAL void x11_ime_focus(LinuxShell *s, bool on) { (void)s; (void)on; }
UI_LINUX_INTERNAL uint64_t x11_ime_set_cursor(LinuxShell *s, UiImeCursor cursor) { (void)s; (void)cursor; return 0u; }
#endif
