// Termy: the text of an element with a caret in it, the terminal's grid and the fields, with the
// answers accesskit_macos gives for the Rust app. Included by a11y_mac.m. AppKit asks on the main
// thread at any time, and the elements change there too. Offsets are UTF-16 units to AppKit and
// characters (Unicode scalars) to Blood. The .inc suffix keeps it in the native object cache key.

// --- When somebody reads -----------------------------------------------------------------------

// Nothing is built before an assistive client asks a window's view for its elements. As in Rune, it
// ends 30 s after the last question, unless VoiceOver or Switch Control is on.
#define A11Y_LEASE_NS (30ull * NSEC_PER_SEC)
// Trees of streaming output are told at most this often, Rune's SYNC_INTERVAL.
#define A11Y_PACE_NS (80ull * NSEC_PER_MSEC)

static atomic_bool g_a11y_wanted;
static uint64_t g_a11y_asked_ns;
// What AppKit asks while a notification of ours goes out is no client's question.
static uint32_t g_a11y_posting;

static uint64_t a11y_now(void) { return clock_gettime_nsec_np(CLOCK_UPTIME_RAW); }

bool ui_mac_a11y_asked(void) {
    if (g_a11y_posting > 0u) return false;
    g_a11y_asked_ns = a11y_now();
    return !atomic_exchange_explicit(&g_a11y_wanted, true, memory_order_acq_rel);
}

// An element answers: whoever asked still reads.
static void a11y_read_on(void) { if (g_a11y_posting == 0u && ui_mac_a11y_is_wanted()) g_a11y_asked_ns = a11y_now(); }

bool ui_mac_a11y_is_wanted(void) { return atomic_load_explicit(&g_a11y_wanted, memory_order_acquire); }

bool ui_mac_a11y_wanted(void) {
    if (!ui_mac_a11y_is_wanted()) return false;
    uint64_t now = a11y_now();
    if (now - g_a11y_asked_ns < A11Y_LEASE_NS) return true;
    @autoreleasepool {
        NSWorkspace *workspace = NSWorkspace.sharedWorkspace;
        if (workspace.isVoiceOverEnabled || workspace.isSwitchControlEnabled) {
            g_a11y_asked_ns = now;
            return true;
        }
    }
    atomic_store_explicit(&g_a11y_wanted, false, memory_order_release);
    return false;
}

static void a11y_post(id element, NSAccessibilityNotificationName name, NSDictionary *info) {
    g_a11y_posting++;
    if (info) NSAccessibilityPostNotificationWithUserInfo(element, name, info);
    else NSAccessibilityPostNotification(element, name);
    g_a11y_posting--;
}

// --- Characters and places ---------------------------------------------------------------------

// The UTF-16 offset of each character and of the end, made when first asked for.
static const uint32_t *text_starts(UiA11yElement *el, uint32_t *chars) {
    if (!el.starts) {
        NSString *text = el.valueText;
        NSUInteger n = MIN(text.length, (NSUInteger)UINT32_MAX - 1u);
        NSMutableData *starts = [NSMutableData dataWithLength:(n + 1u) * sizeof(uint32_t)];
        uint32_t *at = starts.mutableBytes, count = 0u;
        unichar part[256], before = 0u;
        for (NSUInteger from = 0u; from < n; from += 256u) {
            NSUInteger len = MIN(n - from, (NSUInteger)256u);
            [text getCharacters:part range:NSMakeRange(from, len)];
            for (NSUInteger i = 0u; i < len; i++) {
                bool second = (part[i] & 0xFC00u) == 0xDC00u && (before & 0xFC00u) == 0xD800u;
                if (!second) at[count++] = (uint32_t)(from + i);
                before = part[i];
            }
        }
        at[count] = (uint32_t)n;
        starts.length = (count + 1u) * sizeof(uint32_t);
        el.starts = starts;
    }
    *chars = (uint32_t)(el.starts.length / sizeof(uint32_t)) - 1u;
    return el.starts.bytes;
}

// The character the UTF-16 unit 'unit' is of; the number of characters at and past the end.
static uint32_t char_of_unit(UiA11yElement *el, NSUInteger unit) {
    uint32_t chars;
    const uint32_t *at = text_starts(el, &chars);
    uint32_t lo = 0u, hi = chars;
    while (lo < hi) {
        uint32_t mid = lo + (hi - lo + 1u) / 2u;
        if (at[mid] <= unit) lo = mid;
        else hi = mid - 1u;
    }
    return lo;
}

static NSRange units_of(UiA11yElement *el, uint32_t from, uint32_t to) {
    uint32_t chars;
    const uint32_t *at = text_starts(el, &chars);
    from = MIN(from, chars);
    to = MAX(from, MIN(to, chars));
    return NSMakeRange(at[from], at[to] - at[from]);
}

static unichar unit_of_char(UiA11yElement *el, uint32_t c) {
    uint32_t chars;
    const uint32_t *at = text_starts(el, &chars);
    return c < chars ? [el.valueText characterAtIndex:at[c]] : 0u;
}

// x from the element's left edge and the width, in points, and the line.
typedef struct { double x, w; uint32_t line; } TextPlace;

static bool place_of(UiA11yElement *el, uint32_t c, TextPlace *out) {
    uint32_t half[2];
    if (el.places.length / sizeof(half) <= c) return false;
    memcpy(half, (const uint8_t *)el.places.bytes + (size_t)c * sizeof(half), sizeof(half));
    *out = (TextPlace){ .x = half[0] / 64.0, .w = (half[1] & 0xFFFFu) / 64.0, .line = half[1] >> 16u };
    return true;
}

// The place of a character, or of the end: after the last one, on a new line if that is a break.
static TextPlace text_place(UiA11yElement *el, uint32_t c) {
    uint32_t chars;
    TextPlace p = { 0 };
    (void)text_starts(el, &chars);
    if (chars == 0u || (c < chars && place_of(el, c, &p))) return p;
    if (!place_of(el, chars - 1u, &p)) return (TextPlace){ 0 };
    if (unit_of_char(el, chars - 1u) == '\n') return (TextPlace){ .line = p.line + 1u };
    return (TextPlace){ .x = p.x + p.w, .line = p.line };
}

// The characters of a line; false when there is no such line.
static bool line_chars(UiA11yElement *el, uint32_t line, uint32_t *from, uint32_t *to) {
    uint32_t chars, a = 0u;
    (void)text_starts(el, &chars);
    while (a < chars && text_place(el, a).line < line) a++;
    if (text_place(el, a).line != line) return false;
    uint32_t b = a;
    while (b < chars && text_place(el, b).line == line) b++;
    *from = a;
    *to = b;
    return true;
}

static bool line_starts(UiA11yElement *el, uint32_t c) {
    return c == 0u || text_place(el, c).line != text_place(el, c - 1u).line;
}

typedef enum { GLYPH_SPACE, GLYPH_LETTER, GLYPH_MARK } Glyph;

static Glyph glyph_of(UiA11yElement *el, uint32_t c) {
    unichar u = unit_of_char(el, c);
    if ([NSCharacterSet.whitespaceAndNewlineCharacterSet characterIsMember:u]) return GLYPH_SPACE;
    return u >= 0x80u || u == '_' || (u >= '0' && u <= '9') || ((u | 0x20u) >= 'a' && (u | 0x20u) <= 'z') ? GLYPH_LETTER : GLYPH_MARK;
}

// The rule of word_starts in linux/a11y_tree.c.
static bool word_starts(UiA11yElement *el, uint32_t c) {
    if (line_starts(el, c)) return true;
    uint32_t chars;
    (void)text_starts(el, &chars);
    if (c >= chars) return false;
    Glyph now = glyph_of(el, c), was = glyph_of(el, c - 1u);
    if (el.roleRaw == UI_A11Y_ROLE_TEXT_FIELD) return now != was || now == GLYPH_MARK;
    return now != GLYPH_SPACE && was == GLYPH_SPACE;
}

// --- What changed ------------------------------------------------------------------------------

// The values of the AXTextStateChange keys that AppKit and WebKit send and VoiceOver reads.
enum { CHANGE_EDIT = 1, CHANGE_MOVE = 2, CHANGE_EXTEND = 3 };
enum { TOWARDS_UNKNOWN = 0, TOWARDS_PREVIOUS = 3, TOWARDS_NEXT = 4 };
enum { STEP_UNKNOWN = 0, STEP_CHARACTER = 1, STEP_WORD = 2, STEP_LINE = 3, STEP_DOCUMENT = 7 };
enum { EDIT_UNKNOWN = 0, EDIT_DELETE = 1, EDIT_INSERT = 2, EDIT_TYPING = 3 };

typedef struct { uint32_t len, anchor, caret; } TextState;
typedef struct { int type, towards, step, edit; } TextChange;

static int towards(uint32_t from, uint32_t to, int otherwise) {
    return to > from ? TOWARDS_NEXT : (to < from ? TOWARDS_PREVIOUS : otherwise);
}

// classify_edit of accesskit_macos.
static TextChange edit_between(TextState was, TextState now) {
    uint32_t start = MIN(was.anchor, was.caret), selected = MAX(was.anchor, was.caret) - start;
    uint32_t rest = was.len > selected ? was.len - selected : 0u;
    TextChange c = { .type = CHANGE_EDIT };
    if (now.len > rest && (selected > 0u || now.len > was.len)) {
        c.edit = now.len - rest == 1u ? EDIT_TYPING : EDIT_INSERT;
        c.step = now.len - rest == 1u ? STEP_CHARACTER : STEP_UNKNOWN;
        c.towards = towards(selected > 0u ? start : was.caret, now.caret, selected > 0u ? TOWARDS_UNKNOWN : TOWARDS_NEXT);
    } else if (now.len <= rest && now.len < was.len) {
        c.edit = EDIT_DELETE;
        c.step = selected == 0u && was.len - now.len == 1u ? STEP_CHARACTER : STEP_UNKNOWN;
        c.towards = towards(was.caret, now.caret, TOWARDS_UNKNOWN);
    } else {
        c.towards = towards(was.caret, now.caret, TOWARDS_UNKNOWN);
    }
    return c;
}

// How far one step from 'from' to 'to' goes.
static int step_between(UiA11yElement *el, uint32_t from, uint32_t to, uint32_t len) {
    uint32_t lo = MIN(from, to), hi = MAX(from, to);
    if (hi - lo == 1u) return STEP_CHARACTER;
    uint32_t a = text_place(el, from).line, b = text_place(el, to).line;
    if (a == b) {
        // A word on: at its end or at the next one's start. A word back: at its start.
        uint32_t starts = 0u;
        for (uint32_t c = lo + 1u; c < hi; c++) if (word_starts(el, c) && glyph_of(el, c) != GLYPH_SPACE) starts++;
        if (starts <= (glyph_of(el, lo) == GLYPH_SPACE ? 1u : 0u) && (word_starts(el, to) || (to > from && (to == len || glyph_of(el, to) == GLYPH_SPACE)))) return STEP_WORD;
        uint32_t first, last;
        if (line_chars(el, b, &first, &last)) {
            if (last > first && unit_of_char(el, last - 1u) == '\n') last--;
            if (to == (to > from ? last : first)) return STEP_LINE;
        }
    }
    if (MAX(a, b) - MIN(a, b) == 1u) return STEP_LINE;
    return to == 0u || to == len ? STEP_DOCUMENT : STEP_UNKNOWN;
}

// derive_text_selection_change of accesskit_macos, for a text that stayed the same.
static TextChange move_between(UiA11yElement *el, TextState was, TextState now) {
    TextChange c = { .type = now.anchor == now.caret ? CHANGE_MOVE : CHANGE_EXTEND, .edit = -1 };
    uint32_t start = MIN(was.anchor, was.caret), end = MAX(was.anchor, was.caret);
    uint32_t lo = MIN(now.anchor, now.caret), hi = MAX(now.anchor, now.caret);
    bool dropped = start != end && lo == hi && (lo == start || lo == end);
    if (dropped) c.towards = lo == start ? TOWARDS_PREVIOUS : TOWARDS_NEXT;
    else if (lo != hi && was.anchor != now.anchor && lo == 0u && hi == now.len) c.towards = towards(now.anchor, now.caret, TOWARDS_NEXT);
    else c.towards = towards(was.caret, now.caret, towards(was.anchor, now.anchor, TOWARDS_UNKNOWN));
    if (lo != hi && was.anchor != now.anchor) {
        if (lo == 0u && hi == now.len) c.step = STEP_DOCUMENT;
        else if (word_starts(el, lo)) c.step = step_between(el, lo, hi, now.len) == STEP_CHARACTER ? STEP_WORD : step_between(el, lo, hi, now.len);
    } else if (dropped) {
        bool one = was.anchor == now.anchor && MAX(was.caret, now.caret) - MIN(was.caret, now.caret) == 1u;
        c.step = one ? STEP_CHARACTER : STEP_UNKNOWN;
    } else if (was.caret != now.caret) {
        c.step = step_between(el, was.caret, now.caret, now.len);
    }
    return c;
}

static TextState text_state(UiA11yElement *el) {
    TextState s = { 0 };
    (void)text_starts(el, &s.len);
    s.caret = el.caret < 0 ? 0u : MIN((uint32_t)el.caret, s.len);
    s.anchor = el.anchor < 0 ? s.caret : MIN((uint32_t)el.anchor, s.len);
    return s;
}

@implementation UiA11yElement (TermyText)

- (BOOL)hasText { return self.lineH > 0.0f && self.hintText.length == 0u; }

- (BOOL)isField { return self.roleRaw == UI_A11Y_ROLE_TEXT_FIELD && self.keyText.length > 0u; }

- (void)takeNode:(const UiA11yNode *)n bytes:(const uint8_t *)bytes total:(uint64_t)total value:(NSString *)value {
    self.keyText = utf8_slice(bytes, total, n->key_at, n->key_len);
    self.hintText = utf8_slice(bytes, total, n->hint_at, n->hint_len);
    self.lineH = isfinite(n->line_h) ? n->line_h : 0.0f;
    self.caret = n->caret;
    self.anchor = n->anchor;
    if (self.starts && ![value isEqualToString:self.valueText]) self.starts = nil;
    bool placed = n->places_len > 0u && (uint64_t)n->places_at + n->places_len <= total;
    self.places = placed ? [NSData dataWithBytes:bytes + n->places_at length:n->places_len] : nil;
}

// Remembers what the reader was last told, so that several trees become one change.
- (void)rememberText {
    TextState now = text_state(self);
    self.toldText = self.hasText ? self.valueText : nil;
    self.toldLen = now.len;
    self.toldAnchor = self.anchor;
    self.toldCaret = self.caret;
    self.toldFocused = self.isAccessibilityFocused;
}

- (BOOL)textIsUntold {
    return self.hasText && self.toldText && (self.toldCaret != self.caret || self.toldAnchor != self.anchor || ![self.toldText isEqualToString:self.valueText]);
}

// The value first, then the selection, as accesskit_macos orders them.
- (void)tellText {
    if (!self.textIsUntold) { [self rememberText]; return; }
    BOOL focused = self.isAccessibilityFocused, came = focused && !self.toldFocused;
    BOOL edited = ![self.toldText isEqualToString:self.valueText];
    BOOL moved = self.toldCaret != self.caret || self.toldAnchor != self.anchor;
    TextState was = { .len = self.toldLen, .caret = (uint32_t)MAX(self.toldCaret, 0), .anchor = (uint32_t)MAX(self.toldAnchor, 0) };
    TextState now = text_state(self);
    [self rememberText];
    if (edited) a11y_post(self, NSAccessibilityValueChangedNotification, nil);
    if (!moved) return;
    TextChange c = edited ? edit_between(was, now) : move_between(self, was, now);
    NSMutableDictionary *info = [@{
        @"AXTextStateChangeType": @(c.type),
        @"AXTextSelectionDirection": @(c.towards),
        @"AXTextSelectionGranularity": @(c.step),
        @"AXTextStateSync": @(came || !self.isField || !focused),
        @"AXTextSelectionChangedFocus": @(came),
        @"AXTextChangeElement": self,
    } mutableCopy];
    if (edited) info[@"AXTextEditType"] = @(c.edit);
    a11y_post(self, NSAccessibilitySelectedTextChangedNotification, info);
}

// --- What AppKit asks --------------------------------------------------------------------------

- (NSString *)accessibilityIdentifier { return self.keyText.length > 0u ? self.keyText : nil; }

- (NSString *)accessibilityPlaceholderValue { return self.hintText.length > 0u ? self.hintText : nil; }

- (id)accessibilityWindow { return self.store.hostView.window; }

- (id)accessibilityTopLevelUIElement { return self.store.hostView.window; }

- (NSInteger)accessibilityNumberOfCharacters { return self.hasText ? (NSInteger)self.valueText.length : 0; }

- (NSRange)accessibilitySelectedTextRange {
    a11y_read_on();
    if (!self.hasText || self.caret < 0) return NSMakeRange(0u, 0u);
    TextState s = text_state(self);
    return units_of(self, MIN(s.anchor, s.caret), MAX(s.anchor, s.caret));
}

- (NSString *)accessibilitySelectedText {
    if (!self.hasText || self.caret < 0) return nil;
    return [self.valueText substringWithRange:[self accessibilitySelectedTextRange]];
}

- (NSInteger)accessibilityInsertionPointLineNumber {
    return self.hasText && self.caret >= 0 ? (NSInteger)text_place(self, text_state(self).caret).line : 0;
}

- (NSRange)accessibilityRangeForLine:(NSInteger)line {
    uint32_t from, to;
    if (!self.hasText || line < 0 || line > UINT16_MAX + 1 || !line_chars(self, (uint32_t)line, &from, &to)) return NSMakeRange(0u, 0u);
    return units_of(self, from, to);
}

- (NSInteger)accessibilityLineForIndex:(NSInteger)index {
    if (!self.hasText || index < 0 || (NSUInteger)index > self.valueText.length) return 0;
    return (NSInteger)text_place(self, char_of_unit(self, (NSUInteger)index)).line;
}

- (NSRange)accessibilityRangeForIndex:(NSInteger)index {
    if (!self.hasText || index < 0 || (NSUInteger)index > self.valueText.length) return NSMakeRange(0u, 0u);
    uint32_t c = char_of_unit(self, (NSUInteger)index);
    return units_of(self, c, c + 1u);
}

// All of a text is one style.
- (NSRange)accessibilityStyleRangeForIndex:(NSInteger)index {
    if (!self.hasText || index < 0 || (NSUInteger)index > self.valueText.length) return NSMakeRange(0u, 0u);
    return NSMakeRange(0u, self.valueText.length);
}

- (NSRange)accessibilityRangeForPosition:(NSPoint)point {
    UiA11yStore *st = self.store;
    NSView *view = st.hostView;
    if (!self.hasText || !view.window) return NSMakeRange(0u, 0u);
    NSPoint at = [view convertPoint:[view.window convertPointFromScreen:point] fromView:nil];
    return [self rangeAtViewPoint:at];
}

- (NSRange)rangeAtViewPoint:(NSPoint)at {
    UiA11yStore *st = self.store;
    NSRect box = [st viewFrameForElement:self];
    double scale = st.uiScale > 0.0f ? (double)st.uiScale : 1.0;
    double x = (at.x - box.origin.x) / scale, y = (at.y - box.origin.y) / scale;
    uint32_t chars, from, to;
    (void)text_starts(self, &chars);
    uint32_t last = text_place(self, chars).line;
    uint32_t line = y <= 0.0 ? 0u : (uint32_t)MIN(floor(y / (double)self.lineH), (double)last);
    if (!line_chars(self, line, &from, &to)) return NSMakeRange(0u, 0u);
    uint32_t c = from;
    while (c + 1u < to) {
        TextPlace p = text_place(self, c);
        if (x < p.x + p.w) break;
        c++;
    }
    return units_of(self, c, MIN(c + 1u, to));
}

- (NSString *)accessibilityStringForRange:(NSRange)range {
    a11y_read_on();
    NSUInteger len = self.valueText.length;
    if (!self.hasText || range.location > len) return nil;
    return [self.valueText substringWithRange:NSMakeRange(range.location, MIN(range.length, len - range.location))];
}

- (NSAttributedString *)accessibilityAttributedStringForRange:(NSRange)range {
    NSString *text = [self accessibilityStringForRange:range];
    return text ? [[NSAttributedString alloc] initWithString:text] : nil;
}

// The box around a range, from the element's corner and in points before the window's zoom.
- (NSRect)boxForRange:(NSRange)range {
    uint32_t from = char_of_unit(self, range.location), to = from;
    NSUInteger len = self.valueText.length;
    if (range.length > 0u) to = char_of_unit(self, range.location + MIN(range.length, len - range.location));
    TextPlace p = text_place(self, from);
    double left = p.x, right = p.x + (to > from ? p.w : 0.0);
    uint32_t top = p.line, bottom = p.line;
    for (uint32_t c = from + 1u; c < to; c++) {
        p = text_place(self, c);
        left = MIN(left, p.x);
        right = MAX(right, p.x + p.w);
        bottom = MAX(bottom, p.line);
    }
    double h = (double)self.lineH;
    return NSMakeRect(left, top * h, right - left, (bottom - top + 1u) * h);
}

- (NSRect)accessibilityFrameForRange:(NSRange)range {
    UiA11yStore *st = self.store;
    if (!st || !self.hasText || range.location > self.valueText.length) return NSZeroRect;
    NSRect all = [st viewFrameForElement:self], box = [self boxForRange:range];
    double scale = st.uiScale > 0.0f ? (double)st.uiScale : 1.0;
    return [st screenRect:NSMakeRect(all.origin.x + box.origin.x * scale, all.origin.y + box.origin.y * scale, box.size.width * scale, box.size.height * scale)];
}

// --- What a reader does ------------------------------------------------------------------------

// The keyboard to a field, with its selection as it is.
- (void)focusField {
    TextState s = text_state(self);
    [self.store emitEdit:self.keyText text:nil from:(int32_t)s.anchor to:(int32_t)s.caret];
}

- (BOOL)isEditable { return self.isField && (self.flagsRaw & (UI_A11Y_FLAG_READ_ONLY | UI_A11Y_FLAG_DISABLED)) == 0u; }

- (void)setAccessibilityValue:(id)value {
    if (self.isEditable && [value isKindOfClass:NSString.class]) [self.store emitEdit:self.keyText text:value from:0 to:0];
}

- (void)setAccessibilitySelectedTextRange:(NSRange)range {
    NSUInteger len = self.valueText.length;
    if (!self.isEditable || !self.hasText || range.location > len) return;
    uint32_t from = char_of_unit(self, range.location), to = char_of_unit(self, range.location + MIN(range.length, len - range.location));
    [self.store emitEdit:self.keyText text:nil from:(int32_t)from to:(int32_t)to];
}

- (BOOL)isPressable {
    if (self.roleRaw == UI_A11Y_ROLE_TERMINAL || (self.flagsRaw & UI_A11Y_FLAG_DISABLED) != 0u) return NO;
    return self.roleRaw != UI_A11Y_ROLE_GROUP && self.roleRaw != UI_A11Y_ROLE_LABEL && self.roleRaw != UI_A11Y_ROLE_HEADING;
}

- (BOOL)isAccessibilitySelectorAllowed:(SEL)selector {
    if (selector == @selector(accessibilityPerformPress)) return self.isPressable;
    if (selector == @selector(setAccessibilityValue:)) return self.isEditable;
    if (selector == @selector(setAccessibilitySelectedTextRange:)) return self.isEditable && self.hasText;
    if (selector == @selector(accessibilityNumberOfCharacters) || selector == @selector(accessibilitySelectedText)
        || selector == @selector(accessibilitySelectedTextRange) || selector == @selector(accessibilityInsertionPointLineNumber)
        || selector == @selector(accessibilityRangeForLine:) || selector == @selector(accessibilityRangeForPosition:)
        || selector == @selector(accessibilityStringForRange:) || selector == @selector(accessibilityAttributedStringForRange:)
        || selector == @selector(accessibilityFrameForRange:) || selector == @selector(accessibilityLineForIndex:)
        || selector == @selector(accessibilityRangeForIndex:) || selector == @selector(accessibilityStyleRangeForIndex:)) return self.hasText;
    return [super isAccessibilitySelectorAllowed:selector];
}

@end

@implementation UiA11yStore (TermyText)

- (void)emitEdit:(NSString *)key text:(NSString *)text from:(int32_t)from to:(int32_t)to {
    if (self.editCb && self.actionCtx) self.editCb(self.actionCtx, (__bridge void *)key, (__bridge void *)text, from, to);
}

// A click at an element's centre, in points before the window's zoom.
- (void)clickElement:(UiA11yElement *)el {
    NSRect box = [self viewFrameForElement:el];
    double scale = self.uiScale > 0.0f ? (double)self.uiScale : 1.0;
    if (self.clickCb && self.actionCtx) self.clickCb(self.actionCtx, NSMidX(box) / scale, NSMidY(box) / scale);
}

- (void)tellUntold {
    self.textDue = NO;
    self.textToldNs = a11y_now();
    NSArray<UiA11yElement *> *all = self.untold.allObjects;
    [self.untold removeAllObjects];
    for (UiA11yElement *el in all) if (el.store == self) [el tellText];
}

// A field's change is told at once, the terminal's at most every 80 ms: a last one that comes
// sooner waits for the rest of that time, which is all that is ever timed here.
- (void)tellTexts {
    if (self.untold.count == 0u) return;
    bool now = a11y_now() - self.textToldNs >= A11Y_PACE_NS;
    for (UiA11yElement *el in self.untold) if (el.isField) now = true;
    if (now) { [self tellUntold]; return; }
    if (self.textDue) return;
    self.textDue = YES;
    __weak UiA11yStore *weak = self;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)A11Y_PACE_NS), dispatch_get_main_queue(), ^{
        UiA11yStore *st = weak;
        if (st.textDue) [st tellUntold];
    });
}

- (void)forgetAll {
    for (UiA11yElement *el in self.order) [el invalidateElement];
    [self.untold removeAllObjects];
    [self.textFields removeAllObjects];
    [self.roots removeAllObjects];
    [self.order removeAllObjects];
    [self.byId removeAllObjects];
    self.focusId = 0uLL;
    self.appFocusId = 0uLL;
}

@end
