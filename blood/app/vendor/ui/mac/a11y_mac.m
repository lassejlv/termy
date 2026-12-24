// Native macOS accessibility cache (pkg/ui/mac/a11y_mac.m):
// Bridges incremental ui.engine.Access / TreeUpdate diffs (UiA11yNode) to persistent
// NSAccessibilityElement objects without touching mut App state during VoiceOver queries.
// Works headless when ns_view_or_null == NULL (zero display wakes or AppKit windows).
#if !__has_feature(objc_arc)
#error "pkg/ui/mac requires -fobjc-arc"
#endif
#import <Cocoa/Cocoa.h>
#include <limits.h>
#include <math.h>
#include <stdatomic.h>
#include <stdlib.h>
#include <string.h>
#include "ui_abi.h"

typedef struct {
    int32_t x;
    int32_t y;
    int32_t w;
    int32_t h;
} UiCursorRect;
_Static_assert(sizeof(UiCursorRect) == 16, "UiCursorRect must have no padding");

#define A11Y_MAX_PARENT_DEPTH 128u

@class UiA11yStore;

static void a11y_read_on(void);

static NSAccessibilityRole ns_role_for(uint8_t role) {
    switch (role) {
        case UI_A11Y_ROLE_GROUP:       return NSAccessibilityGroupRole;
        case UI_A11Y_ROLE_GRID:        return NSAccessibilityGridRole;
        case UI_A11Y_ROLE_SCROLL_VIEW: return NSAccessibilityScrollAreaRole;
        case UI_A11Y_ROLE_LIST:        return NSAccessibilityListRole;
        case UI_A11Y_ROLE_LIST_ITEM:   return NSAccessibilityRowRole;
        case UI_A11Y_ROLE_HEADING:     return NSAccessibilityStaticTextRole;
        case UI_A11Y_ROLE_LABEL:       return NSAccessibilityStaticTextRole;
        case UI_A11Y_ROLE_BUTTON:      return NSAccessibilityButtonRole;
        case UI_A11Y_ROLE_TEXT_FIELD:  return NSAccessibilityTextFieldRole;
        case UI_A11Y_ROLE_SWITCH:      return NSAccessibilityCheckBoxRole;
        case UI_A11Y_ROLE_DIALOG:      return NSAccessibilityGroupRole;
        case UI_A11Y_ROLE_EMBED:       return NSAccessibilityGroupRole;
        case UI_A11Y_ROLE_TERMINAL:    return NSAccessibilityTextAreaRole; // Termy: as AccessKit's
        default:                       return NSAccessibilityGroupRole;
    }
}

static NSString *utf8_slice(const uint8_t *bytes, uint64_t total, uint32_t at, uint32_t len) {
    if (!bytes || len == 0u) return @"";
    uint64_t start = (uint64_t)at;
    uint64_t span = (uint64_t)len;
    if (start > total || span > total - start) return @"";
    NSString *s = [[NSString alloc] initWithBytes:bytes + start
                                           length:(NSUInteger)span
                                         encoding:NSUTF8StringEncoding];
    if (!s) {
        // Invalid UTF-8 bytes fall back to lossy ASCII '?' replacement rather than returning nil.
        NSMutableString *safe = [NSMutableString stringWithCapacity:(NSUInteger)span];
        for (uint64_t i = 0; i < span; i++) {
            uint8_t b = bytes[start + i];
            unichar ch = (b < 128u) ? (unichar)b : (unichar)'?';
            [safe appendFormat:@"%C", ch];
        }
        return safe;
    }
    return s;
}

@interface UiA11yElement : NSAccessibilityElement
@property (nonatomic, weak)   UiA11yStore *store;
@property (nonatomic, assign) uint64_t     nodeId;
@property (nonatomic, assign) uint64_t     parentId;
@property (nonatomic, assign) uint8_t      roleRaw;
@property (nonatomic, assign) uint8_t      flagsRaw;
@property (nonatomic, assign) float        relX;
@property (nonatomic, assign) float        relY;
@property (nonatomic, assign) float        relW;
@property (nonatomic, assign) float        relH;
@property (nonatomic, assign) uint32_t     posInSet;
@property (nonatomic, assign) uint32_t     setSize;
@property (nonatomic, copy)   NSString    *labelText;
@property (nonatomic, copy)   NSString    *valueText;
@property (nonatomic, assign) NSUInteger   orderIndex;
@property (nonatomic, assign) uint64_t     seenSeq;
@property (nonatomic, assign) uint64_t     addedSeq;
@property (nonatomic, assign) uint8_t      visitState;
@property (nonatomic, strong) NSMutableArray<UiA11yElement *> *childList;
// Termy: View.access and its text (termy_a11y_text.inc), and that text as the reader was last told it.
@property (nonatomic, copy)   NSString    *keyText;
@property (nonatomic, copy)   NSString    *hintText;
@property (nonatomic, strong) NSData      *places;
@property (nonatomic, strong) NSMutableData *starts;
@property (nonatomic, assign) float        lineH;
@property (nonatomic, assign) int32_t      caret;
@property (nonatomic, assign) int32_t      anchor;
@property (nonatomic, copy)   NSString    *toldText;
@property (nonatomic, assign) uint32_t     toldLen;
@property (nonatomic, assign) int32_t      toldCaret;
@property (nonatomic, assign) int32_t      toldAnchor;
@property (nonatomic, assign) BOOL         toldFocused;
- (void)invalidateElement;
@end

@interface UiA11yElement (TermyText)
- (BOOL)hasText;
- (BOOL)isField;
- (BOOL)isPressable;
- (void)takeNode:(const UiA11yNode *)n bytes:(const uint8_t *)bytes total:(uint64_t)total value:(NSString *)value;
- (void)rememberText;
- (BOOL)textIsUntold;
- (void)tellText;
- (NSRange)rangeAtViewPoint:(NSPoint)at;
- (NSRect)boxForRange:(NSRange)range;
- (void)focusField;
- (BOOL)isEditable;
@end

@interface UiA11yStore : NSObject
@property (nonatomic, weak)   NSView *hostView;
@property (nonatomic, assign) UiA11yActionCb actionCb;
@property (nonatomic, assign) void *actionCtx;
@property (nonatomic, assign) float uiScale;
@property (nonatomic, assign) uint64_t focusId;
@property (nonatomic, assign) uint64_t updateSeq;
@property (nonatomic, strong) NSMutableDictionary<NSNumber *, UiA11yElement *> *byId;
@property (nonatomic, strong) NSMutableArray<UiA11yElement *> *order;
@property (nonatomic, strong) NSMutableArray<UiA11yElement *> *roots;
@property (nonatomic, strong) NSMutableSet<UiA11yElement *> *textFields;
// Termy: the field the app gave the keyboard (UI_A11Y_FLAG_FOCUSED), which outranks focusId; the
// texts that changed since the reader was told, and when that was.
@property (nonatomic, assign) uint64_t appFocusId;
@property (nonatomic, assign) UiA11yEditCb editCb;
@property (nonatomic, assign) UiA11yClickCb clickCb;
@property (nonatomic, strong) NSMutableSet<UiA11yElement *> *untold;
@property (nonatomic, assign) uint64_t textToldNs;
@property (nonatomic, assign) BOOL textDue;
- (NSRect)viewFrameForElement:(UiA11yElement *)el;
- (NSRect)screenFrameForElement:(UiA11yElement *)el;
- (void)emitAction:(uint32_t)action nodeId:(uint64_t)nodeId;
- (void)rebuildLinks;
- (NSRect)screenRect:(NSRect)rect;
- (uint64_t)focusedId;
@end

@interface UiA11yStore (TermyText)
- (void)emitEdit:(NSString *)key text:(NSString *)text from:(int32_t)from to:(int32_t)to;
- (void)clickElement:(UiA11yElement *)el;
- (void)tellTexts;
- (void)tellUntold;
- (void)forgetAll;
@end

@implementation UiA11yElement

- (instancetype)initWithNodeId:(uint64_t)nid store:(UiA11yStore *)store {
    self = [super init];
    if (self) {
        _nodeId = nid;
        _store = store;
        _labelText = @"";
        _valueText = @"";
        _keyText = @"";
        _hintText = @"";
        _caret = -1;
        _anchor = -1;
        _childList = [NSMutableArray array];
    }
    return self;
}

- (BOOL)isAccessibilityElement {
    return YES;
}

- (NSAccessibilityRole)accessibilityRole {
    a11y_read_on(); // Termy
    return ns_role_for(self.roleRaw);
}

- (NSAccessibilitySubrole)accessibilitySubrole {
    if (self.roleRaw == UI_A11Y_ROLE_LIST_ITEM) return NSAccessibilityTableRowSubrole;
    if (self.roleRaw == UI_A11Y_ROLE_DIALOG) return NSAccessibilityDialogSubrole;
    return nil;
}

- (NSString *)accessibilityRoleDescription {
    if (self.roleRaw == UI_A11Y_ROLE_HEADING) return @"heading";
    if (self.roleRaw == UI_A11Y_ROLE_DIALOG) return @"dialog";
    if (self.setSize > 0u && self.posInSet > 0u) {
        return [NSString stringWithFormat:@"%u of %u", self.posInSet, self.setSize];
    }
    return NSAccessibilityRoleDescription(self.accessibilityRole, self.accessibilitySubrole);
}

// Avoid duplicate VoiceOver speech: buttons speak via accessibilityTitle, static text
// (label/heading) speaks via accessibilityValue when valueText is empty, and matching
// labelText/valueText pairs are exposed only once.
- (NSString *)accessibilityLabel {
    if (self.labelText.length == 0) return nil;
    if (self.roleRaw == UI_A11Y_ROLE_BUTTON) return nil;
    // A switch speaks its label through accessibilityTitle and its state through the @0/@1 value.
    if (self.roleRaw == UI_A11Y_ROLE_SWITCH) return nil;
    if ((self.roleRaw == UI_A11Y_ROLE_LABEL || self.roleRaw == UI_A11Y_ROLE_HEADING) &&
        self.valueText.length == 0) {
        return nil;
    }
    if (self.valueText.length > 0 && [self.labelText isEqualToString:self.valueText]) return nil;
    return self.labelText;
}

- (NSString *)accessibilityTitle {
    if ((self.roleRaw == UI_A11Y_ROLE_BUTTON || self.roleRaw == UI_A11Y_ROLE_SWITCH) &&
        self.labelText.length > 0) {
        return self.labelText;
    }
    return nil;
}

- (id)accessibilityValue {
    // A check box value is always an explicit NSNumber: 0 = off, 1 = on, 2 = mixed.
    if (self.roleRaw == UI_A11Y_ROLE_SWITCH) {
        if ((self.flagsRaw & UI_A11Y_FLAG_CHECKED) != 0u) return @1;
        if ([self.valueText isEqualToString:@"mixed"]) return @2;
        return @0;
    }
    if (self.hasText) return self.valueText; // Termy: an empty text too
    if (self.valueText.length > 0) {
        if (self.roleRaw == UI_A11Y_ROLE_BUTTON && [self.valueText isEqualToString:self.labelText]) {
            return (self.flagsRaw & UI_A11Y_FLAG_CHECKED) != 0u ? @1 : nil;
        }
        return self.valueText;
    }
    if (self.roleRaw == UI_A11Y_ROLE_LABEL || self.roleRaw == UI_A11Y_ROLE_HEADING) {
        return self.labelText.length > 0 ? self.labelText : nil;
    }
    if ((self.flagsRaw & UI_A11Y_FLAG_CHECKED) != 0u) return @1;
    return nil;
}

// The OS may retain a removed object across a later reuse of the same id.
- (void)invalidateElement {
    self.store = nil;
    self.flagsRaw = UI_A11Y_FLAG_DISABLED;
    self.lineH = 0.0f; // Termy: no text either
    self.places = nil;
    self.starts = nil;
    self.toldText = nil;
    [self.childList removeAllObjects];
}

- (BOOL)isAccessibilityEnabled {
    return (self.flagsRaw & UI_A11Y_FLAG_DISABLED) == 0u;
}

- (BOOL)isAccessibilitySelected {
    return (self.flagsRaw & UI_A11Y_FLAG_SELECTED) != 0u;
}

- (BOOL)isAccessibilityExpanded {
    return (self.flagsRaw & UI_A11Y_FLAG_EXPANDED) != 0u;
}

- (BOOL)isAccessibilityFocused {
    UiA11yStore *st = self.store;
    return st != nil && st.focusedId == self.nodeId && self.nodeId != 0uLL;
}

- (void)setAccessibilityFocused:(BOOL)focused {
    if (!focused) return;
    if (self.isField) { [self focusField]; return; } // Termy
    UiA11yStore *st = self.store;
    if (st) [st emitAction:UI_A11Y_ACT_FOCUS nodeId:self.nodeId];
}

- (NSInteger)accessibilityIndex {
    return self.posInSet > 0u ? (NSInteger)(self.posInSet - 1u) : 0;
}

- (NSInteger)accessibilityRowCount {
    if (self.roleRaw == UI_A11Y_ROLE_LIST && self.childList.count > 0) {
        for (UiA11yElement *child in self.childList) {
            if (child.setSize > 0u) return (NSInteger)child.setSize;
        }
        return (NSInteger)self.childList.count;
    }
    return 0;
}

- (id)accessibilityParent {
    UiA11yStore *st = self.store;
    if (!st) return nil;
    if (self.parentId != 0uLL) {
        UiA11yElement *p = st.byId[@(self.parentId)];
        if (p && p != self) return p;
    }
    return st.hostView;
}

- (NSArray *)accessibilityChildren {
    return [self.childList copy];
}

- (NSRect)accessibilityFrame {
    UiA11yStore *st = self.store;
    return st ? [st screenFrameForElement:self] : NSZeroRect;
}

- (BOOL)accessibilityPerformPress {
    UiA11yStore *st = self.store;
    if (!st || !self.isPressable) return NO;
    // Termy: the keyboard for a field, and a click for a button that takes the pointer itself.
    if (self.isField) { [self focusField]; return YES; }
    if ((self.flagsRaw & UI_A11Y_FLAG_BY_POINTER) != 0u) { [st clickElement:self]; return YES; }
    [st emitAction:UI_A11Y_ACT_PRESS nodeId:self.nodeId];
    return YES;
}

- (id)accessibilityHitTest:(NSPoint)point {
    NSArray<UiA11yElement *> *kids = self.childList;
    for (NSInteger i = (NSInteger)kids.count - 1; i >= 0; i--) {
        UiA11yElement *child = kids[(NSUInteger)i];
        id hit = [child accessibilityHitTest:point];
        if (hit) return hit;
    }
    return NSPointInRect(point, [self accessibilityFrame]) ? self : nil;
}

@end

static uint64_t next_update_seq(UiA11yStore *st) {
    st.updateSeq += 1uLL;
    if (st.updateSeq == 0uLL) {
        for (UiA11yElement *el in st.byId.allValues) {
            el.seenSeq = 0uLL;
            el.addedSeq = 0uLL;
        }
        st.updateSeq = 1uLL;
    }
    return st.updateSeq;
}

@implementation UiA11yStore

- (instancetype)initWithView:(NSView *)view cb:(UiA11yActionCb)cb ctx:(void *)ctx {
    self = [super init];
    if (self) {
        _hostView = view;
        _actionCb = cb;
        _actionCtx = ctx;
        _uiScale = 1.0f;
        _focusId = 0uLL;
        _updateSeq = 0uLL;
        _byId = [NSMutableDictionary dictionary];
        _order = [NSMutableArray array];
        _roots = [NSMutableArray array];
        _textFields = [NSMutableSet set];
        _untold = [NSMutableSet set];
    }
    return self;
}

- (NSRect)viewFrameForElement:(UiA11yElement *)el {
    double ax = isfinite(el.relX) ? (double)el.relX : 0.0;
    double ay = isfinite(el.relY) ? (double)el.relY : 0.0;
    uint64_t pid = el.parentId;
    uint32_t depth = 0u;
    while (pid != 0uLL && depth < A11Y_MAX_PARENT_DEPTH) {
        UiA11yElement *p = self.byId[@(pid)];
        if (!p || p == el) break;
        if (isfinite(p.relX)) ax += (double)p.relX;
        if (isfinite(p.relY)) ay += (double)p.relY;
        pid = p.parentId;
        depth++;
    }
    double rw = (isfinite(el.relW) && el.relW > 0.0f) ? (double)el.relW : 0.0;
    double rh = (isfinite(el.relH) && el.relH > 0.0f) ? (double)el.relH : 0.0;
    double sc = (isfinite(self.uiScale) && self.uiScale > 0.0f) ? (double)self.uiScale : 1.0;
    return NSMakeRect(ax * sc, ay * sc, rw * sc, rh * sc);
}

- (NSRect)screenFrameForElement:(UiA11yElement *)el {
    return [self screenRect:[self viewFrameForElement:el]];
}

- (uint64_t)focusedId { return self.appFocusId != 0uLL ? self.appFocusId : self.focusId; }

- (NSRect)screenRect:(NSRect)vr {
    NSView *view = self.hostView;
    if (!view || !view.window) return vr;
    NSRect wr = [view convertRect:vr toView:nil];
    return [view.window convertRectToScreen:wr];
}

- (void)emitAction:(uint32_t)action nodeId:(uint64_t)nodeId {
    if (self.actionCb && nodeId != 0uLL) {
        self.actionCb(self.actionCtx, action, nodeId);
    }
}

// Blood normally sends a forest in declaration order. A parent on the active path
// must precede its child, which proves acyclicity without a second walk. The order
// array retains every element while we replace child lists. A partial update may
// legitimately put a parent later (or omit it); rebuild from scratch in that case.
- (BOOL)linkPreorder {
    UiA11yElement *path[A11Y_MAX_PARENT_DEPTH];
    NSUInteger depth = 0;
    [self.roots removeAllObjects];
    for (UiA11yElement *el in self.order) {
        uint64_t parent = el.parentId;
        if (!parent) {
            depth = 0;
        } else {
            while (depth && path[depth - 1].nodeId != parent) depth--;
            if (!depth) return NO;
        }
        if (depth == A11Y_MAX_PARENT_DEPTH) return NO;
        [el.childList removeAllObjects];
        if (depth) [path[depth - 1].childList addObject:el];
        else [self.roots addObject:el];
        path[depth++] = el;
    }
    return YES;
}

- (void)rebuildLinks {
    if ([self linkPreorder]) return;
    [self.roots removeAllObjects];
    for (UiA11yElement *el in self.order) {
        [el.childList removeAllObjects];
        el.visitState = 0u;
    }
    // O(N) 3-color parent-chain cycle detection (0 = unvisited, 1 = active path, 2 = acyclic).
    // Clears parentId on the broken edge so accessibilityParent and screenFrameForElement: never loop,
    // while leaving unresolved (not-yet-inserted) parentIds intact for future incremental updates.
    NSMutableArray<UiA11yElement *> *path = [NSMutableArray array];
    for (UiA11yElement *start in self.order) {
        UiA11yElement *cur = start;
        if (cur.visitState == 2u) continue;
        [path removeAllObjects];
        while (cur && cur.visitState == 0u) {
            cur.visitState = 1u;
            [path addObject:cur];
            cur = (cur.parentId != 0uLL) ? self.byId[@(cur.parentId)] : nil;
        }
        if (cur && cur.visitState == 1u) {
            cur.parentId = 0uLL;
        }
        for (UiA11yElement *visited in path) {
            visited.visitState = 2u;
        }
    }
    // Link children in strict declaration order (never hash-sorted by nodeId).
    for (UiA11yElement *el in self.order) {
        UiA11yElement *p = (el.parentId != 0uLL) ? self.byId[@(el.parentId)] : nil;
        if (p && p != el) {
            [p.childList addObject:el];
        } else {
            [self.roots addObject:el];
        }
    }
}

@end

#include "termy_a11y_text.inc"

struct UiMacA11y {
    // Retained UiA11yStore via CFBridgingRetain so no ARC strong pointers sit inside calloc memory.
    void         *store_ref;
    atomic_bool   cursor_override;
    bool          cursor_scale_dirty;
    UiCursorRect *cursor_rects;
    size_t        cursor_rect_count;
    size_t        cursor_rect_cap;
};

static inline UiA11yStore *store_of(UiMacA11y *a) {
    return (a && a->store_ref) ? (__bridge UiA11yStore *)a->store_ref : nil;
}

static inline int32_t clamp_round_pt(double v) {
    if (!isfinite(v)) return 0;
    if (v <= -1.0e9) return -1000000000;
    if (v >= 1.0e9) return 1000000000;
    return (int32_t)llround(v);
}

static bool quantize_cursor_rect(NSRect rect, NSRect visible, UiCursorRect *out) {
    NSRect inter = NSIntersectionRect(rect, visible);
    if (NSIsEmptyRect(inter)) return false;
    double r_left = (double)inter.origin.x;
    double r_top = (double)inter.origin.y;
    double r_right = r_left + (double)inter.size.width;
    double r_bottom = r_top + (double)inter.size.height;
    if (!isfinite(r_left) || !isfinite(r_top) || !isfinite(r_right) || !isfinite(r_bottom)) return false;
    int32_t q_left = clamp_round_pt(r_left);
    int32_t q_top = clamp_round_pt(r_top);
    int32_t q_right = clamp_round_pt(r_right);
    int32_t q_bottom = clamp_round_pt(r_bottom);
    if (q_right <= q_left || q_bottom <= q_top) return false;
    out->x = q_left;
    out->y = q_top;
    out->w = q_right - q_left;
    out->h = q_bottom - q_top;
    return true;
}

static int cmp_cursor_rect(const void *pa, const void *pb) {
    const UiCursorRect *ra = (const UiCursorRect *)pa;
    const UiCursorRect *rb = (const UiCursorRect *)pb;
    if (ra->y != rb->y) return ra->y < rb->y ? -1 : 1;
    if (ra->x != rb->x) return ra->x < rb->x ? -1 : 1;
    if (ra->h != rb->h) return ra->h < rb->h ? -1 : 1;
    if (ra->w != rb->w) return ra->w < rb->w ? -1 : 1;
    return 0;
}

// Recomputes the canonical quantized set of visible enabled text-field cursor rects in view
// coordinates. Returns true when the set changed relative to the last stored snapshot.
static bool store_cursor_rects(UiMacA11y *a, UiA11yStore *st, NSView *view, bool apply_to_view) {
    NSUInteger max_n = st.textFields.count;
    UiCursorRect stack_buf[16];
    UiCursorRect *heap_buf = NULL;
    UiCursorRect *buf = stack_buf;
    if (max_n > 16u) {
        if ((size_t)max_n > SIZE_MAX / sizeof(UiCursorRect)) return false;
        heap_buf = malloc((size_t)max_n * sizeof(UiCursorRect));
        if (!heap_buf) return false;
        buf = heap_buf;
    }
    size_t count = 0u;
    NSRect visible = view.visibleRect;
    if (max_n > 0u && !NSIsEmptyRect(visible)) {
        for (UiA11yElement *el in st.textFields) {
            if (el.roleRaw != UI_A11Y_ROLE_TEXT_FIELD || !el.isAccessibilityEnabled) continue;
            UiCursorRect q;
            if (quantize_cursor_rect([st viewFrameForElement:el], visible, &q)) {
                buf[count++] = q;
            }
        }
    }
    if (count > 1u) {
        qsort(buf, count, sizeof(UiCursorRect), cmp_cursor_rect);
        size_t uniq = 1u;
        for (size_t i = 1u; i < count; i++) {
            if (memcmp(&buf[uniq - 1u], &buf[i], sizeof(UiCursorRect)) != 0) {
                buf[uniq++] = buf[i];
            }
        }
        count = uniq;
    }
    bool changed = (count != a->cursor_rect_count) ||
        (count > 0u && memcmp(buf, a->cursor_rects, count * sizeof(UiCursorRect)) != 0);
    if (changed) {
        if (count > a->cursor_rect_cap) {
            UiCursorRect *grown = realloc(a->cursor_rects, count * sizeof(UiCursorRect));
            if (grown) {
                a->cursor_rects = grown;
                a->cursor_rect_cap = count;
            } else {
                a->cursor_rect_count = 0u;
            }
        }
        if (count <= a->cursor_rect_cap) {
            if (count > 0u) memcpy(a->cursor_rects, buf, count * sizeof(UiCursorRect));
            a->cursor_rect_count = count;
        }
    }
    a->cursor_scale_dirty = false;
    if (apply_to_view) {
        for (size_t i = 0u; i < count; i++) {
            NSRect r = NSMakeRect((CGFloat)buf[i].x, (CGFloat)buf[i].y, (CGFloat)buf[i].w, (CGFloat)buf[i].h);
            [view addCursorRect:r cursor:NSCursor.IBeamCursor];
        }
    }
    free(heap_buf);
    return changed;
}

UiMacA11y *ui_mac_a11y_create(void *ns_view_or_null, UiA11yActionCb cb, void *ctx) {
    UiMacA11y *a = calloc(1, sizeof(UiMacA11y));
    if (!a) return NULL;
    @autoreleasepool {
        NSView *view = ns_view_or_null ? (__bridge NSView *)ns_view_or_null : nil;
        UiA11yStore *st = [[UiA11yStore alloc] initWithView:view cb:cb ctx:ctx];
        a->store_ref = (void *)CFBridgingRetain(st);
    }
    return a;
}

// Termy: what a reader does to a field, and to a button that takes the pointer itself.
void ui_mac_a11y_set_hooks(UiMacA11y *a, UiA11yEditCb edit, UiA11yClickCb click) {
    UiA11yStore *st = store_of(a);
    st.editCb = edit;
    st.clickCb = click;
}

// Termy: nobody reads any more.
void ui_mac_a11y_clear(UiMacA11y *a) {
    UiA11yStore *st = store_of(a);
    if (!st) return;
    @autoreleasepool {
        [st forgetAll];
        NSView *view = st.hostView;
        if (a->cursor_rect_count > 0u && view.window) [view.window invalidateCursorRectsForView:view];
        a->cursor_rect_count = 0u;
    }
}

void ui_mac_a11y_set_ui_scale(UiMacA11y *a, float ui_scale) {
    UiA11yStore *st = store_of(a);
    if (!st || !isfinite(ui_scale) || !(ui_scale > 0.0f)) return;
    if (st.uiScale != ui_scale) {
        st.uiScale = ui_scale;
        a->cursor_scale_dirty = true;
    }
}

bool ui_mac_a11y_update(
    UiMacA11y *a,
    const UiA11yNode *nodes, uint64_t node_count,
    const uint64_t *removed, uint64_t removed_count,
    const uint8_t *text_bytes, uint64_t text_len,
    uint64_t focus_id, bool focus_changed
) {
    UiA11yStore *st = store_of(a);
    if (!st) return false;
    if (node_count > 0 && !nodes) return false;
    if (removed_count > 0 && !removed) return false;
    @autoreleasepool {
        uint64_t prev_focus = st.focusedId;
        UiA11yElement *prev_focus_el = (prev_focus != 0uLL) ? st.byId[@(prev_focus)] : nil;
        bool structure_changed = false;
        bool bounds_changed = false;
        bool field_bounds_changed = false;
        bool ancestor_geometry_changed = false;
        NSMutableIndexSet *deleted = nil;
        for (uint64_t i = 0; i < removed_count; i++) {
            NSNumber *key = @(removed[i]);
            UiA11yElement *el = st.byId[key];
            if (el) {
                if (el.roleRaw == UI_A11Y_ROLE_TEXT_FIELD) {
                    field_bounds_changed = true;
                    [st.textFields removeObject:el];
                } else {
                    ancestor_geometry_changed = true;
                }
                if (!deleted) deleted = [NSMutableIndexSet indexSet];
                [deleted addIndex:el.orderIndex];
                [el invalidateElement];
                [st.byId removeObjectForKey:key];
                structure_changed = true;
            }
            if (st.focusId == removed[i]) st.focusId = 0uLL;
            if (st.appFocusId == removed[i]) st.appFocusId = 0uLL;
            if (el) [st.untold removeObject:el];
        }
        if (deleted) {
            NSMutableArray<UiA11yElement *> *order = st.order;
            [order removeObjectsAtIndexes:deleted];
            for (NSUInteger i = deleted.firstIndex; i < order.count; i++) order[i].orderIndex = i;
        }

        NSView *view = st.hostView;
        NSMutableArray<UiA11yElement *> *title_changed_els = nil;
        NSMutableArray<UiA11yElement *> *value_changed_els = nil;
        uint64_t seq = next_update_seq(st);
        NSUInteger distinct_count = 0;
        bool has_new = false;
        bool existing_reordered = false;
        bool full_reordered = false;
        NSUInteger prev_existing_idx = 0;
        bool have_prev_existing = false;
        NSUInteger prev_any_idx = 0;
        bool have_prev_any = false;

        for (uint64_t i = 0; i < node_count; i++) {
            const UiA11yNode *n = &nodes[i];
            if (n->id == 0uLL) continue;
            NSNumber *key = @(n->id);
            UiA11yElement *el = st.byId[key];
            bool is_new = (el == nil);
            if (is_new) {
                has_new = true;
                el = [[UiA11yElement alloc] initWithNodeId:n->id store:st];
                el.orderIndex = st.order.count;
                el.addedSeq = seq;
                st.byId[key] = el;
                [st.order addObject:el];
                structure_changed = true;
            } else if (el.parentId != n->parent) {
                structure_changed = true;
            }
            if (el.seenSeq != seq) {
                el.seenSeq = seq;
                distinct_count++;
                NSUInteger idx = el.orderIndex;
                if (!is_new) {
                    if (have_prev_existing && idx < prev_existing_idx) existing_reordered = true;
                    prev_existing_idx = idx;
                    have_prev_existing = true;
                }
                if (have_prev_any && idx < prev_any_idx) full_reordered = true;
                prev_any_idx = idx;
                have_prev_any = true;
            }
            NSString *next_label = utf8_slice(text_bytes, text_len, n->label_at, n->label_len);
            NSString *next_value = utf8_slice(text_bytes, text_len, n->value_at, n->value_len);
            if (!is_new) {
                if (el.relX != n->x || el.relY != n->y || el.relW != n->w || el.relH != n->h ||
                    el.roleRaw != n->role) {
                    bounds_changed = true;
                }
                if (view) {
                    bool label_diff = ![el.labelText isEqualToString:next_label];
                    bool value_diff = ![el.valueText isEqualToString:next_value];
                    bool checked_diff = ((el.flagsRaw ^ n->flags) & UI_A11Y_FLAG_CHECKED) != 0u;
                    if ((n->role == UI_A11Y_ROLE_BUTTON || n->role == UI_A11Y_ROLE_SWITCH) && label_diff) {
                        if (!title_changed_els) title_changed_els = [NSMutableArray array];
                        [title_changed_els addObject:el];
                    }
                    bool static_text_diff = (n->role == UI_A11Y_ROLE_LABEL || n->role == UI_A11Y_ROLE_HEADING) &&
                                            label_diff && next_value.length == 0;
                    // Termy: a text with a caret is told by tellTexts.
                    if (!el.hasText && (value_diff || checked_diff || static_text_diff)) {
                        if (!value_changed_els) value_changed_els = [NSMutableArray array];
                        [value_changed_els addObject:el];
                    }
                }
            }
            bool was_field = !is_new && (el.roleRaw == UI_A11Y_ROLE_TEXT_FIELD);
            bool is_field = (n->role == UI_A11Y_ROLE_TEXT_FIELD);
            if (was_field || is_field) {
                bool disabled_diff = !is_new && (((el.flagsRaw ^ n->flags) & UI_A11Y_FLAG_DISABLED) != 0u);
                bool geom_diff = is_new || el.parentId != n->parent ||
                    el.relX != n->x || el.relY != n->y || el.relW != n->w || el.relH != n->h;
                if (was_field != is_field || disabled_diff || geom_diff) {
                    field_bounds_changed = true;
                }
                if (is_field && !was_field) [st.textFields addObject:el];
                else if (!is_field && was_field) [st.textFields removeObject:el];
            } else if (is_new || el.parentId != n->parent || el.relX != n->x || el.relY != n->y) {
                ancestor_geometry_changed = true;
            }
            el.parentId = n->parent;
            el.roleRaw = n->role;
            el.flagsRaw = n->flags;
            el.relX = n->x;
            el.relY = n->y;
            el.relW = n->w;
            el.relH = n->h;
            el.posInSet = n->pos_in_set;
            el.setSize = n->set_size;
            el.labelText = next_label;
            // Termy
            [el takeNode:n bytes:text_bytes total:text_len value:next_value];
            el.valueText = next_value;
            if ((n->flags & UI_A11Y_FLAG_FOCUSED) != 0u) st.appFocusId = n->id;
            else if (st.appFocusId == n->id) st.appFocusId = 0uLL;
            if (el.textIsUntold) [st.untold addObject:el];
            else if (el.hasText || el.toldText) [el rememberText];
        }

        if (distinct_count == st.order.count && full_reordered) {
            uint64_t rseq = next_update_seq(st);
            NSMutableArray<UiA11yElement *> *rebuilt = [NSMutableArray arrayWithCapacity:st.order.count];
            for (uint64_t i = 0; i < node_count; i++) {
                if (nodes[i].id == 0uLL) continue;
                NSNumber *k = @(nodes[i].id);
                UiA11yElement *el = st.byId[k];
                if (!el || el.seenSeq == rseq) continue;
                el.seenSeq = rseq;
                el.orderIndex = rebuilt.count;
                [rebuilt addObject:el];
            }
            st.order = rebuilt;
            structure_changed = true;
        } else if (existing_reordered || full_reordered) {
            if (existing_reordered) {
                NSMutableArray<NSNumber *> *slots = [NSMutableArray array];
                for (NSUInteger idx = 0; idx < st.order.count; idx++) {
                    UiA11yElement *el = st.order[idx];
                    if (el && el.seenSeq == seq && el.addedSeq != seq) {
                        [slots addObject:@(idx)];
                    }
                }
                uint64_t eseq = next_update_seq(st);
                NSUInteger out_pos = 0;
                for (uint64_t i = 0; i < node_count && out_pos < slots.count; i++) {
                    if (nodes[i].id == 0uLL) continue;
                    NSNumber *k = @(nodes[i].id);
                    UiA11yElement *el = st.byId[k];
                    if (!el || el.addedSeq == seq || el.seenSeq == eseq) continue;
                    el.seenSeq = eseq;
                    NSUInteger slot = slots[out_pos++].unsignedIntegerValue;
                    st.order[slot] = el;
                    el.orderIndex = slot;
                }
            }
            if (has_new && full_reordered) {
                uint64_t nseq = next_update_seq(st);
                NSMutableDictionary<NSNumber *, NSMutableArray<UiA11yElement *> *> *before = [NSMutableDictionary dictionary];
                NSMutableArray<UiA11yElement *> *pending_new = [NSMutableArray array];
                for (uint64_t i = 0; i < node_count; i++) {
                    if (nodes[i].id == 0uLL) continue;
                    NSNumber *k = @(nodes[i].id);
                    UiA11yElement *el = st.byId[k];
                    if (!el || el.seenSeq == nseq) continue;
                    el.seenSeq = nseq;
                    if (el.addedSeq == seq) {
                        [pending_new addObject:el];
                    } else if (pending_new.count > 0) {
                        before[k] = pending_new;
                        pending_new = [NSMutableArray array];
                    }
                }
                NSMutableArray<UiA11yElement *> *rebuilt = [NSMutableArray arrayWithCapacity:st.order.count];
                for (UiA11yElement *el in st.order) {
                    if (el.addedSeq == seq) continue;
                    for (UiA11yElement *added in before[@(el.nodeId)]) {
                        added.orderIndex = rebuilt.count;
                        [rebuilt addObject:added];
                    }
                    el.orderIndex = rebuilt.count;
                    [rebuilt addObject:el];
                }
                for (UiA11yElement *added in pending_new) {
                    added.orderIndex = rebuilt.count;
                    [rebuilt addObject:added];
                }
                st.order = rebuilt;
            }
            structure_changed = true;
        }

        if (structure_changed) [st rebuildLinks];
        if (!view || !view.window) {
            a->cursor_rect_count = 0u;
        } else if (!atomic_load_explicit(&a->cursor_override, memory_order_acquire) &&
                   (field_bounds_changed || a->cursor_scale_dirty ||
                    (ancestor_geometry_changed && st.textFields.count > 0u))) {
            if (store_cursor_rects(a, st, view, false)) {
                [view.window invalidateCursorRectsForView:view];
            }
        }

        if (focus_changed) st.focusId = (focus_id != 0uLL && st.byId[@(focus_id)] != nil) ? focus_id : 0uLL;
        uint64_t next_focus = st.focusedId;
        UiA11yElement *next_focus_el = (next_focus != 0uLL) ? st.byId[@(next_focus)] : nil;
        bool did_focus_change = (next_focus != prev_focus) || (next_focus_el != prev_focus_el);

        if (view) {
            if (structure_changed || bounds_changed) {
                a11y_post(view, NSAccessibilityLayoutChangedNotification, nil);
            }
            for (UiA11yElement *tel in title_changed_els) {
                a11y_post(tel, NSAccessibilityTitleChangedNotification, nil);
            }
            for (UiA11yElement *vel in value_changed_els) {
                a11y_post(vel, NSAccessibilityValueChangedNotification, nil);
            }
            [st tellTexts];
            if (did_focus_change) {
                id target = next_focus_el ? (id)next_focus_el : (id)view;
                a11y_post(target, NSAccessibilityFocusedUIElementChangedNotification, nil);
            }
        }
    }
    return true;
}

bool ui_mac_a11y_announce(UiMacA11y *a, const uint8_t *text, uint64_t text_len, bool polite) {
    UiA11yStore *st = store_of(a);
    if (!st || !text || text_len == 0u) return false;
    bool posted = false;
    @autoreleasepool {
        uint32_t clamped = text_len > UINT32_MAX ? UINT32_MAX : (uint32_t)text_len;
        NSString *msg = utf8_slice(text, text_len, 0u, clamped);
        if (msg.length == 0) return false;
        NSView *view = st.hostView;
        if (view && view.window) {
            NSAccessibilityPriorityLevel prio = polite
                ? NSAccessibilityPriorityMedium
                : NSAccessibilityPriorityHigh;
            NSDictionary *info = @{
                NSAccessibilityAnnouncementKey: msg,
                NSAccessibilityPriorityKey: @(prio),
            };
            a11y_post(view.window, NSAccessibilityAnnouncementRequestedNotification, info);
            posted = true;
        }
    }
    return posted;
}

// Cursor rects follow the same committed bounds as accessibility hit testing.
// No global NSCursor changes, even during a modal tracking loop.
void ui_mac_a11y_reset_cursor_rects(UiMacA11y *a) {
    UiA11yStore *st = store_of(a);
    NSView *view = st.hostView;
    if (!view || !view.window) return;
    (void)store_cursor_rects(a, st, view, true);
}

void ui_mac_a11y_set_cursor_override(UiMacA11y *a, bool active) {
    if (!a) return;
    atomic_store_explicit(&a->cursor_override, active, memory_order_release);
}

void ui_mac_a11y_sync_cursor_rects(UiMacA11y *a) {
    UiA11yStore *st = store_of(a);
    if (!st) return;
    NSView *view = st.hostView;
    if (!view || !view.window) {
        a->cursor_rect_count = 0u;
        return;
    }
    (void)store_cursor_rects(a, st, view, false);
}

void *ui_mac_a11y_root_children(UiMacA11y *a) {
    UiA11yStore *st = store_of(a);
    if (!st) return NULL;
    return (__bridge void *)st.roots;
}

void *ui_mac_a11y_focused_element(UiMacA11y *a) {
    UiA11yStore *st = store_of(a);
    if (!st || st.focusedId == 0uLL) return NULL;
    UiA11yElement *el = st.byId[@(st.focusedId)];
    return el ? (__bridge void *)el : NULL;
}

void *ui_mac_a11y_hit_test(UiMacA11y *a, float screen_x, float screen_y) {
    UiA11yStore *st = store_of(a);
    if (!st) return NULL;
    NSPoint pt = NSMakePoint((CGFloat)screen_x, (CGFloat)screen_y);
    NSArray<UiA11yElement *> *roots = st.roots;
    for (NSInteger i = (NSInteger)roots.count - 1; i >= 0; i--) {
        UiA11yElement *r = roots[(NSUInteger)i];
        id hit = [r accessibilityHitTest:pt];
        if (hit) return (__bridge void *)hit;
    }
    return NULL;
}

uint64_t ui_mac_a11y_node_count(UiMacA11y *a) {
    UiA11yStore *st = store_of(a);
    return st ? (uint64_t)st.byId.count : 0uLL;
}

void ui_mac_a11y_detach(UiMacA11y *a) {
    UiA11yStore *st = store_of(a);
    if (!st) return;
    st.hostView = nil;
    st.actionCb = NULL;
    st.actionCtx = NULL;
    st.editCb = NULL;
    st.clickCb = NULL;
    a->cursor_rect_count = 0u;
}

void ui_mac_a11y_destroy(UiMacA11y *a) {
    if (!a) return;
    @autoreleasepool {
        if (a->store_ref) {
            UiA11yStore *st = (UiA11yStore *)CFBridgingRelease(a->store_ref);
            a->store_ref = NULL;
            st.hostView = nil;
            st.actionCb = NULL;
            st.actionCtx = NULL;
            st.editCb = NULL;
            st.clickCb = NULL;
            [st forgetAll];
        }
    }
    free(a->cursor_rects);
    free(a);
}
