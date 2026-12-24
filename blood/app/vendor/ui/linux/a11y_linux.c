// Accessibility on Linux: AT-SPI2 over D-Bus, as Rune has it through AccessKit (accesskit_unix).
//
// One thread does it all: it learns from org.a11y.Bus whether the desktop wants accessibility,
// joins the accessibility bus when it does, answers for every window, and says what changed. It
// sleeps in poll() until a bus or a window has something. The app builds no tree before
// ui_linux_a11y_wanted says so, and its thread only leaves a copy here: it never waits for a bus.
#define _GNU_SOURCE
#include "ui_linux.h"
#include <errno.h>

#if UI_LINUX_HAS_ATSPI
UI_LINUX_DEP_LIB("dbus-1");
#include <dbus/dbus.h>
#include <math.h>
#include <poll.h>
#include <pthread.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/eventfd.h>
#include <time.h>
#include <unistd.h>
#include "../ui_ime.h"
#include "a11y_tree.c"

// One update as the window handed it over.
typedef struct { uint64_t count, total; UiA11yNode *nodes; uint8_t *bytes; } Snapshot;

struct UiLinuxA11y {
    UiLinuxA11y *next;
    uint64_t host;
    uint32_t number;
    // Under g_shared.mu: what the window has left here since the thread last looked.
    Snapshot *left;
    Frame     left_frame;
    char     *left_words;
    bool      left_polite, frame_changed, gone;
    // The thread's own.
    Snapshot *shown;
    Frame     frame;
    char     *words;
    bool      polite, served;
    Tree      tree;
};

static struct {
    pthread_mutex_t mu;
    bool         running;
    int          wake;
    uint32_t     numbers;
    UiLinuxA11y *arriving;
} g_shared = { .mu = PTHREAD_MUTEX_INITIALIZER, .wake = -1 };
static _Atomic uint32_t g_wanted;
static UiLinuxA11yHooks g_hooks;

// The accessibility bus while it is on; the thread's own.
static struct {
    DBusConnection *conn;
    const char     *name;
    char            desktop[256], desktop_path[256];
    dbus_int32_t    app_id;
    UiLinuxA11y    *windows;
} g_bus;

// The app is called after its file, as AccessKit does.
static const char *program_name(void) {
    static char name[256];
    if (!name[0]) {
        char path[4096];
        ssize_t n = readlink("/proc/self/exe", path, sizeof(path) - 1u);
        path[n > 0 ? n : 0] = '\0';
        const char *slash = strrchr(path, '/');
        snprintf(name, sizeof(name), "%s", slash ? slash + 1 : path);
        if (!dbus_validate_utf8(name, NULL)) name[0] = '\0';
    }
    return name;
}

#include "a11y_serve.c"

// --- Events --------------------------------------------------------------------------------------------

#define OBJECT_EVENT IFACE "Event.Object"

typedef void (*PutAny)(Iter *, const void *);

static void any_number(Iter *it, const void *v) { (void)v; put_i32(it, 0); }
static void any_words(Iter *it, const void *v) { put_str(it, v); }
static void any_object(Iter *it, const void *v) { put_node(it, ((const Object *)v)->win, ((const Object *)v)->node); }
static void any_parent(Iter *it, const void *v) { put_parent(it, *(const Object *)v); }
static void any_role(Iter *it, const void *v) { put_u32(it, *(const uint32_t *)v); }
static void any_box(Iter *it, const void *v) { put_box(it, v); }

static void send_event(const char *path, const char *iface, const char *member, const char *kind, int32_t a, int32_t b, const char *sig, PutAny any, const void *value) {
    DBusMessage *m = dbus_message_new_signal(path, iface, member);
    if (!m) return;
    Iter it, var, none;
    dbus_message_iter_init_append(m, &it);
    put_str(&it, kind);
    put_i32(&it, a);
    put_i32(&it, b);
    (void)dbus_message_iter_open_container(&it, DBUS_TYPE_VARIANT, sig, &var);
    any(&var, value);
    (void)dbus_message_iter_close_container(&it, &var);
    (void)dbus_message_iter_open_container(&it, DBUS_TYPE_ARRAY, "{sv}", &none);
    (void)dbus_message_iter_close_container(&it, &none);
    (void)dbus_connection_send(g_bus.conn, m, NULL);
    dbus_message_unref(m);
}

static void tell(Object o, const char *member, const char *kind, int32_t a, int32_t b, const char *sig, PutAny any, const void *value) {
    char path[PATH_CAP] = ROOT_PATH;
    if (o.win) node_path(path, o.win, o.node->id);
    send_event(path, OBJECT_EVENT, member, kind, a, b, sig, any, value);
}

static void tell_plain(Object o, const char *member, const char *kind, int32_t a) { tell(o, member, kind, a, 0, "i", any_number, NULL); }
static void tell_child(Object parent, Object child, bool added, int32_t at) {
    tell(parent, "ChildrenChanged", added ? "add" : "remove", at, 0, "(so)", any_object, &child);
}

static void tell_cache(const char *member, Object o) {
    DBusMessage *m = dbus_message_new_signal(CACHE_PATH, IFACE "Cache", member);
    if (!m) return;
    Iter it;
    dbus_message_iter_init_append(m, &it);
    if (strcmp(member, "AddAccessible") == 0) put_cache_item(&it, o);
    else put_node(&it, o.win, o.node);
    (void)dbus_connection_send(g_bus.conn, m, NULL);
    dbus_message_unref(m);
}

static const struct { uint32_t state; const char *name; } STATE_NAMES[] = {
    { ST_EDITABLE, "editable" }, { ST_ENABLED, "enabled" }, { ST_EXPANDED, "expanded" }, { ST_FOCUSABLE, "focusable" }, { ST_PRESSED, "pressed" },
    { ST_SELECTABLE, "selectable" }, { ST_SELECTED, "selected" }, { ST_SENSITIVE, "sensitive" },
};

// The stretch of characters that differs between two texts, as AT-SPI tells it: what went, what came.
static void tell_text(Object was, Object now) {
    const Node *a = was.node, *b = now.node;
    if (strcmp(a->text, b->text) == 0) return;
    uint32_t head = 0u, tail = 0u;
    uint32_t least = a->chars < b->chars ? a->chars : b->chars;
    while (head < least && scalar_at(a, head) == scalar_at(b, head)) head++;
    while (tail < least - head && scalar_at(a, a->chars - 1u - tail) == scalar_at(b, b->chars - 1u - tail)) tail++;
    for (int came = 0; came < 2; came++) {
        const Node *n = came ? b : a;
        uint32_t len = n->chars - head - tail;
        size_t bytes = n->at[head + len] - n->at[head];
        char *s = len > 0u ? malloc(bytes + 1u) : NULL;
        if (!s) continue;
        memcpy(s, n->text + n->at[head], bytes);
        s[bytes] = '\0';
        tell(now, "TextChanged", came ? "insert" : "delete", (int32_t)head, (int32_t)len, "s", any_words, s);
        free(s);
    }
}

static bool selects(const Node *n) { return n->caret >= 0 && n->caret != n->anchor; }

static void tell_caret(const Node *was, Object now) {
    const Node *n = now.node;
    if (!n->has_text) return;
    bool moved = !was || was->caret != n->caret;
    if (was ? (selects(was) || selects(n)) && (moved || was->anchor != n->anchor) : selects(n)) tell_plain(now, "TextSelectionChanged", "", 0);
    if (moved && n->caret >= 0) tell_plain(now, "TextCaretMoved", "", n->caret);
}

static bool has_child(const Tree *t, const Node *n, uint64_t id) {
    for (int32_t c = n->first; c >= 0; c = t->nodes[c].next) if (t->nodes[c].id == id) return true;
    return false;
}

static void tell_node(UiLinuxA11y *w, const Tree *old, const Node *a, const Node *b) {
    Object was = { w, a }, now = { w, b };
    if (a->has_text && b->has_text) tell_text(was, now);
    for (size_t i = 0u; i < sizeof(STATE_NAMES) / sizeof(STATE_NAMES[0]); i++) {
        uint64_t bit = ST(STATE_NAMES[i].state);
        if ((a->states ^ b->states) & bit) tell_plain(now, "StateChanged", STATE_NAMES[i].name, (b->states & bit) != 0u);
    }
    if (strcmp(a->name, b->name) != 0) {
        tell(now, "PropertyChange", "accessible-name", 0, 0, "s", any_words, b->name);
        if (b->id == ANNOUNCER_ID && b->name[0]) tell(now, "Announcement", "", w->polite ? 1 : 2, 0, "s", any_words, b->name);
    }
    if (a->parent >= 0 && b->parent >= 0 && old->nodes[a->parent].id != w->tree.nodes[b->parent].id) {
        tell(now, "PropertyChange", "accessible-parent", 0, 0, "(so)", any_parent, &now);
    }
    if (a->role != b->role) tell(now, "PropertyChange", "accessible-role", 0, 0, "u", any_role, &b->role);
    if (a->x != b->x || a->y != b->y || a->w != b->w || a->h != b->h) {
        Box box = { b->x, b->y, b->w, b->h };
        tell(now, "BoundsChanged", "", 0, 0, "(iiii)", any_box, &box);
    }
    for (int32_t c = b->first; c >= 0; c = w->tree.nodes[c].next) {
        const Node *n = &w->tree.nodes[c];
        if (!has_child(old, a, n->id)) tell_child(now, (Object){ w, n }, true, n->index);
    }
    for (int32_t c = a->first; c >= 0; c = old->nodes[c].next) {
        const Node *n = &old->nodes[c];
        if (!has_child(&w->tree, b, n->id)) tell_child(now, (Object){ w, n }, false, -1);
    }
}

static void tell_window(UiLinuxA11y *w, bool on) {
    Object frame = { w, &w->tree.nodes[0] };
    char path[PATH_CAP];
    node_path(path, w, FRAME_ID);
    send_event(path, IFACE "Event.Window", on ? "Activate" : "Deactivate", "", 0, 0, "s", any_words, frame.node->name);
    tell_plain(frame, "StateChanged", "active", on);
    if (on) tell((Object){ 0 }, "ActiveDescendantChanged", "", 0, 0, "(so)", any_object, &frame);
}

// Says how the window's tree and the keyboard's place in it differ from 'old'.
static void tell_changes(UiLinuxA11y *w, const Tree *old, bool was_focused) {
    const Tree *t = &w->tree;
    for (uint32_t i = 0u; i < t->len; i++) {
        if (tree_find(old, t->nodes[i].id) < 0) tell_cache("AddAccessible", (Object){ w, &t->nodes[i] });
    }
    for (uint32_t i = 0u; i < t->len; i++) {
        int32_t was = tree_find(old, t->nodes[i].id);
        if (was >= 0) tell_node(w, old, &old->nodes[was], &t->nodes[i]);
    }
    const Node *before = was_focused ? &old->nodes[old->focus] : NULL, *after = w->frame.focused ? &t->nodes[t->focus] : NULL;
    if (before && after && before->id == after->id) {
        tell_caret(before, (Object){ w, after });
    } else {
        if (!before && after) tell_window(w, true);
        if (before && !after) tell_window(w, false);
        if (after) {
            tell_plain((Object){ w, after }, "StateChanged", "focused", 1);
            tell_caret(NULL, (Object){ w, after });
        }
        if (before && tree_find(t, before->id) >= 0) tell_plain((Object){ w, before }, "StateChanged", "focused", 0);
    }
    for (uint32_t i = 0u; i < old->len; i++) {
        Object o = { w, &old->nodes[i] };
        if (tree_find(t, o.node->id) >= 0) continue;
        tell_plain(o, "StateChanged", "defunct", 1);
        tell_cache("RemoveAccessible", o);
    }
}

// --- The windows, on the bus's thread --------------------------------------------------------------------

static void window_free(UiLinuxA11y *w) {
    tree_free(&w->tree);
    free(w->left);
    free(w->left_words);
    free(w->shown);
    free(w->words);
    free(w);
}

static void window_show(UiLinuxA11y *w, const Frame *f) {
    Tree old = w->tree;
    bool was_focused = w->frame.focused;
    Tree next;
    if (!w->shown || !tree_build(&next, w->shown->nodes, w->shown->count, w->shown->bytes, w->shown->total, f, w->words ? w->words : "")) {
        w->frame = *f;
        return;
    }
    w->tree = next;
    w->frame = *f;
    if (w->served) {
        tell_changes(w, &old, was_focused);
    } else {
        w->served = true;
        tell_child((Object){ 0 }, (Object){ w, &w->tree.nodes[0] }, true, window_index(w));
        if (f->focused) tell_plain((Object){ w, &w->tree.nodes[w->tree.focus] }, "StateChanged", "focused", 1);
    }
    tree_free(&old);
}

// Takes what the windows left: always their frames, words and ends, their trees when 'trees'.
// Whether a tree was taken.
static bool take_windows(bool trees) {
    bool took = false;
    pthread_mutex_lock(&g_shared.mu);
    for (UiLinuxA11y **end = &g_bus.windows; g_shared.arriving; ) {
        while (*end) end = &(*end)->next;
        *end = g_shared.arriving;
        g_shared.arriving = NULL;
    }
    pthread_mutex_unlock(&g_shared.mu);
    for (UiLinuxA11y **at = &g_bus.windows; *at; ) {
        UiLinuxA11y *w = *at;
        pthread_mutex_lock(&g_shared.mu);
        bool gone = w->gone, urgent = w->frame_changed || w->left_words != NULL;
        Snapshot *left = trees || urgent ? w->left : NULL;
        if (left) w->left = NULL;
        Frame f = w->left_frame;
        char *words = w->left_words;
        w->left_words = NULL;
        w->frame_changed = false;
        if (words) w->polite = w->left_polite;
        pthread_mutex_unlock(&g_shared.mu);
        if (words) {
            free(w->words);
            w->words = words;
        }
        if (left) {
            free(w->shown);
            w->shown = left;
            took = true;
        }
        if (gone) {
            if (w->served && g_bus.conn) {
                Object frame = { w, &w->tree.nodes[0] };
                tell_child((Object){ 0 }, frame, false, -1);
                tell_plain(frame, "StateChanged", "defunct", 1);
            }
            *at = w->next;
            window_free(w);
            continue;
        }
        if (g_bus.conn && (left || urgent)) window_show(w, &f);
        at = &w->next;
    }
    return took;
}

static bool trees_left(void) {
    bool any = g_shared.arriving != NULL;
    for (UiLinuxA11y *w = g_bus.windows; w && !any; w = w->next) any = w->left != NULL;
    return any;
}

// --- The buses -------------------------------------------------------------------------------------------

#define STATUS_NAME "org.a11y.Bus"
#define STATUS_PATH "/org/a11y/bus"
#define STATUS_IFACE "org.a11y.Status"

// Long enough for a bus that has to start its services first.
#define CALL_MS 25000

static DBusMessage *call(DBusConnection *bus, DBusMessage *m) {
    DBusMessage *reply = m ? dbus_connection_send_with_reply_and_block(bus, m, CALL_MS, NULL) : NULL;
    if (m) dbus_message_unref(m);
    return reply;
}

static bool variant_bool(Iter *it) {
    Iter v;
    dbus_bool_t on = FALSE;
    if (dbus_message_iter_get_arg_type(it) != DBUS_TYPE_VARIANT) return false;
    dbus_message_iter_recurse(it, &v);
    if (dbus_message_iter_get_arg_type(&v) == DBUS_TYPE_BOOLEAN) dbus_message_iter_get_basic(&v, &on);
    return on != FALSE;
}

static bool ask_enabled(DBusConnection *session) {
    const char *iface = STATUS_IFACE, *name = "IsEnabled";
    DBusMessage *m = dbus_message_new_method_call(STATUS_NAME, STATUS_PATH, DBUS_INTERFACE_PROPERTIES, "Get");
    if (m) (void)dbus_message_append_args(m, DBUS_TYPE_STRING, &iface, DBUS_TYPE_STRING, &name, DBUS_TYPE_INVALID);
    DBusMessage *reply = call(session, m);
    Iter it;
    bool on = reply && dbus_message_iter_init(reply, &it) && variant_bool(&it);
    if (reply) dbus_message_unref(reply);
    return on;
}

// Reads the session bus. Whether accessibility is wanted after what it said; '*tried' is cleared
// when its service came or went, for the bus it speaks for is then another.
static bool session_says(DBusConnection *session, bool enabled, bool *tried) {
    for (DBusMessage *m; (m = dbus_connection_pop_message(session)) != NULL; dbus_message_unref(m)) {
        if (dbus_message_is_signal(m, DBUS_INTERFACE_DBUS, "NameOwnerChanged")) {
            const char *name = "", *was = "", *now = "";
            if (dbus_message_get_args(m, NULL, DBUS_TYPE_STRING, &name, DBUS_TYPE_STRING, &was, DBUS_TYPE_STRING, &now, DBUS_TYPE_INVALID)
                && strcmp(name, STATUS_NAME) == 0) {
                enabled = now[0] && ask_enabled(session);
                *tried = false;
            }
            continue;
        }
        Iter it, all;
        const char *iface = "";
        if (!dbus_message_is_signal(m, DBUS_INTERFACE_PROPERTIES, "PropertiesChanged") || !dbus_message_has_signature(m, "sa{sv}as") || !dbus_message_iter_init(m, &it)) continue;
        dbus_message_iter_get_basic(&it, &iface);
        if (strcmp(iface, STATUS_IFACE) != 0) continue;
        dbus_message_iter_next(&it);
        for (dbus_message_iter_recurse(&it, &all); dbus_message_iter_get_arg_type(&all) == DBUS_TYPE_DICT_ENTRY; dbus_message_iter_next(&all)) {
            Iter entry;
            const char *name = "";
            dbus_message_iter_recurse(&all, &entry);
            dbus_message_iter_get_basic(&entry, &name);
            dbus_message_iter_next(&entry);
            if (strcmp(name, "IsEnabled") == 0) enabled = variant_bool(&entry);
        }
    }
    return enabled;
}

static void set_wanted(uint32_t wanted) {
    if (atomic_exchange(&g_wanted, wanted) != wanted) g_hooks.wake();
}

static void bus_close(void) {
    if (!g_bus.conn) return;
    dbus_connection_close(g_bus.conn);
    dbus_connection_unref(g_bus.conn);
    g_bus.conn = NULL;
    g_bus.name = NULL;
    // The app sends whole trees again when it is asked to.
    for (UiLinuxA11y *w = g_bus.windows; w; w = w->next) {
        tree_free(&w->tree);
        free(w->shown);
        w->shown = NULL;
        w->served = false;
        pthread_mutex_lock(&g_shared.mu);
        free(w->left);
        w->left = NULL;
        pthread_mutex_unlock(&g_shared.mu);
    }
    set_wanted(UI_A11Y_WANTED_NONE);
}

// Joins the accessibility bus as one of the apps on the registry's desktop.
static void bus_open(DBusConnection *session) {
    const char *address = getenv("AT_SPI_BUS_ADDRESS");
    DBusMessage *reply = NULL;
    if (!address || !address[0]) {
        reply = call(session, dbus_message_new_method_call(STATUS_NAME, STATUS_PATH, STATUS_NAME, "GetAddress"));
        if (!reply || !dbus_message_get_args(reply, NULL, DBUS_TYPE_STRING, &address, DBUS_TYPE_INVALID)) address = NULL;
    }
    DBusConnection *bus = address && address[0] ? dbus_connection_open_private(address, NULL) : NULL;
    if (reply) dbus_message_unref(reply);
    if (!bus) return;
    dbus_connection_set_exit_on_disconnect(bus, FALSE);
    static const DBusObjectPathVTable serve = { .message_function = on_message };
    g_bus.conn = bus;
    if (!dbus_bus_register(bus, NULL) || !dbus_connection_register_fallback(bus, "/org/a11y/atspi", &serve, NULL)) { bus_close(); return; }
    g_bus.name = dbus_bus_get_unique_name(bus);
    DBusMessage *m = dbus_message_new_method_call(IFACE "Registry", ROOT_PATH, IFACE "Socket", "Embed");
    Iter it, in;
    if (m) {
        dbus_message_iter_init_append(m, &it);
        put_app(&it);
    }
    reply = call(bus, m);
    g_bus.desktop[0] = '\0';
    if (!reply || !dbus_message_has_signature(reply, "(so)")) {
        if (reply) dbus_message_unref(reply);
        bus_close();
        return;
    }
    const char *name, *path;
    dbus_message_iter_init(reply, &it);
    dbus_message_iter_recurse(&it, &in);
    dbus_message_iter_get_basic(&in, &name);
    dbus_message_iter_next(&in);
    dbus_message_iter_get_basic(&in, &path);
    snprintf(g_bus.desktop, sizeof(g_bus.desktop), "%s", name);
    snprintf(g_bus.desktop_path, sizeof(g_bus.desktop_path), "%s", path);
    dbus_message_unref(reply);
    set_wanted(UI_A11Y_WANTED_TEXT);
}

static struct pollfd poll_of(DBusConnection *bus) {
    struct pollfd p = { .fd = -1 };
    if (bus && dbus_connection_get_unix_fd(bus, &p.fd)) p.events = POLLIN | (dbus_connection_has_messages_to_send(bus) ? POLLOUT : 0);
    return p;
}

static int64_t now_ms(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (int64_t)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

// Trees are told at most this often while output streams, Rune's SYNC_INTERVAL; the first after a
// pause at once. Nothing is timed while nothing changes.
#define PACE_MS 80
// More than this unsent, and newer trees replace those waiting instead of adding to it.
#define UNSENT_MAX (1L << 20)

static void serve_until_the_session_ends(DBusConnection *session) {
    dbus_bus_add_match(session, "type='signal',path='" STATUS_PATH "',interface='" DBUS_INTERFACE_PROPERTIES "',member='PropertiesChanged'", NULL);
    dbus_bus_add_match(session, "type='signal',sender='" DBUS_SERVICE_DBUS "',member='NameOwnerChanged',arg0='" STATUS_NAME "'", NULL);
    bool enabled = ask_enabled(session), tried = false;
    int64_t last = now_ms() - PACE_MS;
    for (;;) {
        bool next = session_says(session, enabled, &tried);
        if (next != enabled) tried = false;
        enabled = next;
        if (enabled && !g_bus.conn && !tried) {
            bus_open(session);
            tried = true;
            continue; // the session may have spoken meanwhile
        }
        if (!enabled) bus_close();
        while (g_bus.conn && dbus_connection_dispatch(g_bus.conn) == DBUS_DISPATCH_DATA_REMAINS) {}
        if (g_bus.conn && !dbus_connection_get_is_connected(g_bus.conn)) { bus_close(); continue; }
        int64_t wait = PACE_MS - (now_ms() - last);
        bool room = !g_bus.conn || dbus_connection_get_outgoing_size(g_bus.conn) < UNSENT_MAX;
        if (take_windows(wait <= 0 && room)) last = now_ms();
        pthread_mutex_lock(&g_shared.mu);
        bool more = g_bus.conn && room && trees_left();
        pthread_mutex_unlock(&g_shared.mu);
        struct pollfd fds[3] = { poll_of(session), poll_of(g_bus.conn), { .fd = g_shared.wake, .events = POLLIN } };
        if (poll(fds, 3u, more ? (int)(wait > 0 ? wait : 1) : -1) < 0 && errno != EINTR) return;
        uint64_t count;
        if (fds[2].revents) (void)!read(g_shared.wake, &count, sizeof(count));
        if (fds[0].revents && !dbus_connection_read_write(session, 0)) return;
        if (g_bus.conn && fds[1].revents) (void)dbus_connection_read_write(g_bus.conn, 0);
    }
}

static void *a11y_run(void *arg) {
    (void)arg;
    DBusConnection *session = dbus_threads_init_default() ? dbus_bus_get_private(DBUS_BUS_SESSION, NULL) : NULL;
    if (session) {
        dbus_connection_set_exit_on_disconnect(session, FALSE);
        serve_until_the_session_ends(session);
        bus_close();
        dbus_connection_close(session);
        dbus_connection_unref(session);
    }
    // Without a session there is nobody to serve. Windows still open free their own part.
    (void)take_windows(false);
    pthread_mutex_lock(&g_shared.mu);
    g_shared.running = false;
    g_bus.windows = NULL;
    pthread_mutex_unlock(&g_shared.mu);
    return NULL;
}

static void wake_thread(void) {
    uint64_t one = 1u;
    (void)!write(g_shared.wake, &one, sizeof(one));
}

// --- What the window calls ------------------------------------------------------------------------------

void ui_linux_a11y_start(UiLinuxA11yHooks hooks) {
    static bool started = false;
    if (started) return;
    started = true;
    g_hooks = hooks;
    g_shared.wake = eventfd(0u, EFD_CLOEXEC | EFD_NONBLOCK);
    if (g_shared.wake < 0) return;
    pthread_t t;
    sigset_t all, had;
    sigfillset(&all);
    pthread_sigmask(SIG_SETMASK, &all, &had);
    g_shared.running = true;
    if (pthread_create(&t, NULL, a11y_run, NULL) == 0) pthread_detach(t);
    else g_shared.running = false;
    pthread_sigmask(SIG_SETMASK, &had, NULL);
}

uint32_t ui_linux_a11y_wanted(void) { return atomic_load_explicit(&g_wanted, memory_order_relaxed); }

UiLinuxA11y *ui_linux_a11y_create(uint64_t host) {
    UiLinuxA11y *a = calloc(1u, sizeof(*a));
    if (!a) return NULL;
    a->host = host;
    pthread_mutex_lock(&g_shared.mu);
    a->number = g_shared.numbers++;
    if (g_shared.running) {
        a->next = g_shared.arriving;
        g_shared.arriving = a;
    }
    pthread_mutex_unlock(&g_shared.mu);
    return a;
}

void ui_linux_a11y_frame(UiLinuxA11y *a, const char *title, bool focused, const double size[2], const double at[2], double px) {
    if (!a) return;
    Frame f = { .focused = focused, .w = size[0], .h = size[1], .x = at[0], .y = at[1], .px = px };
    snprintf(f.title, sizeof(f.title), "%s", title);
    pthread_mutex_lock(&g_shared.mu);
    const Frame *was = &a->left_frame;
    bool changed = strcmp(was->title, f.title) != 0 || was->focused != f.focused || was->w != f.w || was->h != f.h || was->x != f.x || was->y != f.y || was->px != f.px;
    if (changed) {
        a->left_frame = f;
        a->frame_changed = true;
    }
    pthread_mutex_unlock(&g_shared.mu);
    if (changed) wake_thread();
}

bool ui_linux_a11y_update(UiLinuxA11y *a, const UiA11yNode *nodes, uint64_t count, const uint8_t *bytes, uint64_t total) {
    if (!a || (count > 0u && !nodes) || (total > 0u && !bytes) || count > 1u << 20 || total > UINT32_MAX) return false;
    Snapshot *s = malloc(sizeof(*s) + count * sizeof(*nodes) + total);
    if (!s) return false;
    *s = (Snapshot){ .count = count, .total = total, .nodes = (UiA11yNode *)(void *)(s + 1) };
    s->bytes = (uint8_t *)(s->nodes + count);
    if (count > 0u) memcpy(s->nodes, nodes, count * sizeof(*nodes));
    if (total > 0u) memcpy(s->bytes, bytes, total);
    pthread_mutex_lock(&g_shared.mu);
    Snapshot *old = a->left;
    a->left = g_shared.running ? s : NULL;
    if (!g_shared.running) { free(old); old = s; }
    pthread_mutex_unlock(&g_shared.mu);
    free(old);
    wake_thread();
    return true;
}

bool ui_linux_a11y_announce(UiLinuxA11y *a, const uint8_t *text, uint64_t len, bool polite) {
    if (!a || !text || len == 0u || len > 1u << 16) return false;
    char *words = malloc((size_t)len + 1u);
    if (!words) return false;
    memcpy(words, text, (size_t)len);
    words[len] = '\0';
    pthread_mutex_lock(&g_shared.mu);
    char *old = a->left_words;
    a->left_words = words;
    a->left_polite = polite;
    pthread_mutex_unlock(&g_shared.mu);
    free(old);
    wake_thread();
    return true;
}

void ui_linux_a11y_destroy(UiLinuxA11y *a) {
    if (!a) return;
    pthread_mutex_lock(&g_shared.mu);
    a->gone = true;
    bool running = g_shared.running;
    pthread_mutex_unlock(&g_shared.mu);
    if (running) wake_thread();
    else window_free(a);
}
#endif
