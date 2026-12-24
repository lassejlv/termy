// Optional AT-SPI D-Bus accessibility adapter for Linux (pkg/ui/linux/a11y_linux.c).
// Active only when Wayland/XCB shell headers and <dbus/dbus.h> are installed (UI_LINUX_HAS_ATSPI == 1);
// UI_CAP_A11Y stays gated off in shell_linux.c until full org.a11y.Bus object registration and
// siiva{sv} signal payloads are wired.
#define _POSIX_C_SOURCE 200809L
#include "ui_linux.h"
#include <errno.h>

#if UI_LINUX_HAS_ATSPI
UI_LINUX_DEP_LIB("dbus-1");
#include <dbus/dbus.h>
#include "../ui_ime.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct UiLinuxA11yEntry {
    UiA11yNode node;
    char      *label;
    char      *value;
} UiLinuxA11yEntry;

struct UiLinuxA11y {
    DBusConnection   *bus;
    UiLinuxA11yEntry *entries;
    uint32_t          len;
    uint32_t          cap;
    uint64_t          focus_id;
    char              title[256];
};

static char *dup_utf8_slice(const uint8_t *bytes, uint64_t total, uint32_t at, uint32_t len) {
    if (!bytes || len == 0u) return NULL;
    uint64_t start = (uint64_t)at;
    uint64_t span = (uint64_t)len;
    if (start > total || span > total - start || span >= (uint64_t)SIZE_MAX) return NULL;
    const uint8_t *p = bytes + start;
    const uint8_t *nul = memchr(p, 0, (size_t)span);
    size_t raw = nul ? (size_t)(nul - p) : (size_t)span;
    size_t valid = ui_utf8_clamp(p, raw, raw);
    if (valid == 0u) return NULL;
    char *out = malloc(valid + 1u);
    if (!out) return NULL;
    memcpy(out, p, valid);
    out[valid] = '\0';
    return out;
}

static const char *atspi_role_name(uint8_t role) {
    switch (role) {
        case UI_A11Y_ROLE_GROUP:       return "panel";
        case UI_A11Y_ROLE_GRID:        return "table";
        case UI_A11Y_ROLE_SCROLL_VIEW: return "scroll pane";
        case UI_A11Y_ROLE_LIST:        return "list";
        case UI_A11Y_ROLE_LIST_ITEM:   return "list item";
        case UI_A11Y_ROLE_HEADING:     return "heading";
        case UI_A11Y_ROLE_LABEL:       return "label";
        case UI_A11Y_ROLE_BUTTON:      return "push button";
        case UI_A11Y_ROLE_TEXT_FIELD:  return "entry";
        case UI_A11Y_ROLE_SWITCH:      return "check box";
        case UI_A11Y_ROLE_DIALOG:      return "dialog";
        case UI_A11Y_ROLE_EMBED:       return "embedded";
        default:                       return "panel";
    }
}

static int32_t find_entry(const UiLinuxA11y *a, uint64_t id) {
    for (uint32_t i = 0; i < a->len; i++) {
        if (a->entries[i].node.id == id) return (int32_t)i;
    }
    return -1;
}

static bool emit_atspi_signal(DBusConnection *bus, const char *path, const char *member,
                              const char *detail, dbus_int32_t d1, dbus_int32_t d2) {
    if (!bus) return false;
    const char *det = detail ? detail : "";
    size_t dlen = strlen(det);
    // Belt-and-suspenders RFC-3629 guard so invalid UTF-8 can never trigger libdbus abort().
    if (ui_utf8_clamp((const uint8_t *)det, dlen, dlen) != dlen) return false;
    DBusMessage *msg = dbus_message_new_signal(path, "org.a11y.atspi.Event.Object", member);
    if (!msg) return false;
    bool ok = dbus_message_append_args(msg,
        DBUS_TYPE_STRING, &det,
        DBUS_TYPE_INT32, &d1,
        DBUS_TYPE_INT32, &d2,
        DBUS_TYPE_INVALID) != FALSE;
    if (ok) ok = dbus_connection_send(bus, msg, NULL) != FALSE;
    dbus_message_unref(msg);
    return ok;
}

static void format_node_path(char *buf, size_t cap, uint64_t id) {
    snprintf(buf, cap, "/org/a11y/atspi/accessible/%llu", (unsigned long long)id);
}

UiLinuxA11y *ui_linux_a11y_create(const char *title) {
    UiLinuxA11y *a = calloc(1, sizeof(UiLinuxA11y));
    if (!a) return NULL;
    if (title && title[0]) {
        snprintf(a->title, sizeof(a->title), "%s", title);
    } else {
        snprintf(a->title, sizeof(a->title), "blood-ui");
    }
    DBusError err;
    dbus_error_init(&err);
    DBusConnection *conn = dbus_bus_get(DBUS_BUS_SESSION, &err);
    if (dbus_error_is_set(&err)) {
        dbus_error_free(&err);
        if (conn) {
            dbus_connection_unref(conn);
            conn = NULL;
        }
    }
    if (!conn) {
        free(a);
        errno = ENOSYS;
        return NULL;
    }
    dbus_connection_set_exit_on_disconnect(conn, FALSE);
    a->bus = conn;
    return a;
}

bool ui_linux_a11y_update(
    UiLinuxA11y *a,
    const UiA11yNode *nodes, uint64_t node_count,
    const uint64_t *removed, uint64_t removed_count,
    const uint8_t *text_bytes, uint64_t text_len,
    uint64_t focus_id, bool focus_changed
) {
    if (!a || !a->bus) { errno = ENOSYS; return false; }
    if (node_count > 0 && !nodes) return false;
    if (removed_count > 0 && !removed) return false;
    char path[96];
    for (uint64_t i = 0; i < removed_count; i++) {
        int32_t ix = find_entry(a, removed[i]);
        if (ix >= 0) {
            uint32_t u = (uint32_t)ix;
            format_node_path(path, sizeof(path), a->entries[u].node.parent);
            free(a->entries[u].label);
            free(a->entries[u].value);
            a->entries[u] = a->entries[a->len - 1u];
            a->len--;
            (void)emit_atspi_signal(a->bus, path, "ChildrenChanged", "remove", (dbus_int32_t)u, 0);
        }
        if (a->focus_id == removed[i]) a->focus_id = 0uLL;
    }
    for (uint64_t i = 0; i < node_count; i++) {
        const UiA11yNode *n = &nodes[i];
        if (n->id == 0uLL) continue;
        int32_t ix = find_entry(a, n->id);
        bool added = false;
        if (ix < 0) {
            if (a->len == a->cap) {
                if (a->cap > (uint32_t)INT32_MAX / 2u) return false;
                uint32_t next_cap = a->cap ? a->cap * 2u : 32u;
                UiLinuxA11yEntry *grown = realloc(a->entries, (size_t)next_cap * sizeof(UiLinuxA11yEntry));
                if (!grown) return false;
                a->entries = grown;
                a->cap = next_cap;
            }
            ix = (int32_t)a->len++;
            a->entries[ix] = (UiLinuxA11yEntry){ 0 };
            added = true;
        }
        UiLinuxA11yEntry *e = &a->entries[ix];
        // A switch reports AT-SPI's check box role; its checked state rides the existing
        // StateChanged signal (the same path as focus) because this adapter has no action path.
        bool was_checked = !added && (e->node.flags & UI_A11Y_FLAG_CHECKED) != 0u;
        bool was_mixed = !added && !was_checked && e->value && strcmp(e->value, "mixed") == 0;
        bool is_checked = (n->flags & UI_A11Y_FLAG_CHECKED) != 0u;
        free(e->label);
        free(e->value);
        e->node = *n;
        e->label = dup_utf8_slice(text_bytes, text_len, n->label_at, n->label_len);
        e->value = dup_utf8_slice(text_bytes, text_len, n->value_at, n->value_len);
        bool is_mixed = !is_checked && e->value && strcmp(e->value, "mixed") == 0;
        if (added) {
            format_node_path(path, sizeof(path), n->parent);
            (void)emit_atspi_signal(a->bus, path, "ChildrenChanged", "add", (dbus_int32_t)ix, 0);
        } else {
            format_node_path(path, sizeof(path), n->id);
            (void)emit_atspi_signal(a->bus, path, "PropertyChange", atspi_role_name(n->role), 0, 0);
        }
        if (n->role == UI_A11Y_ROLE_SWITCH && (added || was_checked != is_checked)) {
            format_node_path(path, sizeof(path), n->id);
            (void)emit_atspi_signal(a->bus, path, "StateChanged", "checked", is_checked ? 1 : 0, 0);
        }
        if (n->role == UI_A11Y_ROLE_SWITCH && (added ? is_mixed : was_mixed != is_mixed)) {
            format_node_path(path, sizeof(path), n->id);
            (void)emit_atspi_signal(a->bus, path, "StateChanged", "indeterminate", is_mixed ? 1 : 0, 0);
        }
    }
    if (focus_changed && a->focus_id != focus_id) {
        if (a->focus_id != 0uLL) {
            format_node_path(path, sizeof(path), a->focus_id);
            (void)emit_atspi_signal(a->bus, path, "StateChanged", "focused", 0, 0);
        }
        a->focus_id = focus_id;
        if (focus_id != 0uLL) {
            format_node_path(path, sizeof(path), focus_id);
            (void)emit_atspi_signal(a->bus, path, "StateChanged", "focused", 1, 0);
        }
    }
    dbus_connection_flush(a->bus);
    return true;
}

bool ui_linux_a11y_announce(UiLinuxA11y *a, const uint8_t *text, uint64_t text_len, bool polite) {
    if (!a || !a->bus || !text || text_len == 0u) {
        if (!a || !a->bus) errno = ENOSYS;
        return false;
    }
    size_t max_len = text_len > 4096uLL ? 4096u : (size_t)text_len;
    const uint8_t *nul = memchr(text, 0, max_len);
    if (nul) max_len = (size_t)(nul - text);
    size_t clamped = ui_utf8_clamp(text, max_len, max_len);
    if (clamped == 0u) return false;
    char *msg = dup_utf8_slice(text, (uint64_t)clamped, 0u, (uint32_t)clamped);
    if (!msg) return false;
    bool sent = emit_atspi_signal(a->bus, "/org/a11y/atspi/accessible/root", "Announcement", msg, polite ? 1 : 2, 0);
    if (sent) dbus_connection_flush(a->bus);
    free(msg);
    return sent;
}

void ui_linux_a11y_destroy(UiLinuxA11y *a) {
    if (!a) return;
    for (uint32_t i = 0; i < a->len; i++) {
        free(a->entries[i].label);
        free(a->entries[i].value);
    }
    free(a->entries);
    if (a->bus) dbus_connection_unref(a->bus);
    free(a);
}

#else
UiLinuxA11y *ui_linux_a11y_create(const char *title) {
    (void)title;
    errno = ENOSYS;
    return NULL;
}

bool ui_linux_a11y_update(
    UiLinuxA11y *a,
    const UiA11yNode *nodes, uint64_t node_count,
    const uint64_t *removed, uint64_t removed_count,
    const uint8_t *text_bytes, uint64_t text_len,
    uint64_t focus_id, bool focus_changed
) {
    (void)a; (void)nodes; (void)node_count; (void)removed; (void)removed_count;
    (void)text_bytes; (void)text_len; (void)focus_id; (void)focus_changed;
    errno = ENOSYS;
    return false;
}

bool ui_linux_a11y_announce(UiLinuxA11y *a, const uint8_t *text, uint64_t text_len, bool polite) {
    (void)a; (void)text; (void)text_len; (void)polite;
    errno = ENOSYS;
    return false;
}

void ui_linux_a11y_destroy(UiLinuxA11y *a) {
    (void)a;
}
#endif
