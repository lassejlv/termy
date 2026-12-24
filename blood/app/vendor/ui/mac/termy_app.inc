// Termy: what is behind a window, alerts, native tabs and the Dock tile. Part of shell_mac.m, which
// includes it after termy_menu.inc. Main thread only.

// --- Transparency and the material behind the window -----------------------------------------

uint64_t blood_ui_reduced_transparency(void) {
    return [NSWorkspace sharedWorkspace].accessibilityDisplayShouldReduceTransparency ? 1u : 0u;
}

static void apply_backdrop(MacShell *s) {
    if (s->headless || !s->window || s->is_panel || !s->metal_view) return;
    NSView *root = s->window.contentView;
    if (s->backdrop && !s->backdrop_view) {
        NSVisualEffectView *view = [[NSVisualEffectView alloc] initWithFrame:root.bounds];
        view.material = NSVisualEffectMaterialPopover;
        view.blendingMode = NSVisualEffectBlendingModeBehindWindow;
        view.state = NSVisualEffectStateActive;
        view.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
        [root addSubview:view positioned:NSWindowBelow relativeTo:s->metal_view];
        s->backdrop_view = view;
    }
    s->backdrop_view.hidden = !s->backdrop;
    bool clear = s->transparent || s->backdrop;
    s->content_bg.hidden = clear;
    s->window.opaque = !clear;
    s->window.backgroundColor = clear ? [NSColor clearColor] : [NSColor windowBackgroundColor];
    [s->window invalidateShadow];
}

uint64_t blood_ui_set_transparent(uint64_t host, uint64_t on) {
    BORROW_SHELL(s, host);
    if (!s || on > 1u) return 0u;
    if (s->transparent == (on != 0u)) return 1u;
    s->transparent = on != 0u;
    apply_backdrop(s);
    return 1u;
}

// Rune's El::system_material(Popover) over the whole window. Not granted while the person asks for
// less transparency.
uint64_t blood_ui_set_backdrop(uint64_t host, uint64_t kind) {
    BORROW_SHELL(s, host);
    if (!s || kind > 1u || s->headless || s->is_panel) return 0u;
    bool want = kind == 1u && blood_ui_reduced_transparency() == 0u;
    if (s->backdrop != want) {
        s->backdrop = want;
        apply_backdrop(s);
    }
    return want ? 1u : 0u;
}

// --- Alerts ----------------------------------------------------------------------------------

typedef enum { ALERT_NORMAL, ALERT_DEFAULT, ALERT_CANCEL, ALERT_DESTRUCTIVE } AlertRole;
enum { ALERT_FIELDS = 5 };

// The strings of ui.AlertSpec: kind, default button, title, message, detail, then each button as its
// role's digit and its label. Buttons keep the order given, the first rightmost, as NSAlert does.
static NSAlert *make_alert(NSArray<NSString *> *strings) {
    NSAlert *alert = [[NSAlert alloc] init];
    NSInteger kind = strings[0].integerValue, chosen = strings[1].integerValue;
    alert.alertStyle = kind == 2 ? NSAlertStyleCritical : (kind == 1 ? NSAlertStyleWarning : NSAlertStyleInformational);
    alert.messageText = strings[3].length > 0u ? strings[3] : strings[2];
    if (strings[4].length > 0u) alert.informativeText = strings[4];
    bool cancel_named = false;
    for (NSUInteger i = ALERT_FIELDS; i < strings.count; i++) {
        NSString *button = strings[i];
        if (button.length == 0u) continue;
        AlertRole role = (AlertRole)([button characterAtIndex:0] - '0');
        NSInteger place = (NSInteger)(i - ALERT_FIELDS);
        NSButton *made = [alert addButtonWithTitle:[button substringFromIndex:1]];
        if (place == chosen) {
            made.keyEquivalent = @"\r";
        } else if (role == ALERT_CANCEL && !cancel_named) {
            made.keyEquivalent = @"\033";
        } else if (place == 0) {
            made.keyEquivalent = @"";
        }
        if (role == ALERT_CANCEL) cancel_named = true;
        if (role == ALERT_DESTRUCTIVE) {
            if (@available(macOS 11.0, *)) made.hasDestructiveAction = YES;
        }
    }
    return alert;
}

// The place of the button an NSAlert answered with, or -1 when it was dismissed.
static NSInteger alert_answer(NSModalResponse response, NSUInteger buttons) {
    NSInteger place = response - NSAlertFirstButtonReturn;
    return place >= 0 && place < (NSInteger)buttons ? place : -1;
}

uint64_t blood_ui_alert(uint64_t host, const uint8_t *bytes, uint64_t len) {
    if (!bytes || ![NSThread isMainThread]) return 0u;
    @autoreleasepool {
        NSArray<NSString *> *strings = mac_strings(bytes, len);
        if (strings.count <= ALERT_FIELDS) return 0u;
        NSUInteger buttons = strings.count - ALERT_FIELDS;
        if (host == 0uLL) {
            // A crash or a launch that failed may ask before there is any window.
            ensure_app_initialized();
            [NSApp activateIgnoringOtherApps:YES];
            NSInteger place = alert_answer([make_alert(strings) runModal], buttons);
            return place < 0 ? (uint64_t)buttons + 1u : (uint64_t)place + 1u;
        }
        NSWindow *win = nil;
        {
            BORROW_SHELL(s, host);
            if (s && !s->headless) win = s->window;
        }
        if (!win) return 0u;
        [make_alert(strings) beginSheetModalForWindow:win completionHandler:^(NSModalResponse response) {
            mac_note_to(host, UI_NOTE_ALERT, (int32_t)alert_answer(response, buttons), 0, nil);
        }];
        return 1u;
    }
}

// --- Native tabs -----------------------------------------------------------------------------

// Its class answers newWindowForTab:, for which AppKit shows a + in the tab bar.
@interface UiTabWindow : NSWindow
@end

@implementation UiTabWindow
- (void)newWindowForTab:(id)sender {
    (void)sender;
    uint64_t handle = 0uLL;
    MacShell *s __attribute__((cleanup(shell_borrow_cleanup))) = borrow_shell_for_nswindow(self, &handle);
    mac_note(s, UI_NOTE_NEW_TAB, 0, 0, nil);
}
@end

// Shows `win` as its group's tab: with the keyboard while the app is the active one, as a click on
// the tab does.
static void show_tab(NSWindowTabGroup *group, NSWindow *win) {
    if (NSApp.isActive) [win makeKeyAndOrderFront:nil];
    else group.selectedWindow = win;
}

uint64_t blood_ui_window_tab(uint64_t host, uint64_t op, int64_t arg) {
    NSWindow *win = nil, *other = nil;
    {
        BORROW_SHELL(s, host);
        if (!s || s->headless || !s->tabbed) return 0u;
        win = s->window;
    }
    if (op == 6u) {
        BORROW_SHELL(o, (uint64_t)arg);
        if (!o || o->headless || !o->tabbed) return 0u;
        other = o->window;
    }
    if (!win) return 0u;
    NSWindowTabGroup *group = win.tabGroup;
    NSArray<NSWindow *> *tabs = win.tabbedWindows;
    switch (op) {
        case 0u:
            if (!group) return 0u;
            group.selectedWindow = win;
            return 1u;
        case 1u: [win selectPreviousTab:nil]; return 1u;
        case 2u: [win selectNextTab:nil]; return 1u;
        case 3u: {
            if (!group || tabs.count == 0u) return 0u;
            NSUInteger last = tabs.count - 1u;
            show_tab(group, tabs[arg < 0 || (uint64_t)arg > last ? last : (NSUInteger)arg]);
            return 1u;
        }
        case 4u: {
            NSUInteger from = tabs ? [tabs indexOfObjectIdenticalTo:win] : NSNotFound;
            if (!group || from == NSNotFound) return 0u;
            int64_t last = (int64_t)tabs.count - 1;
            int64_t by = arg < -last ? -last : (arg > last ? last : arg);
            int64_t to = (int64_t)from + by;
            to = to < 0 ? 0 : (to > last ? last : to);
            if (to == (int64_t)from) return 0u;
            [group removeWindow:win];
            [group insertWindow:win atIndex:(NSInteger)to];
            show_tab(group, win);
            return 1u;
        }
        case 5u: [win toggleTabBar:nil]; return 1u;
        case 6u:
            if (!other || other == win) return 0u;
            [other addTabbedWindow:win ordered:NSWindowAbove];
            return 1u;
        default: return 0u;
    }
}

// The views under `view` whose class is `name`. AppKit's Swift classes carry a mangled name that
// ends in theirs.
static void views_named(NSView *view, NSString *name, NSMutableArray<NSView *> *out) {
    if ([NSStringFromClass([view class]) hasSuffix:name]) [out addObject:view];
    for (NSView *child in view.subviews) views_named(child, name, out);
}

static NSView *first_named(NSView *view, NSString *name) {
    NSMutableArray<NSView *> *found = [NSMutableArray array];
    views_named(view, name, found);
    return found.firstObject;
}

// Moves the tab bar, while there is one, from AppKit's row under the titlebar into the titlebar
// beside the traffic lights, hides the emptied row and tints the selected tab's glass. AppKit keeps
// one bar on the group's selected window and builds it anew as tabs come and go, so this runs on
// every window update and does nothing once the bar is in place. Whether the window has a bar.
static bool place_tab_bar(NSWindow *win, NSColor *tint) {
    if (win.tabbedWindows.count < 2u) return false;
    NSView *frame = win.contentView.superview;
    NSButton *zoom = [win standardWindowButton:NSWindowZoomButton];
    NSView *titlebar = frame ? first_named(frame, @"NSTitlebarView") : nil;
    NSView *bar = frame ? first_named(frame, @"NSTabBar") : nil;
    if (!titlebar || !bar || !zoom) return true;
    if (bar.superview != titlebar) {
        for (NSTitlebarAccessoryViewController *row in win.titlebarAccessoryViewControllers) {
            if ([bar isDescendantOf:row.view]) row.hidden = YES;
        }
        [bar removeFromSuperview];
        [titlebar addSubview:bar];
        NSRect lights = [zoom convertRect:zoom.bounds toView:titlebar];
        CGFloat x = NSMaxX(lights) + 10.0;
        CGFloat height = bar.frame.size.height;
        bar.translatesAutoresizingMaskIntoConstraints = YES;
        bar.frame = NSMakeRect(x, lights.origin.y + (lights.size.height - height) / 2.0, fmax(titlebar.bounds.size.width - x - 6.0, 0.0), height);
        bar.autoresizingMask = NSViewWidthSizable | NSViewMinYMargin;
    }
    if (!tint) return true;
    NSMutableArray<NSView *> *track = [NSMutableArray array];
    views_named(bar, @"NSSubduedGlassEffectView", track);
    for (NSView *glass in track) glass.subviews.firstObject.hidden = YES;
    NSMutableArray<NSView *> *tabs = [NSMutableArray array];
    views_named(bar, @"NSGlassEffectView", tabs);
    for (NSView *glass in tabs) set_glass_kvc_safe(glass, tint, @"tintColor", @"setTintColor:");
    return true;
}

@interface UiTabBarWatch : NSObject {
@public
    NSColor *_tint;
@private
    uint64_t _shell;
    __weak NSWindow *_window;
    bool _shown;
}
- (instancetype)initWithWindow:(NSWindow *)window shell:(uint64_t)shell tint:(NSColor *)tint;
- (void)stop;
@end

@implementation UiTabBarWatch
- (instancetype)initWithWindow:(NSWindow *)window shell:(uint64_t)shell tint:(NSColor *)tint {
    self = [super init];
    if (!self) return nil;
    _window = window;
    _shell = shell;
    _tint = tint;
    _shown = place_tab_bar(window, tint);
    mac_note_to(shell, UI_NOTE_TAB_BAR, _shown ? 1 : 0, 0, nil);
    [[NSNotificationCenter defaultCenter] addObserver:self selector:@selector(updated:) name:NSWindowDidUpdateNotification object:window];
    return self;
}
- (void)updated:(NSNotification *)n {
    (void)n;
    NSWindow *win = _window;
    if (!win) return;
    bool now = place_tab_bar(win, _tint);
    if (now == _shown) return;
    _shown = now;
    mac_note_to(_shell, UI_NOTE_TAB_BAR, now ? 1 : 0, 0, nil);
}
- (void)stop { [[NSNotificationCenter defaultCenter] removeObserver:self]; }
@end

uint64_t blood_ui_tabs_in_titlebar(uint64_t host, uint64_t rgba) {
    BORROW_SHELL(s, host);
    if (!s || s->headless || !s->tabbed || !s->window) return 0u;
    NSColor *tint = (rgba & 0xFFu) == 0u ? nil
        : [NSColor colorWithSRGBRed:(CGFloat)((rgba >> 24) & 0xFFu) / 255.0
                              green:(CGFloat)((rgba >> 16) & 0xFFu) / 255.0
                               blue:(CGFloat)((rgba >> 8) & 0xFFu) / 255.0
                              alpha:(CGFloat)(rgba & 0xFFu) / 255.0];
    [s->tab_bar_watch stop];
    s->tab_bar_watch = [[UiTabBarWatch alloc] initWithWindow:s->window shell:host tint:tint];
    return 1u;
}

// --- The Dock tile ---------------------------------------------------------------------------

typedef struct { uint64_t state, percent, count; } DockTile;

static bool visit_dock_tile(void *ptr, void *ctx) {
    const MacShell *s = (const MacShell *)ptr;
    DockTile *all = (DockTile *)ctx;
    // The most pressing bar of all windows, the fuller of two that both show one.
    if (s->dock_state > all->state || (s->dock_state == all->state && s->dock_percent > all->percent)) {
        all->state = s->dock_state;
        all->percent = s->dock_percent;
    }
    all->count += s->dock_count;
    return false;
}

// Draws what the windows ask for together: a bar over the app's icon, and their counts' sum.
static void refresh_dock_tile(void) {
    static DockTile shown = { 0 };
    static NSImageView *icon = nil;
    static NSProgressIndicator *bar = nil;
    DockTile now = { 0 };
    (void)ui_host_table_for_each(&g_shells, visit_dock_tile, &now);
    if (now.count > UINT32_MAX) now.count = UINT32_MAX;
    NSDockTile *tile = NSApp.dockTile;
    if (now.count != shown.count) {
        tile.badgeLabel = now.count > 0u ? [NSString stringWithFormat:@"%llu", (unsigned long long)now.count] : nil;
    }
    if (now.state != shown.state || now.percent != shown.percent) {
        if (now.state == 0u) {
            tile.contentView = nil;
            icon = nil;
            bar = nil;
        } else {
            if (!icon) {
                NSSize size = tile.size;
                icon = [[NSImageView alloc] initWithFrame:NSMakeRect(0.0, 0.0, size.width, size.height)];
                icon.image = NSApp.applicationIconImage;
                CGFloat inset = size.width * 0.12;
                bar = [[NSProgressIndicator alloc] initWithFrame:NSMakeRect(inset, size.height * 0.06, size.width - 2.0 * inset, 20.0)];
                bar.style = NSProgressIndicatorStyleBar;
                bar.minValue = 0.0;
                bar.maxValue = 100.0;
                [icon addSubview:bar];
            }
            // Paused and failed are a full bar, busy one without an end, as Rune draws them.
            bar.indeterminate = now.state == 2u;
            bar.doubleValue = now.state == 1u ? (double)now.percent : (now.state == 2u ? 0.0 : 100.0);
            tile.contentView = icon;
        }
        [tile display];
    }
    shown = now;
}

uint64_t blood_ui_set_taskbar(uint64_t host, uint64_t state, uint64_t percent, uint64_t count, const uint8_t *description, uint64_t description_len) {
    (void)description; (void)description_len; // VoiceOver reads the badge itself.
    {
        BORROW_SHELL(s, host);
        if (!s || s->headless || state > 4u) return 0u;
        s->dock_state = state;
        s->dock_percent = state == 1u ? (percent > 100u ? 100u : percent) : 0u;
        s->dock_count = count;
    }
    refresh_dock_tile();
    return 1u;
}

// As the window closes: detach_appkit drops what ARC keeps in a MacShell.
static void mac_detach(MacShell *s) {
    [s->frame_watch stop];
    s->frame_watch = nil;
    [s->tab_bar_watch stop];
    s->tab_bar_watch = nil;
    s->backdrop_view = nil;
    s->press_event = nil;
    s->notes = nil;
    if (s->dock_state != 0u || s->dock_count != 0u) {
        s->dock_state = s->dock_percent = s->dock_count = 0u;
        refresh_dock_tile();
    }
}
