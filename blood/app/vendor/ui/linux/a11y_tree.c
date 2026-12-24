// The tree a screen reader is shown, built from one a11y_update of a window: AccessKit's rules for
// what is in it, what it is called and which states it has, as Rune's vendored accesskit_consumer
// and accesskit_atspi_common apply them. Included by a11y_linux.c; no D-Bus and no locks here.

// AT-SPI's numbers (atspi-constants.h).
enum { ROLE_DIALOG = 16, ROLE_FRAME = 23, ROLE_LABEL = 29, ROLE_LIST = 31, ROLE_LIST_ITEM = 32, ROLE_PANEL = 39, ROLE_BUTTON = 43,
       ROLE_STATUS_BAR = 54, ROLE_TABLE = 55, ROLE_TERMINAL = 60, ROLE_TOGGLE_BUTTON = 62, ROLE_APPLICATION = 75, ROLE_EMBEDDED = 78,
       ROLE_ENTRY = 79, ROLE_HEADING = 83 };
enum { ST_ACTIVE = 1, ST_EDITABLE = 7, ST_ENABLED = 8, ST_EXPANDED = 10, ST_FOCUSABLE = 11, ST_FOCUSED = 12, ST_PRESSED = 20,
       ST_SELECTABLE = 22, ST_SELECTED = 23, ST_SENSITIVE = 24, ST_SHOWING = 25, ST_SINGLE_LINE = 26, ST_VISIBLE = 30, ST_SELECTABLE_TEXT = 38 };
#define ST(n) (1uLL << (n))

// The two elements every window has beside the app's: the window, and the place announcements are
// read from.
#define FRAME_ID 0uLL
#define ANNOUNCER_ID 1uLL

typedef struct {
    uint64_t id;
    int32_t  parent;                  // place in the tree; -1 for the window
    int32_t  first, last, next;       // children, and the sibling after; -1 for none
    int32_t  index, children;         // place among its siblings, and how many children
    uint32_t role;
    uint64_t states;
    uint8_t  kind, flags;             // UI_A11Y_ROLE_*, UI_A11Y_FLAG_*
    bool     has_text;
    double   x, y, w, h;              // in the window, device pixels
    double   px;                      // device pixels a point is
    const char *key, *name, *text, *hint; // hint: an empty field's placeholder
    const uint32_t *at;               // where each character of 'text' starts, and its end
    const uint8_t  *places;           // 8 bytes each: put_place in access.blood
    uint32_t chars;
    int32_t  caret, anchor;
    double   line_h;
} Node;

typedef struct {
    Node    *nodes;
    uint32_t len;
    int32_t  focus;                   // the node the keyboard is in
    char    *mem;
} Tree;

typedef struct { char title[256]; bool focused; double w, h, x, y, px; } Frame;

static void tree_free(Tree *t) {
    free(t->nodes);
    free(t->mem);
    *t = (Tree){ 0 };
}

static int32_t tree_find(const Tree *t, uint64_t id) {
    for (uint32_t i = 0u; i < t->len; i++) if (t->nodes[i].id == id) return (int32_t)i;
    return -1;
}

static bool is_button(const Node *n) { return n->role == ROLE_BUTTON || n->role == ROLE_TOGGLE_BUTTON; }
static bool is_clickable(const Node *n) { return is_button(n) || n->role == ROLE_ENTRY; }

static uint32_t role_of(uint8_t kind) {
    switch (kind) {
        case UI_A11Y_ROLE_GRID:       return ROLE_TABLE;
        case UI_A11Y_ROLE_LIST:       return ROLE_LIST;
        case UI_A11Y_ROLE_LIST_ITEM:  return ROLE_LIST_ITEM;
        case UI_A11Y_ROLE_HEADING:    return ROLE_HEADING;
        case UI_A11Y_ROLE_LABEL:      return ROLE_LABEL;
        case UI_A11Y_ROLE_BUTTON:     return ROLE_BUTTON;
        case UI_A11Y_ROLE_TEXT_FIELD: return ROLE_ENTRY;
        case UI_A11Y_ROLE_SWITCH:     return ROLE_TOGGLE_BUTTON;
        case UI_A11Y_ROLE_DIALOG:     return ROLE_DIALOG;
        case UI_A11Y_ROLE_EMBED:      return ROLE_EMBEDDED;
        case UI_A11Y_ROLE_TERMINAL:   return ROLE_TERMINAL;
        default:                      return ROLE_PANEL;
    }
}

// Copies a slice as a string D-Bus takes: libdbus ends the process over one that is not UTF-8.
static const char *copy_text(char **mem, const uint8_t *bytes, uint64_t total, uint32_t at, uint32_t len) {
    if (!bytes || len == 0u || (uint64_t)at + len > total) return "";
    const uint8_t *p = bytes + at, *nul = memchr(p, 0, len);
    size_t n = nul ? (size_t)(nul - p) : len;
    char *out = *mem;
    memcpy(out, p, n);
    out[n] = '\0';
    if (!dbus_validate_utf8(out, NULL)) out[ui_utf8_clamp((const uint8_t *)out, n, n)] = '\0';
    *mem += strlen(out) + 1u;
    return out;
}

static bool blank(const char *s) { return s[strspn(s, " \t\r\n")] == '\0'; }

// Whether the button above has said it already: a text its name holds, or a part with no name.
static bool repeats(const Node *above, uint32_t role, const char *name) {
    if (!is_button(above) || blank(above->name)) return false;
    if (role != ROLE_LABEL && role != ROLE_PANEL) return false;
    if (blank(name)) return role == ROLE_PANEL;
    char words[512];
    name += strspn(name, " \t\r\n");
    size_t n = strlen(name);
    while (n > 0u && strchr(" \t\r\n", name[n - 1u])) n--;
    if (n >= sizeof(words)) return false;
    memcpy(words, name, n);
    words[n] = '\0';
    return strstr(above->name, words) != NULL;
}

static uint32_t add_node(Tree *t, Node n) {
    uint32_t i = t->len++;
    n.first = n.last = n.next = -1;
    if (n.parent >= 0) {
        Node *up = &t->nodes[n.parent];
        n.index = up->children++;
        if (up->last >= 0) t->nodes[up->last].next = (int32_t)i;
        else up->first = (int32_t)i;
        up->last = (int32_t)i;
    }
    t->nodes[i] = n;
    return i;
}

static void find_characters(Node *n, char **mem, const UiA11yNode *from, const uint8_t *bytes, uint64_t total) {
    *mem = (char *)(((uintptr_t)*mem + 3u) & ~(uintptr_t)3u);
    uint32_t *at = (uint32_t *)(void *)*mem, chars = 0u, i = 0u;
    for (; n->text[i]; i++) if (((uint8_t)n->text[i] & 0xC0u) != 0x80u) at[chars++] = i;
    at[chars] = i;
    *mem += (chars + 1u) * sizeof(*at);
    n->at = at;
    n->chars = chars;
    n->has_text = from->line_h > 0.0f && !n->hint[0]; // a placeholder is no text, as in AccessKit
    n->line_h = (double)from->line_h * n->px;
    n->caret = from->caret > (int32_t)chars ? (int32_t)chars : from->caret;
    n->anchor = from->anchor > (int32_t)chars ? (int32_t)chars : from->anchor;
    if ((uint64_t)from->places_at + from->places_len <= total && from->places_len >= chars * 8u) {
        memcpy(*mem, bytes + from->places_at, chars * 8u);
        n->places = (const uint8_t *)*mem;
        *mem += chars * 8u;
    }
}

static void set_states(Tree *t, const Frame *f) {
    for (uint32_t i = 0u; i < t->len; i++) {
        Node *n = &t->nodes[i];
        bool here = t->focus == (int32_t)i;
        uint64_t s = ST(ST_VISIBLE) | ST(ST_SHOWING);
        if (!(n->flags & UI_A11Y_FLAG_DISABLED)) s |= ST(ST_ENABLED) | ST(ST_SENSITIVE);
        if (i == 0u && f->focused) s |= ST(ST_ACTIVE);
        if (n->role == ROLE_ENTRY) {
            s |= ST(ST_FOCUSABLE) | ST(ST_SELECTABLE_TEXT) | ST(ST_SINGLE_LINE);
            if (!(n->flags & UI_A11Y_FLAG_READ_ONLY)) s |= ST(ST_EDITABLE);
        }
        if (here) s |= ST(ST_FOCUSABLE) | (f->focused ? ST(ST_FOCUSED) : 0u);
        if (n->role == ROLE_TOGGLE_BUTTON && (n->flags & UI_A11Y_FLAG_CHECKED)) s |= ST(ST_PRESSED);
        if (n->flags & UI_A11Y_FLAG_EXPANDED) s |= ST(ST_EXPANDED);
        if (n->flags & (UI_A11Y_FLAG_SELECTABLE | UI_A11Y_FLAG_SELECTED)) s |= ST(ST_SELECTABLE);
        if (n->flags & UI_A11Y_FLAG_SELECTED) s |= ST(ST_SELECTED);
        n->states = s;
    }
}

// Builds the tree of a window from its nodes, which come in the order they are drawn, each after its
// parent. A box with neither a key nor a name is left out, its children joining its parent.
static bool tree_build(Tree *out, const UiA11yNode *from, uint64_t count, const uint8_t *bytes, uint64_t total, const Frame *f, const char *said) {
    typedef struct { uint64_t id; int32_t shown; double x, y; } Open;
    size_t need = strlen(f->title) + strlen(said) + 16u;
    for (uint64_t i = 0u; i < count; i++) need += (size_t)from[i].key_len + from[i].label_len + from[i].value_len * 5u + from[i].places_len + from[i].hint_len + 32u;
    Tree t = { .nodes = calloc((size_t)count + 2u, sizeof(Node)), .mem = malloc(need) };
    Open *open = malloc(((size_t)count + 1u) * sizeof(*open));
    if (!t.nodes || !t.mem || !open) {
        free(open);
        tree_free(&t);
        return false;
    }
    char *mem = t.mem;
    const char *title = copy_text(&mem, (const uint8_t *)f->title, strlen(f->title), 0u, (uint32_t)strlen(f->title));
    (void)add_node(&t, (Node){ .id = FRAME_ID, .parent = -1, .role = ROLE_FRAME, .w = f->w, .h = f->h, .px = f->px, .key = "", .name = title, .text = "", .hint = "", .caret = -1, .anchor = -1 });
    size_t depth = 0u;
    for (uint64_t i = 0u; i < count; i++) {
        const UiA11yNode *a = &from[i];
        if (a->id <= ANNOUNCER_ID) continue;
        while (depth > 0u && open[depth - 1u].id != a->parent) depth--;
        Open up = depth > 0u ? open[depth - 1u] : (Open){ 0 };
        Open me = { .id = a->id, .shown = up.shown, .x = up.x + (double)a->x, .y = up.y + (double)a->y };
        const char *key = copy_text(&mem, bytes, total, a->key_at, a->key_len);
        const char *name = copy_text(&mem, bytes, total, a->label_at, a->label_len);
        uint32_t role = role_of(a->role);
        bool shown = role == ROLE_LABEL ? !blank(name) : (role != ROLE_PANEL || key[0] || name[0]);
        if (shown && !repeats(&t.nodes[up.shown], role, name)) {
            Node n = { .id = a->id, .parent = up.shown, .role = role, .kind = a->role, .flags = a->flags, .px = f->px,
                       .x = me.x * f->px, .y = me.y * f->px, .w = (double)a->w * f->px, .h = (double)a->h * f->px,
                       .key = key, .name = name, .text = "", .hint = copy_text(&mem, bytes, total, a->hint_at, a->hint_len), .caret = -1, .anchor = -1 };
            if (role == ROLE_TERMINAL || role == ROLE_ENTRY) {
                n.text = copy_text(&mem, bytes, total, a->value_at, a->value_len);
                find_characters(&n, &mem, a, bytes, total);
            }
            me.shown = (int32_t)add_node(&t, n);
            if (a->flags & UI_A11Y_FLAG_FOCUSED) t.focus = me.shown;
        }
        open[depth++] = me;
    }
    free(open);
    (void)add_node(&t, (Node){ .id = ANNOUNCER_ID, .parent = 0, .role = ROLE_STATUS_BAR, .w = f->px, .h = f->px, .px = f->px, .key = "",
        .name = copy_text(&mem, (const uint8_t *)said, strlen(said), 0u, (uint32_t)strlen(said)), .text = "", .hint = "", .caret = -1, .anchor = -1 });
    set_states(&t, f);
    *out = t;
    return true;
}

// --- Text --------------------------------------------------------------------------------------------

typedef struct { double x, y, w, h; } Box;

static uint32_t le32(const uint8_t *p) { return (uint32_t)p[0] | (uint32_t)p[1] << 8 | (uint32_t)p[2] << 16 | (uint32_t)p[3] << 24; }

static uint32_t line_of(const Node *n, uint32_t c) {
    if (!n->places || n->chars == 0u) return 0u;
    return le32(n->places + 8u * (c < n->chars ? c : n->chars - 1u) + 4u) >> 16;
}

// Where character 'c' is, in the window's device pixels; past the last one, the edge after it.
static Box char_box(const Node *n, uint32_t c) {
    if (!n->places || n->chars == 0u) return (Box){ n->x, n->y, 0.0, n->line_h };
    if (c >= n->chars) {
        Box last = char_box(n, n->chars - 1u);
        return (Box){ last.x + last.w, last.y, 0.0, last.h };
    }
    const uint8_t *p = n->places + 8u * c;
    double unit = n->px / 64.0;
    return (Box){ n->x + le32(p) * unit, n->y + line_of(n, c) * n->line_h, (le32(p + 4) & 0xFFFFu) * unit, n->line_h };
}

static uint32_t scalar_at(const Node *n, uint32_t c) {
    const uint8_t *p = (const uint8_t *)n->text + n->at[c];
    uint32_t len = n->at[c + 1u] - n->at[c], v = len == 1u ? p[0] : p[0] & (0x7Fu >> len);
    for (uint32_t i = 1u; i < len; i++) v = v << 6 | (p[i] & 0x3Fu);
    return v;
}

static bool is_space(uint32_t v) {
    return (v >= 9u && v <= 13u) || v == 0x20u || v == 0x85u || v == 0xA0u || v == 0x1680u || (v >= 0x2000u && v <= 0x200Au)
        || v == 0x2028u || v == 0x2029u || v == 0x202Fu || v == 0x205Fu || v == 0x3000u;
}

static bool line_starts(const Node *n, uint32_t c) {
    return c == 0u || n->text[n->at[c - 1u]] == '\n' || (c < n->chars && line_of(n, c) != line_of(n, c - 1u));
}

typedef enum { SPACE, LETTER, MARK } Glyph;

static Glyph glyph_of(uint32_t v) {
    if (is_space(v)) return SPACE;
    return v >= 0x80u || v == '_' || (v >= '0' && v <= '9') || ((v | 0x20u) >= 'a' && (v | 0x20u) <= 'z') ? LETTER : MARK;
}

// A terminal's words are what stands between spaces, and end with their line. A field's are runs of
// letters, runs of spaces, and each mark by itself, which is near Unicode's rule that Rune follows.
static bool word_starts(const Node *n, uint32_t c) {
    if (line_starts(n, c)) return true;
    if (c >= n->chars) return false;
    Glyph now = glyph_of(scalar_at(n, c)), was = glyph_of(scalar_at(n, c - 1u));
    if (n->role == ROLE_ENTRY) return now != was || now == MARK;
    return now != SPACE && was == SPACE;
}

static bool paragraph_starts(const Node *n, uint32_t c) { return c == 0u || n->text[n->at[c - 1u]] == '\n'; }

enum { BY_CHAR = 0, BY_WORD = 1, BY_SENTENCE = 2, BY_LINE = 3, BY_PARAGRAPH = 4 };

// The stretch around character 'c': from the last start at or before it to the next one after.
static bool stretch(const Node *n, int32_t c, uint32_t by, uint32_t *from, uint32_t *to) {
    if (c < 0 || (uint32_t)c > n->chars || by == BY_SENTENCE || by > BY_PARAGRAPH) return false;
    uint32_t a = (uint32_t)c, b = a < n->chars ? a + 1u : a;
    if (by != BY_CHAR) {
        bool (*starts)(const Node *, uint32_t) = by == BY_WORD ? word_starts : (by == BY_LINE ? line_starts : paragraph_starts);
        while (a > 0u && !starts(n, a)) a--;
        while (b < n->chars && !starts(n, b)) b++;
    }
    *from = a;
    *to = b;
    return true;
}

// Checks a pair of offsets as AT-SPI gives them, -1 for the end of the text.
static bool offsets(const Node *n, int32_t from, int32_t to, uint32_t *a, uint32_t *b) {
    if (to == -1) to = (int32_t)n->chars;
    if (from < 0 || to < 0 || (uint32_t)from > n->chars || (uint32_t)to > n->chars) return false;
    *a = (uint32_t)(from < to ? from : to);
    *b = (uint32_t)(from < to ? to : from);
    return true;
}

static uint32_t char_at_point(const Node *n, double x, double y) {
    if (n->chars == 0u || y < n->y || x < n->x) return 0u;
    uint32_t line = n->line_h > 0.0 ? (uint32_t)((y - n->y) / n->line_h) : 0u;
    for (uint32_t c = 0u; c < n->chars; c++) {
        uint32_t at = line_of(n, c);
        if (at > line) return c > 0u ? c - 1u : 0u;
        Box b = char_box(n, c);
        if (at == line && x < b.x + b.w) return c;
    }
    return n->chars;
}

static int32_t node_at_point(const Tree *t, int32_t i, double x, double y) {
    const Node *n = &t->nodes[i];
    int32_t found = -1;
    for (int32_t c = n->first; c >= 0; c = t->nodes[c].next) {
        int32_t hit = node_at_point(t, c, x, y);
        if (hit >= 0) found = hit;
    }
    if (found >= 0) return found;
    return x >= n->x && x < n->x + n->w && y >= n->y && y < n->y + n->h ? i : -1;
}
