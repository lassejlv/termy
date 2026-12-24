// Termy: what the desktop says over D-Bus and what it is told: light or dark and less transparency,
// from the XDG Settings portal, and the count and progress on the app's launcher icon
// (com.canonical.Unity.LauncherEntry). As Rune's portal_appearance.rs, linux_color_scheme.rs and
// taskbar/linux.rs. No call waits for the bus on the window's thread, but for the first answer.
// Included by shell_linux.c after its table of windows.

#include <dlfcn.h>
#if defined(__has_include)
#  if __has_include(<dbus/dbus.h>)
#    include <dbus/dbus.h>
#    define UI_LINUX_HAS_DBUS 1
UI_LINUX_DEP_LIB("dbus-1");
#  endif
#endif
#ifndef UI_LINUX_HAS_DBUS
#  define UI_LINUX_HAS_DBUS 0
#endif

// --- Light or dark, without the portal ---------------------------------------------------------

typedef enum { SCHEME_UNKNOWN = 0, SCHEME_LIGHT = 1, SCHEME_DARK = 2 } Scheme;

static bool span_is(const char *s, size_t n, const char *word) {
    return n == strlen(word) && strncasecmp(s, word, n) == 0;
}

static void trim(const char **s, size_t *n, const char *also) {
    while (*n > 0u && ((unsigned char)**s <= ' ' || strchr(also, **s))) { (*s)++; (*n)--; }
    while (*n > 0u && ((unsigned char)(*s)[*n - 1u] <= ' ' || strchr(also, (*s)[*n - 1u]))) (*n)--;
}

static bool gtk_theme_is_dark(const char *name, size_t n) {
    trim(&name, &n, "'\"");
    if (n >= 5u && (span_is(name + n - 5u, 5u, "-dark") || span_is(name + n - 5u, 5u, ":dark"))) return true;
    return span_is(name, n, "dark");
}

typedef struct { const char *at, *end, *section, *key, *value; size_t section_n, key_n, value_n; } Ini;

// The next "key=value" line of an ini file, and the section it is in.
static bool ini_next(Ini *f) {
    while (f->at < f->end) {
        const char *line = f->at, *stop = memchr(line, '\n', (size_t)(f->end - line));
        if (!stop) stop = f->end;
        f->at = stop < f->end ? stop + 1 : stop;
        size_t n = (size_t)(stop - line);
        trim(&line, &n, "");
        if (n == 0u || line[0] == '#' || line[0] == ';') continue;
        if (n >= 2u && line[0] == '[' && line[n - 1u] == ']') {
            f->section = line + 1;
            f->section_n = n - 2u;
            trim(&f->section, &f->section_n, "");
            continue;
        }
        const char *eq = memchr(line, '=', n);
        if (!eq) continue;
        f->key = line;
        f->key_n = (size_t)(eq - line);
        f->value = eq + 1;
        f->value_n = n - f->key_n - 1u;
        trim(&f->key, &f->key_n, "");
        trim(&f->value, &f->value_n, "");
        return true;
    }
    return false;
}

static Ini ini_of(const char *text) {
    size_t n = strlen(text);
    if (n >= 3u && memcmp(text, "\xEF\xBB\xBF", 3u) == 0) { text += 3; n -= 3u; }
    return (Ini){ .at = text, .end = text + n, .section = "" };
}

static Scheme gtk_ini_scheme(const char *text) {
    Scheme theme = SCHEME_UNKNOWN;
    for (Ini f = ini_of(text); ini_next(&f);) {
        if (!span_is(f.section, f.section_n, "Settings")) continue;
        if (span_is(f.key, f.key_n, "gtk-application-prefer-dark-theme")) {
            if (span_is(f.value, f.value_n, "1") || span_is(f.value, f.value_n, "true") || span_is(f.value, f.value_n, "yes")) return SCHEME_DARK;
            if (span_is(f.value, f.value_n, "0") || span_is(f.value, f.value_n, "false") || span_is(f.value, f.value_n, "no")) return SCHEME_LIGHT;
        } else if (span_is(f.key, f.key_n, "gtk-theme-name") && gtk_theme_is_dark(f.value, f.value_n)) {
            theme = SCHEME_DARK;
        }
    }
    return theme;
}

// KDE: how light the window background is, else what the color scheme's name says.
static Scheme kde_scheme(const char *text) {
    Scheme named = SCHEME_UNKNOWN;
    for (Ini f = ini_of(text); ini_next(&f);) {
        if (f.section_n == 13u && memcmp(f.section, "Colors:Window", 13u) == 0 && f.key_n == 16u && memcmp(f.key, "BackgroundNormal", 16u) == 0) {
            char v[32];
            unsigned r, g, b;
            int used = 0;
            snprintf(v, sizeof(v), "%.*s", (int)f.value_n, f.value);
            if (sscanf(v, "%3u , %3u , %3u %n", &r, &g, &b, &used) == 3 && v[used] == '\0' && r < 256u && g < 256u && b < 256u) {
                return 299u * r + 587u * g + 114u * b < 128000u ? SCHEME_DARK : SCHEME_LIGHT;
            }
        } else if (f.section_n == 7u && memcmp(f.section, "General", 7u) == 0 && f.key_n == 11u && memcmp(f.key, "ColorScheme", 11u) == 0) {
            for (size_t i = 0u; i < f.value_n; i++) {
                if (f.value_n - i >= 4u && strncasecmp(f.value + i, "dark", 4u) == 0) { named = SCHEME_DARK; break; }
                if (f.value_n - i >= 5u && strncasecmp(f.value + i, "light", 5u) == 0) named = SCHEME_LIGHT;
            }
        }
    }
    return named;
}

static bool kwin_blur_is_off(const char *text) {
    for (Ini f = ini_of(text); ini_next(&f);) {
        if (f.section_n == 7u && memcmp(f.section, "Plugins", 7u) == 0 && f.key_n == 11u && memcmp(f.key, "blurEnabled", 11u) == 0) {
            return span_is(f.value, f.value_n, "false") || span_is(f.value, f.value_n, "0");
        }
    }
    return false;
}

static Scheme gsettings_scheme(const char *scheme, const char *theme) {
    if (scheme) {
        size_t n = strlen(scheme);
        trim(&scheme, &n, "'\"");
        if (span_is(scheme, n, "prefer-dark")) return SCHEME_DARK;
        if (span_is(scheme, n, "prefer-light")) return SCHEME_LIGHT;
        if (span_is(scheme, n, "default")) return theme && gtk_theme_is_dark(theme, strlen(theme)) ? SCHEME_DARK : SCHEME_LIGHT;
    }
    return theme && gtk_theme_is_dark(theme, strlen(theme)) ? SCHEME_DARK : SCHEME_UNKNOWN;
}

// A file under the config folder, malloc'd and ended by a zero, or NULL.
static char *read_config(const char *name) {
    const char *dir = getenv("XDG_CONFIG_HOME"), *home = getenv("HOME");
    char path[4096];
    int n = dir && dir[0] ? snprintf(path, sizeof(path), "%s/%s", dir, name)
                          : (home && home[0] ? snprintf(path, sizeof(path), "%s/.config/%s", home, name) : -1);
    if (n < 0 || (size_t)n >= sizeof(path)) return NULL;
    FILE *f = fopen(path, "rbe");
    if (!f) return NULL;
    size_t cap = 1u << 20, len = 0u;
    char *text = malloc(cap + 1u);
    if (text) {
        len = fread(text, 1u, cap, f);
        text[len] = '\0';
    }
    fclose(f);
    return text;
}

static bool is_kde(void) {
    const char *at = getenv("XDG_CURRENT_DESKTOP");
    while (at && at[0]) {
        size_t n = strcspn(at, ":");
        if (span_is(at, n, "KDE")) return true;
        at += n + (at[n] == ':');
    }
    return false;
}

// A string setting through libgio, when that is installed; g_free ends it.
// The schema is looked up first: GLib aborts on settings without one.
static char *gnome_string(void *gio, const char *schema_id, const char *key) {
    void *(*source_default)(void) = (void *(*)(void))dlsym(gio, "g_settings_schema_source_get_default");
    void *(*lookup)(void *, const char *, int) = (void *(*)(void *, const char *, int))dlsym(gio, "g_settings_schema_source_lookup");
    int (*has_key)(void *, const char *) = (int (*)(void *, const char *))dlsym(gio, "g_settings_schema_has_key");
    void *(*new_full)(void *, void *, const char *) = (void *(*)(void *, void *, const char *))dlsym(gio, "g_settings_new_full");
    void (*schema_unref)(void *) = (void (*)(void *))dlsym(gio, "g_settings_schema_unref");
    char *(*get)(void *, const char *) = (char *(*)(void *, const char *))dlsym(gio, "g_settings_get_string");
    void (*unref)(void *) = (void (*)(void *))dlsym(gio, "g_object_unref");
    if (!source_default || !lookup || !has_key || !new_full || !schema_unref || !get || !unref) return NULL;
    void *source = source_default();
    void *schema = source ? lookup(source, schema_id, 1) : NULL;
    if (!schema) return NULL;
    void *settings = has_key(schema, key) ? new_full(schema, NULL, NULL) : NULL;
    schema_unref(schema);
    if (!settings) return NULL;
    char *value = get(settings, key);
    unref(settings);
    return value;
}

static Scheme gnome_scheme(void) {
    // Stays loaded: GLib keeps threads of its own.
    void *gio = dlopen("libgio-2.0.so.0", RTLD_NOW | RTLD_LOCAL);
    void (*release)(void *) = gio ? (void (*)(void *))dlsym(gio, "g_free") : NULL;
    if (!release) return SCHEME_UNKNOWN;
    char *scheme = gnome_string(gio, "org.gnome.desktop.interface", "color-scheme"), *theme = gnome_string(gio, "org.gnome.desktop.interface", "gtk-theme");
    Scheme found = gsettings_scheme(scheme, theme);
    release(scheme);
    release(theme);
    return found;
}

static Scheme config_scheme(Scheme (*parse)(const char *), const char *name) {
    char *text = read_config(name);
    Scheme found = text ? parse(text) : SCHEME_UNKNOWN;
    free(text);
    return found;
}

static Scheme fallback_scheme(void) {
    bool kde = is_kde();
    Scheme found = kde ? config_scheme(kde_scheme, "kdeglobals") : gnome_scheme();
    if (found == SCHEME_UNKNOWN) found = config_scheme(gtk_ini_scheme, "gtk-4.0/settings.ini");
    if (found == SCHEME_UNKNOWN) found = config_scheme(gtk_ini_scheme, "gtk-3.0/settings.ini");
    if (found == SCHEME_UNKNOWN && !kde) found = config_scheme(kde_scheme, "kdeglobals");
    return found;
}

static bool fallback_opaque(void) {
    char *text = is_kde() ? read_config("kwinrc") : NULL;
    bool off = text && kwin_blur_is_off(text);
    free(text);
    return off;
}

// --- Where the desktop puts a window's buttons ---------------------------------------------------

// As linux.rs of Rune's titlebar: the buttons from the titlebar's middle outward (1 minimize,
// 2 maximize, 3 close, 0 none), all at one side, the one that has close.
typedef struct { uint8_t buttons[3]; bool leading; } ButtonLayout;
typedef struct { uint8_t at[2][3]; uint8_t n[2]; } ButtonSides;

static void add_button(ButtonSides *b, int side, uint8_t button) {
    for (int k = 0; k < 2; k++) for (uint8_t i = 0u; i < b->n[k]; i++) if (b->at[k][i] == button) return;
    if (button != 0u) b->at[side][b->n[side]++] = button;
}

static uint8_t button_named(const char *s, size_t n) {
    trim(&s, &n, "'\"");
    if (n == 8u && memcmp(s, "minimize", 8u) == 0) return 1u;
    if (n == 8u && memcmp(s, "maximize", 8u) == 0) return 2u;
    return n == 5u && memcmp(s, "close", 5u) == 0 ? 3u : 0u;
}

static ButtonLayout layout_of(const ButtonSides *b) {
    bool close[2] = { false, false };
    for (int k = 0; k < 2; k++) for (uint8_t i = 0u; i < b->n[k]; i++) close[k] |= b->at[k][i] == 3u;
    ButtonLayout out = { .leading = close[0] || (!close[1] && b->n[0] > b->n[1]) };
    int side = out.leading ? 0 : 1;
    // The left side reads from the window's edge inward.
    for (uint8_t i = 0u; i < b->n[side]; i++) out.buttons[i] = b->at[side][out.leading ? b->n[side] - 1u - i : i];
    return out;
}

// GTK's list: the left side's names, a colon, the right side's ("appmenu:close").
static ButtonLayout parse_layout(const char *s, size_t len) {
    ButtonSides b = { 0 };
    int side = 0;
    for (size_t at = 0u, i = 0u; i <= len; i++) {
        if (i < len && s[i] != ',' && s[i] != ':') continue;
        add_button(&b, side, button_named(s + at, i - at));
        if (i < len && s[i] == ':') side = 1;
        at = i + 1u;
    }
    return layout_of(&b);
}

static bool gtk_ini_layout(const char *text, ButtonLayout *out) {
    bool found = false;
    for (Ini f = ini_of(text); ini_next(&f);) {
        if (!span_is(f.section, f.section_n, "Settings") || !span_is(f.key, f.key_n, "gtk-decoration-layout")) continue;
        *out = parse_layout(f.value, f.value_n);
        found = true;
    }
    return found;
}

// KWin's letters: I minimize, A maximize, X close. A key at its default is left out.
static bool kwin_layout(const char *text, ButtonLayout *out) {
    const char *side[2] = { "", "HIAX" };
    size_t n[2] = { 0u, 4u };
    bool found = false;
    for (Ini f = ini_of(text); ini_next(&f);) {
        if (!span_is(f.section, f.section_n, "org.kde.kdecoration2")) continue;
        int k = span_is(f.key, f.key_n, "ButtonsOnLeft") ? 0 : (span_is(f.key, f.key_n, "ButtonsOnRight") ? 1 : -1);
        if (k < 0) continue;
        side[k] = f.value;
        n[k] = f.value_n;
        found = true;
    }
    ButtonSides b = { 0 };
    for (int k = 0; k < 2; k++) for (size_t i = 0u; i < n[k]; i++) {
        add_button(&b, k, side[k][i] == 'I' ? 1u : (side[k][i] == 'A' ? 2u : (side[k][i] == 'X' ? 3u : 0u)));
    }
    if (found) *out = layout_of(&b);
    return found;
}

static bool config_layout(bool (*parse)(const char *, ButtonLayout *), const char *name, ButtonLayout *out) {
    char *text = read_config(name);
    bool found = text && parse(text, out);
    free(text);
    return found;
}

static bool gnome_layout(ButtonLayout *out) {
    void *gio = dlopen("libgio-2.0.so.0", RTLD_NOW | RTLD_LOCAL);
    void (*release)(void *) = gio ? (void (*)(void *))dlsym(gio, "g_free") : NULL;
    char *value = release ? gnome_string(gio, "org.gnome.desktop.wm.preferences", "button-layout") : NULL;
    if (!value) return false;
    *out = parse_layout(value, strlen(value));
    release(value);
    return true;
}

static bool fallback_layout(ButtonLayout *out) {
    bool kde = is_kde();
    return (kde ? config_layout(kwin_layout, "kwinrc", out) : gnome_layout(out)) || config_layout(gtk_ini_layout, "gtk-4.0/settings.ini", out) ||
           config_layout(gtk_ini_layout, "gtk-3.0/settings.ini", out) || (!kde && config_layout(kwin_layout, "kwinrc", out));
}

// --- The desktop's preferences -------------------------------------------------------------------

static struct {
    pthread_mutex_t mu;
    pthread_cond_t  answered;
    bool     started, answer;
    uint64_t start_ns;
    Scheme   scheme, told;
    bool     opaque;
    ButtonLayout layout;
} g_prefs = { .mu = PTHREAD_MUTEX_INITIALIZER, .answered = PTHREAD_COND_INITIALIZER, .layout = { .buttons = { 1u, 2u, 3u } } };

static ButtonLayout prefs_buttons(void) {
    pthread_mutex_lock(&g_prefs.mu);
    ButtonLayout layout = g_prefs.layout;
    pthread_mutex_unlock(&g_prefs.mu);
    return layout;
}

static void tell_windows(uint32_t kind, int32_t a) {
    uint64_t hosts[UI_MAX_WINDOWS];
    pthread_mutex_lock(&g_linux_slot_mu);
    memcpy(hosts, g_linux_slot_handle, sizeof(hosts));
    pthread_mutex_unlock(&g_linux_slot_mu);
    for (uint32_t i = 0u; i < UI_MAX_WINDOWS; i++) {
        BORROW_SHELL(s, hosts[i]);
        if (s && !s->dead) termy_note(s, kind, a, 0, NULL, 0u);
    }
}

// The window asks for its state again when it hears it moved.
static void prefs_store_layout(ButtonLayout layout) {
    pthread_mutex_lock(&g_prefs.mu);
    bool changed = memcmp(g_prefs.layout.buttons, layout.buttons, 3u) != 0 || g_prefs.layout.leading != layout.leading;
    g_prefs.layout = layout;
    pthread_mutex_unlock(&g_prefs.mu);
    if (changed) tell_windows(UI_NOTE_MOVED, 0);
}

// Keeps what is known now, and tells every window when it is not what it was.
static void prefs_store(Scheme scheme, bool opaque) {
    pthread_mutex_lock(&g_prefs.mu);
    bool changed = g_prefs.scheme != scheme || g_prefs.opaque != opaque;
    g_prefs.scheme = scheme;
    g_prefs.opaque = opaque;
    pthread_mutex_unlock(&g_prefs.mu);
    if (changed) tell_windows(UI_NOTE_APPEARANCE, scheme != SCHEME_LIGHT);
}

#if UI_LINUX_HAS_DBUS

#define PORTAL "org.freedesktop.portal.Desktop"
#define PORTAL_PATH "/org/freedesktop/portal/desktop"
#define PORTAL_SETTINGS "org.freedesktop.portal.Settings"
#define APPEARANCE "org.freedesktop.appearance"
#define WM_PREFERENCES "org.gnome.desktop.wm.preferences"

// What is inside a variant, or inside a variant of a variant, which is how the older Read answers.
static DBusMessageIter unwrapped(DBusMessageIter at) {
    while (dbus_message_iter_get_arg_type(&at) == DBUS_TYPE_VARIANT) {
        DBusMessageIter in;
        dbus_message_iter_recurse(&at, &in);
        at = in;
    }
    return at;
}

// GNOME's button-layout, a string, or the portal's own button-placement, two lists of names.
static bool variant_layout(DBusMessageIter *it, ButtonLayout *out) {
    DBusMessageIter at = unwrapped(*it), lists;
    if (dbus_message_iter_get_arg_type(&at) == DBUS_TYPE_STRING) {
        const char *text = NULL;
        dbus_message_iter_get_basic(&at, &text);
        *out = parse_layout(text, strlen(text));
        return true;
    }
    if (dbus_message_iter_get_arg_type(&at) != DBUS_TYPE_STRUCT) return false;
    dbus_message_iter_recurse(&at, &lists);
    ButtonSides b = { 0 };
    for (int side = 0; side < 2; side++, dbus_message_iter_next(&lists)) {
        if (dbus_message_iter_get_arg_type(&lists) != DBUS_TYPE_ARRAY || dbus_message_iter_get_element_type(&lists) != DBUS_TYPE_STRING) return false;
        DBusMessageIter names;
        for (dbus_message_iter_recurse(&lists, &names); dbus_message_iter_get_arg_type(&names) == DBUS_TYPE_STRING; dbus_message_iter_next(&names)) {
            const char *name = NULL;
            dbus_message_iter_get_basic(&names, &name);
            add_button(&b, side, button_named(name, strlen(name)));
        }
    }
    *out = layout_of(&b);
    return true;
}

static bool variant_u32(DBusMessageIter *it, uint32_t *out) {
    DBusMessageIter at = unwrapped(*it);
    if (dbus_message_iter_get_arg_type(&at) != DBUS_TYPE_UINT32) return false;
    dbus_uint32_t v = 0u;
    dbus_message_iter_get_basic(&at, &v);
    *out = v;
    return true;
}

typedef enum { READ_VALUE, READ_FAILED, READ_NO_PORTAL } PrefRead;

// Reads a u32, or a layout when 'layout' is given.
static PrefRead portal_read(DBusConnection *bus, const char *space, const char *key, uint32_t *out, ButtonLayout *layout) {
    static const char *const ways[2] = { "ReadOne", "Read" };
    bool missing = true;
    for (int i = 0; i < 2; i++) {
        DBusMessage *ask = dbus_message_new_method_call(PORTAL, PORTAL_PATH, PORTAL_SETTINGS, ways[i]);
        if (!ask) return READ_FAILED;
        DBusError err;
        dbus_error_init(&err);
        DBusMessage *reply = dbus_message_append_args(ask, DBUS_TYPE_STRING, &space, DBUS_TYPE_STRING, &key, DBUS_TYPE_INVALID)
            ? dbus_connection_send_with_reply_and_block(bus, ask, 10000, &err) : NULL;
        dbus_message_unref(ask);
        if (reply) {
            DBusMessageIter it;
            bool got = dbus_message_iter_init(reply, &it) && (layout ? variant_layout(&it, layout) : variant_u32(&it, out));
            dbus_message_unref(reply);
            return got ? READ_VALUE : READ_FAILED;
        }
        const char *name = err.name ? err.name : "";
        missing &= strstr(name, ".Error.Spawn.") || strstr(name, ".Error.ServiceUnknown") || strstr(name, ".Error.NameHasNoOwner")
            || strstr(name, ".Error.UnknownInterface") || strstr(name, ".Error.UnknownMethod") || strstr(name, ".Error.UnknownObject");
        dbus_error_free(&err);
    }
    return missing ? READ_NO_PORTAL : READ_FAILED;
}

// The session's bus, or NULL. Where the environment names none it is the one in the user's runtime
// folder, as for zbus: libdbus would start a bus of its own there.
DBusConnection *ui_linux_session_bus(void) {
    const char *named = getenv("DBUS_SESSION_BUS_ADDRESS"), *run = getenv("XDG_RUNTIME_DIR");
    char path[4096], address[4 * sizeof(path)];
    if (!dbus_threads_init_default()) return NULL;
    DBusConnection *bus = NULL;
    if (named && named[0]) {
        bus = dbus_bus_get_private(DBUS_BUS_SESSION, NULL);
    } else {
        int n = run && run[0] ? snprintf(path, sizeof(path), "%s/bus", run) : snprintf(path, sizeof(path), "/run/user/%u/bus", (unsigned)getuid());
        char *escaped = n > 0 && (size_t)n < sizeof(path) && access(path, F_OK) == 0 ? dbus_address_escape_value(path) : NULL;
        if (!escaped) return NULL;
        snprintf(address, sizeof(address), "unix:path=%s", escaped);
        dbus_free(escaped);
        bus = dbus_connection_open_private(address, NULL);
        if (bus && !dbus_bus_register(bus, NULL)) {
            dbus_connection_close(bus);
            dbus_connection_unref(bus);
            bus = NULL;
        }
    }
    if (bus) dbus_connection_set_exit_on_disconnect(bus, FALSE);
    return bus;
}

static void close_bus(DBusConnection *bus) {
    dbus_connection_close(bus);
    dbus_connection_unref(bus);
}

static void prefs_follow(DBusConnection *bus, bool placed) {
    while (dbus_connection_read_write(bus, -1)) {
        for (DBusMessage *m; (m = dbus_connection_pop_message(bus)) != NULL; dbus_message_unref(m)) {
            DBusMessageIter it;
            if (!dbus_message_is_signal(m, PORTAL_SETTINGS, "SettingChanged") || !dbus_message_has_signature(m, "ssv") || !dbus_message_iter_init(m, &it)) continue;
            const char *space = NULL, *key = NULL;
            uint32_t v = 0u;
            dbus_message_iter_get_basic(&it, &space);
            dbus_message_iter_next(&it);
            dbus_message_iter_get_basic(&it, &key);
            dbus_message_iter_next(&it);
            // The portal's own key for the buttons outranks GNOME's.
            bool own = strcmp(space, APPEARANCE) == 0 && strcmp(key, "button-placement") == 0;
            ButtonLayout layout;
            if ((own || (!placed && strcmp(space, WM_PREFERENCES) == 0 && strcmp(key, "button-layout") == 0)) && variant_layout(&it, &layout)) {
                placed |= own;
                prefs_store_layout(layout);
                continue;
            }
            if (strcmp(space, APPEARANCE) != 0 || !variant_u32(&it, &v)) continue;
            // Only this thread writes them.
            if (strcmp(key, "color-scheme") == 0) prefs_store(v == 1u ? SCHEME_DARK : SCHEME_LIGHT, g_prefs.opaque);
            else if (strcmp(key, "reduced-transparency") == 0) prefs_store(g_prefs.scheme, v == 1u);
        }
    }
}

#endif // UI_LINUX_HAS_DBUS

static void *prefs_run(void *arg) {
    (void)arg;
    Scheme scheme = SCHEME_UNKNOWN;
    bool opaque = false, has_opaque = false, placed = false, has_layout = false;
    ButtonLayout layout;
#if UI_LINUX_HAS_DBUS
    DBusConnection *bus = ui_linux_session_bus();
    if (bus) {
        // Asked for first, so a change between the read and the match is not lost.
        dbus_bus_add_match(bus, "type='signal',interface='" PORTAL_SETTINGS "',member='SettingChanged',path='" PORTAL_PATH "'", NULL);
        uint32_t v = 0u;
        PrefRead first = portal_read(bus, APPEARANCE, "color-scheme", &v, NULL);
        if (first == READ_VALUE) scheme = v == 1u ? SCHEME_DARK : SCHEME_LIGHT;
        if (first == READ_NO_PORTAL) {
            close_bus(bus);
            bus = NULL;
        } else {
            has_opaque = portal_read(bus, APPEARANCE, "reduced-transparency", &v, NULL) == READ_VALUE;
            opaque = has_opaque && v == 1u;
            placed = portal_read(bus, APPEARANCE, "button-placement", NULL, &layout) == READ_VALUE;
            has_layout = placed || portal_read(bus, WM_PREFERENCES, "button-layout", NULL, &layout) == READ_VALUE;
        }
    }
#endif
    if (scheme == SCHEME_UNKNOWN) scheme = fallback_scheme();
    if (!has_opaque) opaque = fallback_opaque();
    prefs_store(scheme, opaque);
    if (has_layout || fallback_layout(&layout)) prefs_store_layout(layout);
    pthread_mutex_lock(&g_prefs.mu);
    g_prefs.answer = true;
    pthread_cond_broadcast(&g_prefs.answered);
    pthread_mutex_unlock(&g_prefs.mu);
#if UI_LINUX_HAS_DBUS
    if (bus) {
        prefs_follow(bus, placed);
        close_bus(bus);
    }
#endif
    return NULL;
}

static bool detached_thread(void *(*run)(void *)) {
    pthread_t t;
    sigset_t all, had;
    sigfillset(&all);
    pthread_sigmask(SIG_SETMASK, &all, &had);
    bool ok = pthread_create(&t, NULL, run, NULL) == 0;
    pthread_sigmask(SIG_SETMASK, &had, NULL);
    if (ok) pthread_detach(t);
    return ok;
}

// Asks the desktop, once. A window's opening calls it, so the answer is there when the app asks.
static void prefs_begin(void) {
    pthread_mutex_lock(&g_prefs.mu);
    if (!g_prefs.started) {
        g_prefs.started = true;
        g_prefs.start_ns = mono_ns();
        g_prefs.answer = !detached_thread(prefs_run);
    }
    pthread_mutex_unlock(&g_prefs.mu);
}

// Waits for the first answer, until a tenth of a second after the question; a slower one arrives as
// a note.
static void prefs_wait(void) {
    prefs_begin();
    struct timespec until;
    clock_gettime(CLOCK_REALTIME, &until);
    pthread_mutex_lock(&g_prefs.mu);
    uint64_t spent = mono_ns() - g_prefs.start_ns;
    uint64_t left = spent < 100000000uLL ? 100000000uLL - spent : 0uLL;
    until.tv_nsec += (long)left;
    if (until.tv_nsec >= 1000000000L) { until.tv_nsec -= 1000000000L; until.tv_sec++; }
    while (!g_prefs.answer && left > 0uLL && pthread_cond_timedwait(&g_prefs.answered, &g_prefs.mu, &until) == 0) {}
    pthread_mutex_unlock(&g_prefs.mu);
}

uint64_t blood_ui_system_appearance(void) {
    prefs_wait();
    pthread_mutex_lock(&g_prefs.mu);
    Scheme scheme = g_prefs.scheme;
    g_prefs.told = scheme;
    pthread_mutex_unlock(&g_prefs.mu);
    return (uint64_t)scheme;
}

// The answer came after the app asked and before this window could be told.
static void prefs_catch_up(LinuxShell *s) {
    pthread_mutex_lock(&g_prefs.mu);
    Scheme scheme = g_prefs.scheme;
    bool late = g_prefs.answer && scheme != g_prefs.told;
    pthread_mutex_unlock(&g_prefs.mu);
    if (late) termy_note(s, UI_NOTE_APPEARANCE, scheme != SCHEME_LIGHT, 0, NULL, 0u);
}

uint64_t blood_ui_reduced_transparency(void) {
    prefs_wait();
    pthread_mutex_lock(&g_prefs.mu);
    uint64_t opaque = g_prefs.opaque ? 1u : 0u;
    pthread_mutex_unlock(&g_prefs.mu);
    return opaque;
}

// --- The launcher icon -----------------------------------------------------------------------------

typedef struct { uint64_t count; uint32_t state, percent; } Launcher;

static struct {
    pthread_mutex_t mu;
    pthread_cond_t  changed;
    bool     started;
    Launcher now, told;
} g_launcher = { .mu = PTHREAD_MUTEX_INITIALIZER, .changed = PTHREAD_COND_INITIALIZER };

static bool launcher_same(Launcher a, Launcher b) {
    return a.count == b.count && a.state == b.state && a.percent == b.percent;
}

#if UI_LINUX_HAS_DBUS

static bool put_prop(DBusMessageIter *dict, const char *key, int type, const void *value) {
    char sig[2] = { (char)type, '\0' };
    DBusMessageIter entry, var;
    return dbus_message_iter_open_container(dict, DBUS_TYPE_DICT_ENTRY, NULL, &entry)
        && dbus_message_iter_append_basic(&entry, DBUS_TYPE_STRING, &key)
        && dbus_message_iter_open_container(&entry, DBUS_TYPE_VARIANT, sig, &var)
        && dbus_message_iter_append_basic(&var, type, value)
        && dbus_message_iter_close_container(&entry, &var)
        && dbus_message_iter_close_container(dict, &entry);
}

static void launcher_tell(DBusConnection *bus, const char *id, Launcher l) {
    uint64_t hash = 0xcbf29ce484222325uLL;
    for (const char *c = id; *c; c++) hash = (hash ^ (uint8_t)*c) * 0x00000100000001b3uLL;
    char path[80], uri[192];
    snprintf(path, sizeof(path), "/com/canonical/unity/launcherentry/e%016llx", (unsigned long long)hash);
    snprintf(uri, sizeof(uri), "application://%s.desktop", id);
    const char *uri_p = uri;
    dbus_int64_t count = l.count > (uint64_t)INT64_MAX ? INT64_MAX : (dbus_int64_t)l.count;
    dbus_bool_t has_count = count > 0, has_progress = l.state != 0u, urgent = l.state == 4u;
    // There is no "busy" to say: an empty bar. Paused and failed ones are full.
    double progress = l.state == 1u ? (double)l.percent / 100.0 : (l.state >= 3u ? 1.0 : 0.0);
    DBusMessage *m = dbus_message_new_signal(path, "com.canonical.Unity.LauncherEntry", "Update");
    if (!m) return;
    DBusMessageIter it, dict;
    dbus_message_iter_init_append(m, &it);
    if (dbus_message_iter_append_basic(&it, DBUS_TYPE_STRING, &uri_p)
        && dbus_message_iter_open_container(&it, DBUS_TYPE_ARRAY, "{sv}", &dict)
        && put_prop(&dict, "count", DBUS_TYPE_INT64, &count)
        && put_prop(&dict, "count-visible", DBUS_TYPE_BOOLEAN, &has_count)
        && put_prop(&dict, "progress", DBUS_TYPE_DOUBLE, &progress)
        && put_prop(&dict, "progress-visible", DBUS_TYPE_BOOLEAN, &has_progress)
        && put_prop(&dict, "urgent", DBUS_TYPE_BOOLEAN, &urgent)
        && dbus_message_iter_close_container(&it, &dict)
        && dbus_connection_send(bus, m, NULL)) {
        dbus_connection_flush(bus);
    }
    dbus_message_unref(m);
}

static void *launcher_run(void *arg) {
    (void)arg;
    DBusConnection *bus = ui_linux_session_bus();
    if (!bus) return NULL; // 'started' stays set: without a session bus nobody listens
    for (;;) {
        pthread_mutex_lock(&g_launcher.mu);
        while (launcher_same(g_launcher.now, g_launcher.told)) pthread_cond_wait(&g_launcher.changed, &g_launcher.mu);
        Launcher l = g_launcher.now;
        g_launcher.told = l;
        pthread_mutex_unlock(&g_launcher.mu);
        // What the bus sent meanwhile is not for us; read, so it does not pile up.
        if (!dbus_connection_read_write(bus, 0)) break;
        for (DBusMessage *m; (m = dbus_connection_pop_message(bus)) != NULL;) dbus_message_unref(m);
        launcher_tell(bus, termy_app_id(), l);
    }
    close_bus(bus);
    return NULL;
}

#endif // UI_LINUX_HAS_DBUS

// One icon for all windows: their counts added up, and the progress that matters most.
static void launcher_update(void) {
#if UI_LINUX_HAS_DBUS
    if (!termy_app_id()) return;
    static const uint8_t rank[5] = { 0u, 1u, 2u, 3u, 4u };
    uint64_t hosts[UI_MAX_WINDOWS];
    pthread_mutex_lock(&g_linux_slot_mu);
    memcpy(hosts, g_linux_slot_handle, sizeof(hosts));
    pthread_mutex_unlock(&g_linux_slot_mu);
    Launcher all = { 0 };
    for (uint32_t i = 0u; i < UI_MAX_WINDOWS; i++) {
        BORROW_SHELL(s, hosts[i]);
        if (!s || s->dead) continue;
        all.count += s->bar_count;
        if (rank[s->bar_state] > rank[all.state]) { all.state = s->bar_state; all.percent = s->bar_percent; }
    }
    pthread_mutex_lock(&g_launcher.mu);
    g_launcher.now = all;
    if (!launcher_same(all, g_launcher.told)) {
        if (!g_launcher.started) g_launcher.started = detached_thread(launcher_run);
        pthread_cond_signal(&g_launcher.changed);
    }
    pthread_mutex_unlock(&g_launcher.mu);
#endif
}

uint64_t blood_ui_set_taskbar(uint64_t host, uint64_t state, uint64_t percent, uint64_t count, const uint8_t *description, uint64_t len) {
    (void)description; (void)len; // Windows reads it out
    if (state > 4u) return 0u;
    {
        BORROW_SHELL(s, host);
        if (!s || s->dead) return 0u;
        s->bar_state = (uint32_t)state;
        s->bar_percent = state == 1u ? (uint32_t)(percent > 100u ? 100u : percent) : 0u;
        s->bar_count = count > UINT32_MAX ? UINT32_MAX : (uint32_t)count;
    }
    launcher_update();
    return 1u;
}
