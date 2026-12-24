// Termy: the window's side of a11y_mac.m: when a tree is wanted, and what a screen reader does to a
// field or to a button that takes the pointer itself. Included by shell_mac.m; the .inc suffix keeps
// it in the native object cache key. Main thread only, as AppKit is.

// As linux/termy_a11y.c has it: the field's key, then the text to set or none.
static void on_a11y_edit(void *ctx, void *key, void *text, int32_t from, int32_t to) {
    NSString *field = (__bridge NSString *)key, *words = (__bridge NSString *)text;
    mac_note((MacShell *)ctx, UI_NOTE_ACCESS, from, to, words ? @[field, words] : @[field]);
}

static void push_a11y_point(MacShell *s, uint32_t kind, double x, double y) {
    inbox_push(s, (HostEvent){ .kind = kind, .a = (int32_t)lround(x * 16.0), .b = (int32_t)lround(y * 16.0), .t_ns = shell_now_ns(s) });
}

static void on_a11y_click(void *ctx, double x, double y) {
    MacShell *s = (MacShell *)ctx;
    if (!s) return;
    push_a11y_point(s, UI_INBOX_EV_MOVE, x, y);
    push_a11y_point(s, UI_INBOX_EV_DOWN, x, y);
    push_a11y_point(s, UI_INBOX_EV_UP, x, y);
    // The real pointer is elsewhere, and says so when it moves.
    push_a11y_point(s, UI_INBOX_EV_MOVE, -1.0, -1.0);
    if (!s->headless) post_wakeup_event();
}

static UiMacA11y *a11y_for(MacShell *s, NSView *view) {
    UiMacA11y *a = ui_mac_a11y_create((__bridge void *)view, on_a11y_action, s);
    if (a) ui_mac_a11y_set_hooks(a, on_a11y_edit, on_a11y_click);
    return a;
}

typedef struct { uint64_t at[UI_MAX_WINDOWS]; uint32_t len; } HandleList;

static bool visit_handle(void *ptr, void *ctx) {
    HandleList *all = (HandleList *)ctx;
    all->at[all->len++] = ((MacShell *)ptr)->handle;
    return false;
}

// Asked once a turn of the loop. The windows drop their elements when the last reader has gone.
uint64_t blood_ui_a11y_wanted(void) {
    bool was = ui_mac_a11y_is_wanted();
    if (ui_mac_a11y_wanted()) return UI_A11Y_WANTED_TEXT;
    if (!was) return UI_A11Y_WANTED_NONE;
    HandleList all = { .len = 0u };
    (void)ui_host_table_for_each(&g_shells, visit_handle, &all);
    for (uint32_t i = 0u; i < all.len; i++) {
        BORROW_SHELL(s, all.at[i]);
        if (!s) continue;
        pthread_mutex_lock(&s->a11y_mu);
        if (s->a11y) ui_mac_a11y_clear(s->a11y);
        pthread_mutex_unlock(&s->a11y_mu);
    }
    return UI_A11Y_WANTED_NONE;
}
