// Termy: a window's frame, state and place: the traffic lights in the tab band, moving by the band,
// full screen, attention, the desktop's screens, and how the next window opens. Part of shell_mac.m,
// which includes it after termy_notes.inc. Main thread only.

// --- The traffic lights ----------------------------------------------------------------------

// Where the close button's top left goes in a tabbed window, as crate::chrome::LIGHTS: centred down
// the 36 point band, 16 points in.
#define MAC_LIGHTS_X 16.0
#define MAC_LIGHTS_Y 11.0

static char g_lights_key; // set on a window whose lights Termy places
static bool g_placing_lights = false;

static void place_lights_in(NSWindow *win);

// AppKit lays a titlebar out again whenever it likes and puts the buttons back (on every title or
// appearance change since macOS 26), so the lights go where they belong after each -layout of the
// two views that hold them. The hook goes on the views' own class, under any subclass KVO made.
static void hook_lights_layout(NSView *view) {
    static NSMutableSet<NSString *> *hooked;
    if (!hooked) hooked = [[NSMutableSet alloc] init];
    Class cls = object_getClass(view);
    while (cls && [NSStringFromClass(cls) hasPrefix:@"NSKVONotifying_"]) cls = class_getSuperclass(cls);
    if (!cls || [hooked containsObject:NSStringFromClass(cls)]) return;
    [hooked addObject:NSStringFromClass(cls)];
    SEL sel = @selector(layout);
    Method method = class_getInstanceMethod(cls, sel);
    if (!method) return;
    typedef void (*LayoutImp)(id, SEL);
    // The class's own -layout, or its parent's when it has none: calling that is what it does today.
    LayoutImp original = (LayoutImp)method_getImplementation(method);
    IMP hook = imp_implementationWithBlock(^(NSView *self) {
        original(self, sel);
        NSWindow *win = self.window;
        if (win && !g_placing_lights && objc_getAssociatedObject(win, &g_lights_key)) place_lights_in(win);
    });
    class_replaceMethod(cls, sel, hook, method_getTypeEncoding(method));
}

static void place_lights_in(NSWindow *win) {
    if (g_placing_lights || (win.styleMask & NSWindowStyleMaskFullScreen) != 0u) return;
    NSButton *close = [win standardWindowButton:NSWindowCloseButton];
    NSButton *mini = [win standardWindowButton:NSWindowMiniaturizeButton];
    NSButton *zoom = [win standardWindowButton:NSWindowZoomButton];
    NSView *parent = close.superview;
    NSView *container = parent.superview;
    if (!close || !mini || !zoom || !container) return;
    hook_lights_layout(parent);
    hook_lights_layout(container);
    g_placing_lights = true;
    CGFloat pitch = fabs(mini.frame.origin.x - close.frame.origin.x);
    NSRect frame = container.frame;
    frame.size.height = close.frame.size.height + 2.0 * MAC_LIGHTS_Y;
    frame.origin.y = win.frame.size.height - frame.size.height;
    container.frame = frame;
    [close setFrameOrigin:NSMakePoint(MAC_LIGHTS_X, MAC_LIGHTS_Y)];
    [mini setFrameOrigin:NSMakePoint(MAC_LIGHTS_X + pitch, MAC_LIGHTS_Y)];
    [zoom setFrameOrigin:NSMakePoint(MAC_LIGHTS_X + 2.0 * pitch, MAC_LIGHTS_Y)];
    g_placing_lights = false;
}

static void hold_lights(NSWindow *win) {
    objc_setAssociatedObject(win, &g_lights_key, @YES, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
    place_lights_in(win);
}

// --- Full screen, and hearing of every change ------------------------------------------------

typedef enum : uint8_t { MAC_WINDOWED, MAC_ENTERING, MAC_FULL_SCREEN, MAC_EXITING } MacFullScreen;

// In full screen AppKit keeps the titlebar in a window of its own, which slides in with the menu
// bar. That window, and the view that holds its buttons.
static NSWindow *detached_titlebar(NSWindow *win, NSView **container_out) {
    NSButton *close = [win standardWindowButton:NSWindowCloseButton];
    NSWindow *bar = close.window;
    if (!bar || bar == win) return nil;
    NSView *parent = close.superview;
    NSView *grandparent = parent.superview;
    *container_out = (grandparent && grandparent.window == bar) ? grandparent : parent;
    return bar;
}

// Watches one tabbed window: where it is, how large, and which way full screen it goes. Each change
// is a UI_NOTE_MOVED, on which the app reads the state and the placement again.
@interface UiFrameWatch : NSObject {
@public
    MacFullScreen _full;
@private
    uint64_t _shell;
    __weak NSWindow *_window;
    __weak NSWindow *_titlebar;
}
- (instancetype)initWithWindow:(NSWindow *)window shell:(uint64_t)shell;
- (void)stop;
@end

@implementation UiFrameWatch
- (instancetype)initWithWindow:(NSWindow *)window shell:(uint64_t)shell {
    self = [super init];
    if (!self) return nil;
    _window = window;
    _shell = shell;
    _full = (window.styleMask & NSWindowStyleMaskFullScreen) != 0u ? MAC_FULL_SCREEN : MAC_WINDOWED;
    NSNotificationCenter *center = [NSNotificationCenter defaultCenter];
    for (NSNotificationName name in @[ NSWindowDidMoveNotification, NSWindowDidResizeNotification, NSWindowDidMiniaturizeNotification,
                                       NSWindowDidDeminiaturizeNotification, NSWindowDidChangeScreenNotification,
                                       NSWindowDidChangeBackingPropertiesNotification ]) {
        [center addObserver:self selector:@selector(moved:) name:name object:window];
    }
    [center addObserver:self selector:@selector(willEnter:) name:NSWindowWillEnterFullScreenNotification object:window];
    [center addObserver:self selector:@selector(didEnter:) name:NSWindowDidEnterFullScreenNotification object:window];
    [center addObserver:self selector:@selector(willExit:) name:NSWindowWillExitFullScreenNotification object:window];
    [center addObserver:self selector:@selector(didExit:) name:NSWindowDidExitFullScreenNotification object:window];
    [center addObserver:self selector:@selector(failed:) name:@UI_MAC_WINDOW_DID_FAIL_TO_ENTER_FULLSCREEN_NOTIFICATION object:window];
    [center addObserver:self selector:@selector(failed:) name:@UI_MAC_WINDOW_DID_FAIL_TO_EXIT_FULLSCREEN_NOTIFICATION object:window];
    [window addObserver:self forKeyPath:@"contentLayoutRect" options:0 context:NULL];
    return self;
}
- (void)stop {
    [[NSNotificationCenter defaultCenter] removeObserver:self];
    [_window removeObserver:self forKeyPath:@"contentLayoutRect" context:NULL];
    _window = nil;
}
- (void)changed { mac_note_to(_shell, UI_NOTE_MOVED, 0, 0, nil); }
- (void)moved:(NSNotification *)n {
    (void)n;
    NSWindow *win = _window;
    if (win && _full == MAC_WINDOWED) place_lights_in(win);
    [self changed];
}
- (void)willEnter:(NSNotification *)n { (void)n; [self becomes:MAC_ENTERING]; }
- (void)didEnter:(NSNotification *)n { (void)n; [self becomes:MAC_FULL_SCREEN]; }
- (void)willExit:(NSNotification *)n { (void)n; [self becomes:MAC_EXITING]; }
- (void)didExit:(NSNotification *)n { (void)n; [self becomes:MAC_WINDOWED]; }
- (void)failed:(NSNotification *)n {
    (void)n;
    [self becomes:(_window.styleMask & NSWindowStyleMaskFullScreen) != 0u ? MAC_FULL_SCREEN : MAC_WINDOWED];
}
- (void)becomes:(MacFullScreen)full {
    _full = full;
    NSWindow *win = _window;
    [self watchTitlebar:full == MAC_FULL_SCREEN ? win : nil];
    if (win && full == MAC_WINDOWED) place_lights_in(win);
    [self changed];
}
// The titlebar sliding in or out over a full screen window.
- (void)watchTitlebar:(NSWindow *)win {
    NSNotificationCenter *center = [NSNotificationCenter defaultCenter];
    NSWindow *old = _titlebar;
    if (old) {
        for (NSNotificationName name in @[ NSWindowDidMoveNotification, NSWindowDidResizeNotification, NSWindowDidChangeOcclusionStateNotification ]) {
            [center removeObserver:self name:name object:old];
        }
    }
    [center removeObserver:self name:NSViewFrameDidChangeNotification object:nil];
    NSView *container = nil;
    NSWindow *bar = win ? detached_titlebar(win, &container) : nil;
    _titlebar = bar;
    if (!bar) return;
    for (NSNotificationName name in @[ NSWindowDidMoveNotification, NSWindowDidResizeNotification, NSWindowDidChangeOcclusionStateNotification ]) {
        [center addObserver:self selector:@selector(titlebarMoved:) name:name object:bar];
    }
    if (container) [center addObserver:self selector:@selector(titlebarMoved:) name:NSViewFrameDidChangeNotification object:container];
}
- (void)titlebarMoved:(NSNotification *)n {
    (void)n;
    if (_full == MAC_FULL_SCREEN) [self changed];
}
- (void)observeValueForKeyPath:(NSString *)path ofObject:(id)object change:(NSDictionary *)change context:(void *)context {
    (void)path; (void)object; (void)change; (void)context;
    if (_full == MAC_FULL_SCREEN) [self changed];
}
@end

// The points the menu bar and titlebar cover at the top of a full screen window while they show, by
// Rune's rules: nothing that is off to the side, far from the top edge or half the window high.
static CGFloat full_screen_top_inset(NSWindow *win) {
    NSRect frame = win.frame;
    if (frame.size.width <= 0.0 || frame.size.height <= 0.0) return 0.0;
    CGFloat top = NSMaxY(frame), most = frame.size.height * 0.5;
    CGFloat inset = 0.0;
    NSView *container = nil;
    NSWindow *bar = detached_titlebar(win, &container);
    if (bar) {
        if (!bar.isVisible || bar.alphaValue <= 0.0) return 0.0;
        if (container && (container.isHiddenOrHasHiddenAncestor || container.alphaValue <= 0.0)) return 0.0;
        NSRect at = container ? [bar convertRectToScreen:[container convertRect:container.bounds toView:nil]] : bar.frame;
        if (at.size.width <= 0.0 || at.size.height <= 0.0) return 0.0;
        if (NSMaxX(at) <= frame.origin.x || at.origin.x >= NSMaxX(frame)) return 0.0;
        if (NSMaxY(at) < top - fmax([NSApp mainMenu].menuBarHeight + 24.0, 64.0)) return 0.0;
        inset = top - at.origin.y;
    } else {
        inset = frame.size.height - NSMaxY(win.contentLayoutRect);
    }
    return isfinite(inset) && inset > 0.0 && inset < most ? inset : 0.0;
}

static bool window_maximized(NSWindow *win) {
    const NSWindowStyleMask needs = NSWindowStyleMaskTitled | NSWindowStyleMaskResizable;
    return (win.styleMask & needs) == needs && win.isZoomed;
}

static bool window_full_screen(const MacShell *s) {
    if (s->frame_watch) return s->frame_watch->_full == MAC_ENTERING || s->frame_watch->_full == MAC_FULL_SCREEN;
    return (s->window.styleMask & NSWindowStyleMaskFullScreen) != 0u;
}

uint64_t blood_ui_window_state(uint64_t host, float *out, uint64_t out_len) {
    BORROW_SHELL(s, host);
    if (!s || s->headless || !s->window || !out || out_len < 3u) return 0u;
    NSWindow *win = s->window;
    CGFloat per_point = s->ui_scale > 0.0f ? (CGFloat)s->ui_scale : 1.0;
    bool full = window_full_screen(s);
    bool full_mask = (win.styleMask & NSWindowStyleMaskFullScreen) != 0u;
    out[0] = out[1] = out[2] = 0.0f;
    NSButton *zoom = [win standardWindowButton:NSWindowZoomButton];
    if (!full && !full_mask && zoom.window == win && !zoom.isHiddenOrHasHiddenAncestor) {
        out[0] = (float)(NSMaxX([zoom convertRect:zoom.bounds toView:nil]) / per_point);
    }
    if (full && full_mask && (!s->frame_watch || s->frame_watch->_full == MAC_FULL_SCREEN)) {
        out[2] = (float)(full_screen_top_inset(win) / per_point);
    }
    return 1u | (full ? 2u : 0u) | (window_maximized(win) ? 4u : 0u);
}

// --- Moving, minimizing, raising -------------------------------------------------------------

// AppKit draws every window's frame and resizes it.
uint64_t blood_ui_start_resize(uint64_t host, uint64_t edge) { (void)host; (void)edge; return 0u; }
uint64_t blood_ui_window_menu(uint64_t host) { (void)host; return 0u; }

uint64_t blood_ui_start_drag(uint64_t host) {
    BORROW_SHELL(s, host);
    if (!s || s->headless || !s->window || !s->press_event || ([NSEvent pressedMouseButtons] & 1u) == 0u) return 0u;
    NSEvent *press = s->press_event;
    s->press_event = nil;
    s->left_drag_owner = 0u;
    // The window server moves the window from here and keeps the release to itself. The app gets one
    // outside the window, so that nothing under the pointer is clicked, and not a second.
    s->drag_released = true;
    inbox_push(s, (HostEvent){ .kind = UI_INBOX_EV_UP, .a = -16, .b = -16, .t_ns = shell_now_ns(s) });
    [s->window performWindowDragWithEvent:press];
    post_wakeup_event();
    return 1u;
}

uint64_t blood_ui_titlebar_double_click(uint64_t host) {
    BORROW_SHELL(s, host);
    if (!s || s->headless || !s->window || s->is_panel) return 0u;
    NSString *action = [[NSUserDefaults standardUserDefaults] stringForKey:@"AppleActionOnDoubleClick"];
    if ([action isEqualToString:@"None"]) return 1u;
    if ([action isEqualToString:@"Minimize"]) {
        [s->window miniaturize:nil];
    } else if (!window_full_screen(s)) {
        [s->window zoom:nil];
    }
    return 1u;
}

uint64_t blood_ui_minimize(uint64_t host) {
    BORROW_SHELL(s, host);
    if (!s || s->headless || !s->window || s->is_panel) return 0u;
    if (!s->window.isMiniaturized) [s->window miniaturize:nil];
    return 1u;
}

uint64_t blood_ui_raise(uint64_t host) {
    BORROW_SHELL(s, host);
    if (!s || s->headless || !s->window) return 0u;
    if (s->window.isMiniaturized) [s->window deminiaturize:nil];
    [NSApp activateIgnoringOtherApps:YES];
    [s->window makeKeyAndOrderFront:nil];
    return 1u;
}

uint64_t blood_ui_activate(uint64_t host, const uint8_t *token, uint64_t len) {
    (void)token; (void)len;
    return blood_ui_raise(host);
}

// The Dock icon bounces once; it is the app's, so one request stands for every window.
uint64_t blood_ui_request_attention(uint64_t host, uint64_t on) {
    static NSInteger request = 0;
    BORROW_SHELL(s, host);
    if (!s || s->headless || !s->window || on > 1u) return 0u;
    if (request != 0) [NSApp cancelUserAttentionRequest:request];
    request = on ? [NSApp requestUserAttention:NSInformationalRequest] : 0;
    return 1u;
}

uint64_t blood_ui_set_represented_file(uint64_t host, const uint8_t *path, uint64_t len) {
    BORROW_SHELL(s, host);
    if (!s || (len > 0u && !path)) return 0u;
    if (s->headless || !s->window) return 1u;
    @autoreleasepool {
        NSString *file = len > 0u ? [[NSString alloc] initWithBytes:path length:(NSUInteger)len encoding:NSUTF8StringEncoding] : nil;
        s->window.representedURL = file.length > 0u ? [NSURL fileURLWithPath:file] : nil;
    }
    return 1u;
}

// --- The desktop -----------------------------------------------------------------------------

// Rune's physical desktop pixels on macOS: AppKit's points from the main screen's top left, times
// the scale of the screen in question.
static int64_t to_px(double points, double scale) { return (int64_t)llround(points * scale); }

static double main_screen_height(void) { return CGDisplayBounds(CGMainDisplayID()).size.height; }

static NSScreen *screen_of(CGDirectDisplayID display) {
    for (NSScreen *screen in NSScreen.screens) {
        if ([(NSNumber *)screen.deviceDescription[@"NSScreenNumber"] unsignedIntValue] == display) return screen;
    }
    return nil;
}

static double display_scale(CGDirectDisplayID display) {
    NSScreen *screen = screen_of(display);
    return screen && screen.backingScaleFactor > 0.0 ? (double)screen.backingScaleFactor : 1.0;
}

uint64_t blood_ui_placement(uint64_t host, int64_t *out, uint64_t out_len) {
    BORROW_SHELL(s, host);
    if (!s || s->headless || !s->window || !out || out_len < 20u) return 0u;
    NSWindow *win = s->window;
    double scale = win.backingScaleFactor > 0.0 ? (double)win.backingScaleFactor : 1.0;
    double height = main_screen_height();
    NSRect frame = win.frame;
    NSRect content = [win contentRectForFrameRect:frame];
    memset(out, 0, 20u * sizeof(out[0]));
    out[0] = to_px(frame.origin.x, scale);
    out[1] = to_px(height - NSMaxY(frame), scale);
    out[2] = to_px(content.origin.x, scale);
    out[3] = to_px(height - NSMaxY(content), scale);
    out[4] = to_px(content.size.width, scale);
    out[5] = to_px(content.size.height, scale);
    out[6] = llround(scale * 1.0e6);
    int64_t bits = (window_maximized(win) ? 1 : 0) | (win.isMiniaturized ? 2 : 0) | (window_full_screen(s) ? 4 : 0);
    NSScreen *screen = win.screen;
    NSScreen *primary = NSScreen.screens.firstObject;
    if (screen && primary) {
        CGDirectDisplayID display = [(NSNumber *)screen.deviceDescription[@"NSScreenNumber"] unsignedIntValue];
        double on = screen.backingScaleFactor > 0.0 ? (double)screen.backingScaleFactor : 1.0;
        CGRect bounds = CGDisplayBounds(display);
        out[12] = to_px(bounds.origin.x, on);
        out[13] = to_px(bounds.origin.y, on);
        out[14] = to_px(bounds.size.width, on);
        out[15] = to_px(bounds.size.height, on);
        NSRect area = screen.visibleFrame;
        out[16] = to_px(area.origin.x, on);
        out[17] = to_px(primary.frame.size.height - NSMaxY(area), on);
        out[18] = to_px(area.size.width, on);
        out[19] = to_px(area.size.height, on);
        bits |= 16 | 32;
    }
    out[7] = bits;
    return 20u;
}

#define MAC_MAX_DISPLAYS 16u

uint64_t blood_ui_displays(int64_t *out, uint64_t out_len, uint8_t *names, uint64_t names_len) {
    if (!out || ![NSThread isMainThread]) return 0u;
    CGDirectDisplayID ids[MAC_MAX_DISPLAYS];
    uint32_t count = 0u;
    if (CGGetActiveDisplayList(MAC_MAX_DISPLAYS, ids, &count) != kCGErrorSuccess) return 0u;
    uint64_t written = 0u, at = 0u;
    @autoreleasepool {
        for (uint32_t i = 0u; i < count && (written + 1u) * 6u <= out_len; i++) {
            double scale = display_scale(ids[i]);
            CGRect bounds = CGDisplayBounds(ids[i]);
            // winit's name for a screen, which saved placements may hold.
            char name[32];
            size_t len = (size_t)snprintf(name, sizeof(name), "Monitor #%u", CGDisplayModelNumber(ids[i]));
            if (!names || at + len > names_len) len = 0u;
            if (len > 0u) memcpy(names + at, name, len);
            at += len;
            int64_t *d = out + written * 6u;
            d[0] = to_px(bounds.origin.x, scale);
            d[1] = to_px(bounds.origin.y, scale);
            d[2] = to_px(bounds.size.width, scale);
            d[3] = to_px(bounds.size.height, scale);
            d[4] = llround(scale * 1.0e6);
            d[5] = (int64_t)len * 2 + (ids[i] == CGMainDisplayID() ? 1 : 0);
            written++;
        }
    }
    return written;
}

// --- How the next window opens ---------------------------------------------------------------

typedef struct { bool set, placed, inactive, transparent, maximized, full_screen; int64_t x, y, w, h; } MacNextWindow;
static MacNextWindow g_next_window;

uint64_t blood_ui_next_window(const int64_t *options, uint64_t len) {
    if (!options || len < 5u) return 0u;
    int64_t bits = options[0];
    g_next_window = (MacNextWindow){
        .set = true, .placed = (bits & 1) != 0, .inactive = (bits & 2) != 0, .transparent = (bits & 4) != 0,
        .maximized = (bits & 8) != 0, .full_screen = (bits & 16) != 0,
        .x = options[1], .y = options[2], .w = options[3], .h = options[4],
    };
    return 1u;
}

// The points a pixel at (x, y) of the desktop is worth: the scale of the screen it is on, the main
// screen's first where two overlap in pixels, else of the nearest.
static double scale_at(int64_t x, int64_t y) {
    CGDirectDisplayID ids[MAC_MAX_DISPLAYS];
    uint32_t count = 0u;
    double preferred = NSScreen.mainScreen.backingScaleFactor > 0.0 ? (double)NSScreen.mainScreen.backingScaleFactor : 1.0;
    if (CGGetActiveDisplayList(MAC_MAX_DISPLAYS, ids, &count) != kCGErrorSuccess) return preferred;
    double best = preferred, best_away = INFINITY;
    for (uint32_t i = 0u; i < count; i++) {
        double scale = display_scale(ids[i]);
        CGRect b = CGDisplayBounds(ids[i]);
        double left = b.origin.x * scale, top = b.origin.y * scale;
        double right = left + b.size.width * scale, bottom = top + b.size.height * scale;
        double dx = fmax(fmax(left - (double)x, (double)x - right), 0.0);
        double dy = fmax(fmax(top - (double)y, (double)y - bottom), 0.0);
        // On the far edges is on the next screen.
        double away = dx * dx + dy * dy + (((double)x == right || (double)y == bottom) ? 0.5 : 0.0);
        if (away < best_away || (away == best_away && scale == preferred && best != preferred)) {
            best_away = away;
            best = scale;
        }
    }
    return best;
}

// The size the next window opens with, in points, before it is made.
static void next_window_size(uint32_t *w_pt, uint32_t *h_pt) {
    const MacNextWindow *n = &g_next_window;
    if (!n->set || !n->placed || n->w <= 0 || n->h <= 0) return;
    double scale = scale_at(n->x, n->y);
    *w_pt = (uint32_t)fmin(fmax(round((double)n->w / scale), 1.0), 16384.0);
    *h_pt = (uint32_t)fmin(fmax(round((double)n->h / scale), 1.0), 16384.0);
}

static void next_window_place(NSWindow *win) {
    const MacNextWindow *n = &g_next_window;
    if (!n->set || !n->placed) {
        [win center];
        return;
    }
    double scale = scale_at(n->x, n->y);
    [win setFrameOrigin:NSMakePoint((double)n->x / scale, main_screen_height() - (double)n->y / scale - win.frame.size.height)];
}

// What waits for the window to be on screen.
static void mac_first_show(MacShell *s) {
    bool zoom = s->open_maximized, full = s->open_full_screen;
    s->open_maximized = false;
    s->open_full_screen = false;
    if (zoom && !s->window.isZoomed) [s->window zoom:nil];
    if (full && (s->window.styleMask & NSWindowStyleMaskFullScreen) == 0u) [s->window toggleFullScreen:nil];
}

// The app's bundle names it to the desktop; this is what its tab groups go by.
static NSString *g_app_id = nil;

uint64_t blood_ui_set_app_id(const uint8_t *id, uint64_t len) {
    if (!id || len == 0u) return 0u;
    NSString *name = [[NSString alloc] initWithBytes:id length:(NSUInteger)len encoding:NSUTF8StringEncoding];
    if (!name) return 0u;
    g_app_id = name;
    return 1u;
}

// macOS has one selection and one clipboard.
uint64_t blood_ui_primary_read(uint64_t host, uint8_t *out, uint64_t cap) { (void)host; (void)out; (void)cap; return 0u; }
uint64_t blood_ui_primary_write(uint64_t host, const uint8_t *text, uint64_t len) { (void)host; (void)text; (void)len; return 0u; }
