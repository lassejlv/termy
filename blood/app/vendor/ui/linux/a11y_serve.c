// Answers what a screen reader asks: AT-SPI's interfaces over the trees of a11y_tree.c, the same
// ones and the same answers as accesskit_unix. Included by a11y_linux.c; on the thread of the bus.

#define ROOT_PATH "/org/a11y/atspi/accessible/root"
#define NODE_PATH "/org/a11y/atspi/accessible/"
#define CACHE_PATH "/org/a11y/atspi/cache"
#define NULL_PATH "/org/a11y/atspi/null"
#define IFACE "org.a11y.atspi."
#define PATH_CAP 80u

// What an object is: the app (window NULL), or an element of a window.
typedef struct { UiLinuxA11y *win; const Node *node; } Object;

typedef DBusMessageIter Iter;

static void put(Iter *it, int type, const void *v) { (void)dbus_message_iter_append_basic(it, type, v); }
static void put_str(Iter *it, const char *s) { put(it, DBUS_TYPE_STRING, &s); }
static void put_i32(Iter *it, int32_t v) { dbus_int32_t n = v; put(it, DBUS_TYPE_INT32, &n); }
static void put_u32(Iter *it, uint32_t v) { dbus_uint32_t n = v; put(it, DBUS_TYPE_UINT32, &n); }
static void put_bool(Iter *it, bool v) { dbus_bool_t n = v; put(it, DBUS_TYPE_BOOLEAN, &n); }

static void node_path(char out[PATH_CAP], const UiLinuxA11y *w, uint64_t id) {
    snprintf(out, PATH_CAP, NODE_PATH "%u/%llu", w->number, (unsigned long long)id);
}

static void put_ref(Iter *it, const char *bus, const char *path) {
    Iter in;
    (void)dbus_message_iter_open_container(it, DBUS_TYPE_STRUCT, NULL, &in);
    put_str(&in, bus);
    put(&in, DBUS_TYPE_OBJECT_PATH, &path);
    (void)dbus_message_iter_close_container(it, &in);
}

static void put_node(Iter *it, const UiLinuxA11y *w, const Node *n) {
    char path[PATH_CAP];
    if (!n) { put_ref(it, "", NULL_PATH); return; }
    node_path(path, w, n->id);
    put_ref(it, g_bus.name, path);
}

static void put_app(Iter *it) { put_ref(it, g_bus.name, ROOT_PATH); }
static void put_desktop(Iter *it) { put_ref(it, g_bus.desktop, g_bus.desktop[0] ? g_bus.desktop_path : NULL_PATH); }
static void put_parent(Iter *it, Object o) {
    if (!o.win) put_desktop(it);
    else if (o.node->parent < 0) put_app(it);
    else put_node(it, o.win, &o.win->tree.nodes[o.node->parent]);
}

static uint32_t window_count(void) {
    uint32_t n = 0u;
    for (UiLinuxA11y *w = g_bus.windows; w; w = w->next) if (w->served) n++;
    return n;
}

static int32_t window_index(const UiLinuxA11y *of) {
    int32_t i = 0;
    for (UiLinuxA11y *w = g_bus.windows; w && w != of; w = w->next) if (w->served) i++;
    return i;
}

static UiLinuxA11y *window_at(int32_t at) {
    for (UiLinuxA11y *w = g_bus.windows; w; w = w->next) if (w->served && at-- == 0) return w;
    return NULL;
}

static int32_t child_count(Object o) { return o.win ? o.node->children : (int32_t)window_count(); }
static int32_t index_of(Object o) { return !o.win ? -1 : (o.node->parent < 0 ? window_index(o.win) : o.node->index); }
static const char *name_of(Object o) { return o.win ? o.node->name : program_name(); }
static uint32_t role_number(Object o) { return o.win ? o.node->role : ROLE_APPLICATION; }

static void put_child(Iter *it, Object o, int32_t at) {
    if (!o.win) {
        UiLinuxA11y *w = window_at(at);
        put_node(it, w, w ? &w->tree.nodes[0] : NULL);
        return;
    }
    int32_t c = at < 0 ? -1 : o.node->first;
    while (c >= 0 && at-- > 0) c = o.win->tree.nodes[c].next;
    put_node(it, o.win, c >= 0 ? &o.win->tree.nodes[c] : NULL);
}

static void put_interfaces(Iter *it, Object o) {
    Iter all;
    (void)dbus_message_iter_open_container(it, DBUS_TYPE_ARRAY, "s", &all);
    put_str(&all, IFACE "Accessible");
    if (!o.win) {
        put_str(&all, IFACE "Application");
    } else {
        if (is_clickable(o.node)) put_str(&all, IFACE "Action");
        put_str(&all, IFACE "Component");
        if (o.node->has_text && o.node->role == ROLE_ENTRY) put_str(&all, IFACE "EditableText");
        if (o.node->has_text) put_str(&all, IFACE "Text");
    }
    (void)dbus_message_iter_close_container(it, &all);
}

static void put_states(Iter *it, Object o) {
    uint64_t s = o.win ? o.node->states : 0u;
    Iter all;
    (void)dbus_message_iter_open_container(it, DBUS_TYPE_ARRAY, "u", &all);
    put_u32(&all, (uint32_t)s);
    put_u32(&all, (uint32_t)(s >> 32));
    (void)dbus_message_iter_close_container(it, &all);
}

// 'hint' is all there may be to say: an empty field's placeholder.
static void put_attributes(Iter *it, const char *hint) {
    Iter all, entry;
    (void)dbus_message_iter_open_container(it, DBUS_TYPE_ARRAY, "{ss}", &all);
    if (hint[0]) {
        (void)dbus_message_iter_open_container(&all, DBUS_TYPE_DICT_ENTRY, NULL, &entry);
        put_str(&entry, "placeholder-text");
        put_str(&entry, hint);
        (void)dbus_message_iter_close_container(&all, &entry);
    }
    (void)dbus_message_iter_close_container(it, &all);
}

static void put_box(Iter *it, const Box *b) {
    Iter in;
    (void)dbus_message_iter_open_container(it, DBUS_TYPE_STRUCT, NULL, &in);
    put_i32(&in, b ? (int32_t)b->x : -1);
    put_i32(&in, b ? (int32_t)b->y : -1);
    put_i32(&in, b ? (int32_t)b->w : -1);
    put_i32(&in, b ? (int32_t)b->h : -1);
    (void)dbus_message_iter_close_container(it, &in);
}

#define CACHE_ITEM "((so)(so)(so)iiassusau)"

static void put_cache_item(Iter *it, Object o) {
    Iter in;
    (void)dbus_message_iter_open_container(it, DBUS_TYPE_STRUCT, NULL, &in);
    if (o.win) put_node(&in, o.win, o.node);
    else put_app(&in);
    put_app(&in);
    put_parent(&in, o);
    put_i32(&in, index_of(o));
    put_i32(&in, child_count(o));
    put_interfaces(&in, o);
    put_str(&in, name_of(o));
    put_u32(&in, role_number(o));
    put_str(&in, "");
    put_states(&in, o);
    (void)dbus_message_iter_close_container(it, &in);
}

static void put_cache(Iter *it) {
    Iter all;
    (void)dbus_message_iter_open_container(it, DBUS_TYPE_ARRAY, CACHE_ITEM, &all);
    put_cache_item(&all, (Object){ 0 });
    for (UiLinuxA11y *w = g_bus.windows; w; w = w->next) {
        for (uint32_t i = 0u; w->served && i < w->tree.len; i++) put_cache_item(&all, (Object){ w, &w->tree.nodes[i] });
    }
    (void)dbus_message_iter_close_container(it, &all);
}

static bool find_object(const char *path, Object *out) {
    *out = (Object){ 0 };
    if (strcmp(path, ROOT_PATH) == 0) return true;
    unsigned number;
    unsigned long long id;
    int used = 0;
    if (sscanf(path, NODE_PATH "%u/%llu%n", &number, &id, &used) != 2 || path[used]) return false;
    for (UiLinuxA11y *w = g_bus.windows; w; w = w->next) {
        if (w->number != number || !w->served) continue;
        int32_t i = tree_find(&w->tree, id);
        if (i < 0) return false;
        *out = (Object){ w, &w->tree.nodes[i] };
        return true;
    }
    return false;
}

// --- Properties --------------------------------------------------------------------------------------

typedef void (*PutValue)(Iter *, Object);
typedef struct { const char *iface, *name, *type; PutValue put; } Property;

static void p_name(Iter *it, Object o) { put_str(it, name_of(o)); }
static void p_empty(Iter *it, Object o) { (void)o; put_str(it, ""); }
static void p_children(Iter *it, Object o) { put_i32(it, child_count(o)); }
static void p_key(Iter *it, Object o) { put_str(it, o.win ? o.node->key : ""); }
static void p_toolkit(Iter *it, Object o) { (void)o; put_str(it, "Blood"); }
static void p_atspi(Iter *it, Object o) { (void)o; put_str(it, "2.1"); }
static void p_id(Iter *it, Object o) { (void)o; put_i32(it, g_bus.app_id); }
static void p_actions(Iter *it, Object o) { (void)o; put_i32(it, 1); }
static void p_chars(Iter *it, Object o) { put_i32(it, (int32_t)o.node->chars); }
static void p_caret(Iter *it, Object o) { put_i32(it, o.node->caret); }

static const Property PROPERTIES[] = {
    { "Accessible", "Name", "s", p_name }, { "Accessible", "Description", "s", p_empty }, { "Accessible", "Parent", "(so)", put_parent },
    { "Accessible", "ChildCount", "i", p_children }, { "Accessible", "Locale", "s", p_empty }, { "Accessible", "AccessibleId", "s", p_key },
    { "Application", "ToolkitName", "s", p_toolkit }, { "Application", "Version", "s", p_empty }, { "Application", "AtspiVersion", "s", p_atspi },
    { "Application", "Id", "i", p_id }, { "Action", "NActions", "i", p_actions },
    { "Text", "CharacterCount", "i", p_chars }, { "Text", "CaretOffset", "i", p_caret },
};
#define PROPERTY_COUNT (sizeof(PROPERTIES) / sizeof(PROPERTIES[0]))

static bool has_interface(Object o, const char *name) {
    if (strcmp(name, "Accessible") == 0) return true;
    if (!o.win) return strcmp(name, "Application") == 0;
    if (strcmp(name, "Component") == 0) return true;
    if (strcmp(name, "Action") == 0) return is_clickable(o.node);
    if (strcmp(name, "Text") == 0) return o.node->has_text;
    return strcmp(name, "EditableText") == 0 && o.node->has_text && o.node->role == ROLE_ENTRY;
}

static void put_value(Iter *it, const Property *p, Object o) {
    Iter in;
    (void)dbus_message_iter_open_container(it, DBUS_TYPE_VARIANT, p->type, &in);
    p->put(&in, o);
    (void)dbus_message_iter_close_container(it, &in);
}

static const char *short_interface(const char *name) {
    size_t n = strlen(IFACE);
    return name && strncmp(name, IFACE, n) == 0 ? name + n : "";
}

typedef enum { ANSWERED, NO_METHOD, BAD_ARGS, NOT_SUPPORTED } Answer;

static Answer properties(DBusMessage *m, Iter *out, Object o) {
    const char *member = dbus_message_get_member(m), *iface = NULL, *name = NULL;
    if (strcmp(member, "GetAll") == 0) {
        if (!dbus_message_get_args(m, NULL, DBUS_TYPE_STRING, &iface, DBUS_TYPE_INVALID)) return BAD_ARGS;
        iface = short_interface(iface);
        Iter all, entry;
        (void)dbus_message_iter_open_container(out, DBUS_TYPE_ARRAY, "{sv}", &all);
        for (size_t i = 0u; i < PROPERTY_COUNT; i++) {
            const Property *p = &PROPERTIES[i];
            if (strcmp(p->iface, iface) != 0 || !has_interface(o, iface)) continue;
            (void)dbus_message_iter_open_container(&all, DBUS_TYPE_DICT_ENTRY, NULL, &entry);
            put_str(&entry, p->name);
            put_value(&entry, p, o);
            (void)dbus_message_iter_close_container(&all, &entry);
        }
        (void)dbus_message_iter_close_container(out, &all);
        return ANSWERED;
    }
    Iter in;
    if (!dbus_message_iter_init(m, &in) || dbus_message_iter_get_arg_type(&in) != DBUS_TYPE_STRING) return BAD_ARGS;
    dbus_message_iter_get_basic(&in, &iface);
    if (!dbus_message_iter_next(&in) || dbus_message_iter_get_arg_type(&in) != DBUS_TYPE_STRING) return BAD_ARGS;
    dbus_message_iter_get_basic(&in, &name);
    iface = short_interface(iface);
    if (!has_interface(o, iface)) return BAD_ARGS;
    if (strcmp(member, "Set") == 0) {
        // The registry numbers the apps it lists.
        if (strcmp(iface, "Application") != 0 || strcmp(name, "Id") != 0 || !dbus_message_iter_next(&in)) return NOT_SUPPORTED;
        Iter v;
        if (dbus_message_iter_get_arg_type(&in) != DBUS_TYPE_VARIANT) return BAD_ARGS;
        dbus_message_iter_recurse(&in, &v);
        if (dbus_message_iter_get_arg_type(&v) != DBUS_TYPE_INT32) return BAD_ARGS;
        dbus_message_iter_get_basic(&v, &g_bus.app_id);
        return ANSWERED;
    }
    if (strcmp(member, "Get") != 0) return NO_METHOD;
    for (size_t i = 0u; i < PROPERTY_COUNT; i++) {
        if (strcmp(PROPERTIES[i].iface, iface) == 0 && strcmp(PROPERTIES[i].name, name) == 0) {
            put_value(out, &PROPERTIES[i], o);
            return ANSWERED;
        }
    }
    return BAD_ARGS;
}

// --- Methods -----------------------------------------------------------------------------------------

#define ARGS(...) dbus_message_get_args(m, NULL, __VA_ARGS__, DBUS_TYPE_INVALID)
#define IS(name) (strcmp(member, name) == 0)

static Answer accessible(DBusMessage *m, const char *member, Iter *out, Object o) {
    Iter all;
    if (IS("GetChildAtIndex")) {
        dbus_int32_t at;
        if (!ARGS(DBUS_TYPE_INT32, &at) || at < 0) return BAD_ARGS;
        put_child(out, o, at);
    } else if (IS("GetChildren")) {
        (void)dbus_message_iter_open_container(out, DBUS_TYPE_ARRAY, "(so)", &all);
        if (o.win) for (int32_t c = o.node->first; c >= 0; c = o.win->tree.nodes[c].next) put_node(&all, o.win, &o.win->tree.nodes[c]);
        else for (UiLinuxA11y *w = g_bus.windows; w; w = w->next) if (w->served) put_node(&all, w, &w->tree.nodes[0]);
        (void)dbus_message_iter_close_container(out, &all);
    } else if (IS("GetIndexInParent")) {
        put_i32(out, index_of(o));
    } else if (IS("GetRelationSet")) {
        (void)dbus_message_iter_open_container(out, DBUS_TYPE_ARRAY, "(ua(so))", &all);
        (void)dbus_message_iter_close_container(out, &all);
    } else if (IS("GetRole")) {
        put_u32(out, role_number(o));
    } else if (IS("GetLocalizedRoleName") && o.win) {
        put_str(out, "");
    } else if (IS("GetState")) {
        put_states(out, o);
    } else if (IS("GetAttributes") && o.win) {
        put_attributes(out, o.node->hint);
    } else if (IS("GetApplication")) {
        put_app(out);
    } else if (IS("GetInterfaces")) {
        put_interfaces(out, o);
    } else {
        return NO_METHOD;
    }
    return ANSWERED;
}

// Coordinates are of the screen (0), the window (1) or the parent (2).
static void origin(Object o, uint32_t coords, const Node *parent, double *x, double *y) {
    *x = coords == 0u ? o.win->frame.x : 0.0;
    *y = coords == 0u ? o.win->frame.y : 0.0;
    if (coords == 2u) {
        *x = parent ? -parent->x : o.win->frame.x;
        *y = parent ? -parent->y : o.win->frame.y;
    }
}

static const Node *parent_of(Object o) { return o.node->parent < 0 ? NULL : &o.win->tree.nodes[o.node->parent]; }

static Box node_box(Object o, uint32_t coords) {
    double x, y;
    origin(o, coords, parent_of(o), &x, &y);
    return (Box){ o.node->x + x, o.node->y + y, o.node->w, o.node->h };
}

// A press by the reader, on the app's thread: the button's own message, a click for a button that
// takes the pointer itself, the keyboard for a field.
static void press(Object o) {
    const Node *n = o.node;
    if (n->role == ROLE_ENTRY) g_hooks.edit(o.win->host, n->key, NULL, n->anchor < 0 ? 0 : n->anchor, n->caret < 0 ? 0 : n->caret);
    else if (n->flags & UI_A11Y_FLAG_BY_POINTER) g_hooks.click(o.win->host, (n->x + n->w / 2.0) / n->px, (n->y + n->h / 2.0) / n->px);
    else g_hooks.press(o.win->host, n->id);
}

static Answer component(DBusMessage *m, const char *member, Iter *out, Object o) {
    dbus_int32_t x, y;
    dbus_uint32_t coords;
    if (IS("GetExtents") || IS("GetPosition")) {
        if (!ARGS(DBUS_TYPE_UINT32, &coords)) return BAD_ARGS;
        Box b = node_box(o, coords);
        if (IS("GetExtents")) { put_box(out, &b); return ANSWERED; }
        put_i32(out, (int32_t)b.x);
        put_i32(out, (int32_t)b.y);
    } else if (IS("GetSize")) {
        put_i32(out, (int32_t)o.node->w);
        put_i32(out, (int32_t)o.node->h);
    } else if (IS("Contains")) {
        if (!ARGS(DBUS_TYPE_INT32, &x, DBUS_TYPE_INT32, &y, DBUS_TYPE_UINT32, &coords)) return BAD_ARGS;
        Box b = node_box(o, coords);
        put_bool(out, x >= b.x && x < b.x + b.w && y >= b.y && y < b.y + b.h);
    } else if (IS("GetAccessibleAtPoint")) {
        if (!ARGS(DBUS_TYPE_INT32, &x, DBUS_TYPE_INT32, &y, DBUS_TYPE_UINT32, &coords)) return BAD_ARGS;
        double ox, oy;
        origin(o, coords, o.node, &ox, &oy);
        int32_t hit = node_at_point(&o.win->tree, (int32_t)(o.node - o.win->tree.nodes), x - ox, y - oy);
        put_node(out, o.win, hit >= 0 ? &o.win->tree.nodes[hit] : NULL);
    } else if (IS("GetLayer")) {
        put_u32(out, 3u); // ATSPI_LAYER_WIDGET, for the window too, as AccessKit says
    } else if (IS("GrabFocus")) {
        // Only a field can hold the keyboard; elsewhere it is the window's.
        if (o.node->role == ROLE_ENTRY) press(o);
        put_bool(out, o.node->role == ROLE_ENTRY);
    } else if (IS("ScrollTo") || IS("ScrollToPoint")) {
        put_bool(out, false); // nothing here scrolls by element
    } else {
        return NO_METHOD;
    }
    return ANSWERED;
}

static Answer action(DBusMessage *m, const char *member, Iter *out, Object o) {
    dbus_int32_t at = 0;
    if (IS("GetActions")) {
        Iter all, one;
        (void)dbus_message_iter_open_container(out, DBUS_TYPE_ARRAY, "(sss)", &all);
        (void)dbus_message_iter_open_container(&all, DBUS_TYPE_STRUCT, NULL, &one);
        put_str(&one, "click");
        put_str(&one, "");
        put_str(&one, "");
        (void)dbus_message_iter_close_container(&all, &one);
        (void)dbus_message_iter_close_container(out, &all);
        return ANSWERED;
    }
    if (!IS("GetName") && !IS("GetLocalizedName") && !IS("GetDescription") && !IS("GetKeyBinding") && !IS("DoAction")) return NO_METHOD;
    if (!ARGS(DBUS_TYPE_INT32, &at)) return BAD_ARGS;
    if (IS("DoAction")) {
        if (at == 0) press(o);
        put_bool(out, at == 0);
    } else {
        put_str(out, at == 0 && (IS("GetName") || IS("GetLocalizedName")) ? "click" : "");
    }
    return ANSWERED;
}

static void put_slice(Iter *it, const Node *n, uint32_t a, uint32_t b) {
    size_t len = n->at[b] - n->at[a];
    char *s = malloc(len + 1u);
    if (s) {
        memcpy(s, n->text + n->at[a], len);
        s[len] = '\0';
    }
    put_str(it, s ? s : "");
    free(s);
}

static bool select_text(Object o, int32_t from, int32_t to) {
    if (o.node->role != ROLE_ENTRY) return false;
    g_hooks.edit(o.win->host, o.node->key, NULL, from, to);
    return true;
}

static Answer text(DBusMessage *m, const char *member, Iter *out, Object o) {
    const Node *n = o.node;
    dbus_int32_t p = 0, q = 0, which = 0;
    dbus_uint32_t u = 0u;
    uint32_t a, b;
    bool selected = n->caret >= 0 && n->anchor >= 0 && n->caret != n->anchor;
    int32_t lo = n->caret < n->anchor ? n->caret : n->anchor, hi = n->caret < n->anchor ? n->anchor : n->caret;
    if (IS("GetText")) {
        if (!ARGS(DBUS_TYPE_INT32, &p, DBUS_TYPE_INT32, &q) || !offsets(n, p, q, &a, &b)) return BAD_ARGS;
        put_slice(out, n, a, b);
    } else if (IS("GetStringAtOffset")) {
        if (!ARGS(DBUS_TYPE_INT32, &p, DBUS_TYPE_UINT32, &u)) return BAD_ARGS;
        if (!stretch(n, p, u, &a, &b)) return u == BY_SENTENCE ? NOT_SUPPORTED : BAD_ARGS;
        put_slice(out, n, a, b);
        put_i32(out, (int32_t)a);
        put_i32(out, (int32_t)b);
    } else if (IS("GetNSelections")) {
        put_i32(out, selected ? 1 : 0);
    } else if (IS("GetSelection")) {
        if (!ARGS(DBUS_TYPE_INT32, &which)) return BAD_ARGS;
        put_i32(out, selected && which == 0 ? lo : -1);
        put_i32(out, selected && which == 0 ? hi : -1);
    } else if (IS("SetCaretOffset")) {
        if (!ARGS(DBUS_TYPE_INT32, &p) || p < 0 || (uint32_t)p > n->chars) return BAD_ARGS;
        put_bool(out, select_text(o, p, p));
    } else if (IS("AddSelection") || IS("SetSelection")) {
        bool ok = IS("AddSelection") ? ARGS(DBUS_TYPE_INT32, &p, DBUS_TYPE_INT32, &q) : ARGS(DBUS_TYPE_INT32, &which, DBUS_TYPE_INT32, &p, DBUS_TYPE_INT32, &q);
        if (!ok || !offsets(n, p, q, &a, &b)) return BAD_ARGS;
        put_bool(out, which == 0 && select_text(o, p, q == -1 ? (int32_t)n->chars : q));
    } else if (IS("RemoveSelection")) {
        if (!ARGS(DBUS_TYPE_INT32, &which)) return BAD_ARGS;
        put_bool(out, which == 0 && n->caret >= 0 && select_text(o, n->caret, n->caret));
    } else if (IS("GetCharacterExtents") || IS("GetRangeExtents")) {
        bool one = IS("GetCharacterExtents");
        if (!(one ? ARGS(DBUS_TYPE_INT32, &p, DBUS_TYPE_UINT32, &u) : ARGS(DBUS_TYPE_INT32, &p, DBUS_TYPE_INT32, &q, DBUS_TYPE_UINT32, &u))) return BAD_ARGS;
        bool found = one ? stretch(n, p, BY_CHAR, &a, &b) : offsets(n, p, q, &a, &b);
        if (!found) {
            if (one) return BAD_ARGS;
            for (int i = 0; i < 4; i++) put_i32(out, -1);
            return ANSWERED;
        }
        double x, y;
        origin(o, u, n, &x, &y);
        Box all = char_box(n, a);
        for (uint32_t c = a + 1u; c < b; c++) {
            Box at = char_box(n, c);
            double right = fmax(all.x + all.w, at.x + at.w), bottom = fmax(all.y + all.h, at.y + at.h);
            all = (Box){ fmin(all.x, at.x), fmin(all.y, at.y), 0.0, 0.0 };
            all.w = right - all.x;
            all.h = bottom - all.y;
        }
        put_i32(out, (int32_t)(all.x + x));
        put_i32(out, (int32_t)(all.y + y));
        put_i32(out, a < b ? (int32_t)all.w : 0);
        put_i32(out, (int32_t)all.h);
    } else if (IS("GetOffsetAtPoint")) {
        if (!ARGS(DBUS_TYPE_INT32, &p, DBUS_TYPE_INT32, &q, DBUS_TYPE_UINT32, &u)) return BAD_ARGS;
        double x, y;
        origin(o, u, n, &x, &y);
        put_i32(out, (int32_t)char_at_point(n, p - x, q - y));
    } else if (IS("GetAttributes") || IS("GetAttributeRun")) {
        put_attributes(out, "");
        put_i32(out, 0);
        put_i32(out, (int32_t)n->chars);
    } else if (IS("GetDefaultAttributes")) {
        put_attributes(out, "");
    } else if (IS("GetAttributeValue")) {
        put_str(out, "");
    } else if (IS("ScrollSubstringTo") || IS("ScrollSubstringToPoint")) {
        put_bool(out, false);
    } else {
        return NO_METHOD;
    }
    return ANSWERED;
}

static Answer answer(DBusMessage *m, Iter *out, Object o) {
    const char *iface = dbus_message_get_interface(m), *member = dbus_message_get_member(m);
    if (!iface) return NO_METHOD;
    if (strcmp(iface, DBUS_INTERFACE_PROPERTIES) == 0) return properties(m, out, o);
    iface = short_interface(iface);
    if (!has_interface(o, iface)) return NO_METHOD;
    if (strcmp(iface, "Accessible") == 0) return accessible(m, member, out, o);
    if (strcmp(iface, "Component") == 0) return component(m, member, out, o);
    if (strcmp(iface, "Action") == 0) return action(m, member, out, o);
    if (strcmp(iface, "Text") == 0) return text(m, member, out, o);
    if (strcmp(iface, "EditableText") == 0) {
        const char *words;
        if (strcmp(member, "SetTextContents") != 0) return NOT_SUPPORTED;
        if (!ARGS(DBUS_TYPE_STRING, &words)) return BAD_ARGS;
        g_hooks.edit(o.win->host, o.node->key, words, 0, 0);
        put_bool(out, true);
        return ANSWERED;
    }
    return NO_METHOD;
}

static DBusHandlerResult on_message(DBusConnection *bus, DBusMessage *m, void *arg) {
    (void)arg;
    if (dbus_message_get_type(m) != DBUS_MESSAGE_TYPE_METHOD_CALL) return DBUS_HANDLER_RESULT_NOT_YET_HANDLED;
    const char *path = dbus_message_get_path(m);
    DBusMessage *reply = dbus_message_new_method_return(m);
    if (!reply) return DBUS_HANDLER_RESULT_NEED_MEMORY;
    Iter out;
    dbus_message_iter_init_append(reply, &out);
    Answer did = NO_METHOD;
    Object o;
    const char *error = NULL;
    if (path && strcmp(path, CACHE_PATH) == 0) {
        if (dbus_message_is_method_call(m, IFACE "Cache", "GetItems")) {
            put_cache(&out);
            did = ANSWERED;
        }
    } else if (path && find_object(path, &o)) {
        did = answer(m, &out, o);
    } else {
        error = DBUS_ERROR_UNKNOWN_OBJECT;
    }
    if (did != ANSWERED && !error) error = did == NO_METHOD ? DBUS_ERROR_UNKNOWN_METHOD : (did == BAD_ARGS ? DBUS_ERROR_INVALID_ARGS : DBUS_ERROR_NOT_SUPPORTED);
    if (error) {
        dbus_message_unref(reply);
        reply = dbus_message_new_error(m, error, NULL);
    }
    if (reply && !dbus_message_get_no_reply(m)) (void)dbus_connection_send(bus, reply, NULL);
    if (reply) dbus_message_unref(reply);
    return DBUS_HANDLER_RESULT_HANDLED;
}
