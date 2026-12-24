// Termy: the menu bar, by Rune's rules: the app's own items (blood_ui_set_menu) beside the standard
// Edit and Window ones and those AppKit adds. Part of shell_mac.m, which includes it after
// termy_window.inc. Main thread only.
//
// A chord belongs to the window first. The poll loop asks menu_bar_perform_key, which leaves every
// chord of an item marked keys_first, and of a standard item, to the app as a key.
//
// Then the menus that open at a point of a window (blood_ui_popup_menu), as Rune's popup_menu/macos.rs.

enum { MENU_ITEM_FIELDS = 8 };
enum { MENU_ENABLED = 1, MENU_SEPARATOR = 2, MENU_ABOUT = 4, MENU_KEYS_FIRST = 8 };
// Tags: a standard item, whose chord an app item may claim, and Edit's last group.
enum { MENU_TAG_STANDARD = 0x5445524D, MENU_TAG_EDIT_LAST = 0x5445524E };

static NSMenu *g_menu_bar = nil;
// The app's items as blood_ui_set_menu brought them, eight strings each.
static NSArray<NSString *> *g_menu_items = nil;
// What is in the bar for them: items, menus made for them, and items they stand in for.
static NSMutableArray<NSMenuItem *> *g_menu_placed = nil;
static NSMutableArray<NSMenuItem *> *g_menu_tops = nil;
static NSMutableArray<NSMenuItem *> *g_menu_hidden = nil;
// Set while a key looks for its item; a keys_first item then says so and does nothing.
static bool g_menu_by_key = false;
static bool g_menu_yields = false;

@interface UiMenuTarget : NSObject {
@public
    NSString *_id;
    bool _enabled, _keysFirst;
}
- (void)termyMenuAction:(id)sender;
@end

@implementation UiMenuTarget
- (void)termyMenuAction:(id)sender {
    (void)sender;
    if (!_enabled) return;
    if (g_menu_by_key && _keysFirst) {
        g_menu_yields = true;
        return;
    }
    mac_note_app(UI_NOTE_MENU, 0, 0, @[ _id ]);
}
- (BOOL)validateMenuItem:(NSMenuItem *)item { (void)item; return _enabled; }
@end

// A pick of a standard Edit item reaches the app as the key it stands for.
static void press_command_key(uint64_t handle, uint32_t key, uint32_t key_code, uint32_t mods) {
    BORROW_SHELL(s, handle);
    if (!s) return;
    int32_t hw = (int32_t)(key_code | 0x400u | (key << 11u));
    inbox_push(s, (HostEvent){ .kind = UI_INBOX_EV_KEY, .mods = UI_MOD_CMD | mods, .a = (int32_t)key, .b = hw, .t_ns = shell_now_ns(s) });
    post_wakeup_event();
}

@interface UiMetalView (StandardMenu)
@end

@implementation UiMetalView (StandardMenu)
- (void)undo:(id)sender { (void)sender; press_command_key(self.shellHandle, 'z', 6u, 0u); }
- (void)redo:(id)sender { (void)sender; press_command_key(self.shellHandle, 'z', 6u, UI_MOD_SHIFT); }
- (void)cut:(id)sender { (void)sender; press_command_key(self.shellHandle, 'x', 7u, 0u); }
- (void)copy:(id)sender { (void)sender; press_command_key(self.shellHandle, 'c', 8u, 0u); }
- (void)paste:(id)sender { (void)sender; press_command_key(self.shellHandle, 'v', 9u, 0u); }
- (void)selectAll:(id)sender { (void)sender; press_command_key(self.shellHandle, 'a', 0u, 0u); }
@end

static NSString *app_name(void) {
    NSBundle *bundle = [NSBundle mainBundle];
    for (NSString *key in @[ @"CFBundleDisplayName", @"CFBundleName" ]) {
        id name = [bundle objectForInfoDictionaryKey:key];
        if ([name isKindOfClass:[NSString class]] && [(NSString *)name length] > 0u) return name;
    }
    return [[NSProcessInfo processInfo] processName];
}

static NSMenuItem *bar_item(NSMenu *menu, NSString *title, SEL action, NSString *key, NSEventModifierFlags mask, NSInteger tag) {
    NSMenuItem *item = [[NSMenuItem alloc] initWithTitle:title action:action keyEquivalent:key];
    item.keyEquivalentModifierMask = mask;
    item.tag = tag;
    [menu addItem:item];
    return item;
}

static NSMenu *bar_menu_at(NSString *title, NSInteger index) {
    NSMenuItem *top = [[NSMenuItem alloc] initWithTitle:title action:NULL keyEquivalent:@""];
    NSMenu *menu = [[NSMenu alloc] initWithTitle:title];
    top.submenu = menu;
    [g_menu_bar insertItem:top atIndex:index];
    return menu;
}

// The order of a Mac's menus: File or Shell, Edit, the app's own, Window, Help.
static int menu_rank(NSString *title) {
    if ([title isEqualToString:@"File"] || [title isEqualToString:@"Shell"]) return 1;
    if ([title isEqualToString:@"Edit"]) return 2;
    if ([title isEqualToString:@"Window"]) return 4;
    if ([title isEqualToString:@"Help"]) return 5;
    return 3;
}

static NSMenu *bar_menu(NSString *title) {
    if (title.length == 0u) return [g_menu_bar itemAtIndex:0].submenu;
    NSInteger count = g_menu_bar.numberOfItems, at = count;
    for (NSInteger i = 1; i < count; i++) {
        NSMenu *menu = [g_menu_bar itemAtIndex:i].submenu;
        if ([menu.title isEqualToString:title]) return menu;
        if (at == count && menu_rank(menu.title) > menu_rank(title)) at = i;
    }
    NSMenu *made = bar_menu_at(title, at);
    [g_menu_tops addObject:[g_menu_bar itemAtIndex:at]];
    return made;
}

static void build_standard_menus(void) {
    const NSEventModifierFlags cmd = NSEventModifierFlagCommand;
    NSString *name = app_name();
    g_menu_bar = [[NSMenu alloc] initWithTitle:@""];
    g_menu_placed = [[NSMutableArray alloc] init];
    g_menu_tops = [[NSMutableArray alloc] init];
    g_menu_hidden = [[NSMutableArray alloc] init];

    NSMenu *app = bar_menu_at(name, 0);
    bar_item(app, [@"About " stringByAppendingString:name], @selector(orderFrontStandardAboutPanel:), @"", 0u, 0);
    [app addItem:[NSMenuItem separatorItem]];
    NSMenu *services = [[NSMenu alloc] initWithTitle:@"Services"];
    bar_item(app, @"Services", NULL, @"", 0u, 0).submenu = services;
    bar_item(app, [@"Hide " stringByAppendingString:name], @selector(hide:), @"h", cmd, 0);
    bar_item(app, @"Hide Others", @selector(hideOtherApplications:), @"h", cmd | NSEventModifierFlagOption, 0);
    bar_item(app, @"Show All", @selector(unhideAllApplications:), @"", 0u, 0);
    [app addItem:[NSMenuItem separatorItem]];
    bar_item(app, [@"Quit " stringByAppendingString:name], @selector(terminate:), @"q", cmd, 0);

    NSMenu *edit = bar_menu_at(@"Edit", 1);
    bar_item(edit, @"Undo", @selector(undo:), @"z", cmd, MENU_TAG_STANDARD);
    bar_item(edit, @"Redo", @selector(redo:), @"z", cmd | NSEventModifierFlagShift, MENU_TAG_STANDARD);
    [edit addItem:[NSMenuItem separatorItem]];
    bar_item(edit, @"Cut", @selector(cut:), @"x", cmd, MENU_TAG_STANDARD);
    bar_item(edit, @"Copy", @selector(copy:), @"c", cmd, MENU_TAG_STANDARD);
    bar_item(edit, @"Paste", @selector(paste:), @"v", cmd, MENU_TAG_STANDARD);
    bar_item(edit, @"Select All", @selector(selectAll:), @"a", cmd, MENU_TAG_STANDARD);
    NSMenuItem *line = [NSMenuItem separatorItem];
    line.tag = MENU_TAG_EDIT_LAST;
    [edit addItem:line];
    bar_item(edit, @"Start Dictation…", NSSelectorFromString(@"startDictation:"), @"", 0u, MENU_TAG_EDIT_LAST);
    bar_item(edit, @"Emoji & Symbols", @selector(orderFrontCharacterPalette:), @" ", cmd | NSEventModifierFlagControl, MENU_TAG_EDIT_LAST);

    NSMenu *window = bar_menu_at(@"Window", 2);
    bar_item(window, @"Minimize", @selector(performMiniaturize:), @"m", cmd, MENU_TAG_STANDARD);
    bar_item(window, @"Zoom", @selector(performZoom:), @"", 0u, 0);
    bar_item(window, @"Close", @selector(performClose:), @"w", cmd, MENU_TAG_STANDARD);
    [window addItem:[NSMenuItem separatorItem]];
    bar_item(window, @"Bring All to Front", @selector(arrangeInFront:), @"", 0u, 0);

    [NSApp setMainMenu:g_menu_bar];
    [NSApp setServicesMenu:services];
    [NSApp setWindowsMenu:window];
}

// The item of `menu` that sends `action` to the first responder: a standard one or AppKit's.
static NSMenuItem *native_item(NSMenu *menu, NSString *action) {
    for (NSMenuItem *item in menu.itemArray) {
        if (!item.target && item.action && [NSStringFromSelector(item.action) isEqualToString:action]) return item;
    }
    return nil;
}

static NSEventModifierFlags menu_mask(NSInteger bits) {
    return ((bits & (NSInteger)UI_MOD_CMD) ? NSEventModifierFlagCommand : 0u) | ((bits & (NSInteger)UI_MOD_SHIFT) ? NSEventModifierFlagShift : 0u) |
        ((bits & (NSInteger)UI_MOD_OPT) ? NSEventModifierFlagOption : 0u) | ((bits & (NSInteger)UI_MOD_CTRL) ? NSEventModifierFlagControl : 0u);
}

static void clear_app_items(void) {
    for (NSMenuItem *item in g_menu_hidden) item.hidden = NO;
    for (NSMenuItem *item in g_menu_placed) {
        // NSMenuItem does not keep its target, and a menu that is open may outlive this.
        item.target = nil;
        item.action = NULL;
        item.representedObject = nil;
        [item.menu removeItem:item];
    }
    for (NSMenuItem *top in g_menu_tops) {
        if (top.submenu.numberOfItems == 0) [g_menu_bar removeItem:top];
    }
    [g_menu_hidden removeAllObjects];
    [g_menu_placed removeAllObjects];
    [g_menu_tops removeAllObjects];
}

static const NSEventModifierFlags menu_flags =
    NSEventModifierFlagCommand | NSEventModifierFlagShift | NSEventModifierFlagOption | NSEventModifierFlagControl;

// A standard item gives its chord up to an app item that has the same one, Quit's included.
static void share_out_keys(void) {
    NSMutableSet<NSString *> *claimed = [NSMutableSet set];
    for (NSMenuItem *item in g_menu_placed) {
        if (item.keyEquivalent.length == 0u) continue;
        [claimed addObject:[NSString stringWithFormat:@"%lu %@", (unsigned long)(item.keyEquivalentModifierMask & menu_flags), item.keyEquivalent.lowercaseString]];
    }
    for (NSMenuItem *top in g_menu_bar.itemArray) {
        for (NSMenuItem *item in top.submenu.itemArray) {
            NSString *action = item.action ? NSStringFromSelector(item.action) : @"";
            bool quit = !item.target && [action isEqualToString:@"terminate:"];
            if (item.tag != MENU_TAG_STANDARD && !quit) continue;
            NSDictionary<NSString *, NSString *> *keys = @{ @"undo:" : @"z", @"redo:" : @"z", @"cut:" : @"x", @"copy:" : @"c", @"paste:" : @"v",
                @"selectAll:" : @"a", @"performMiniaturize:" : @"m", @"performClose:" : @"w", @"terminate:" : @"q" };
            NSString *key = keys[action] ?: @"";
            NSString *chord = [NSString stringWithFormat:@"%lu %@", (unsigned long)(item.keyEquivalentModifierMask & menu_flags), key];
            item.keyEquivalent = [claimed containsObject:chord] ? @"" : key;
        }
    }
}

static void place_app_items(void) {
    clear_app_items();
    // Where the next item of the app menu goes, the last item placed after each anchor, and the
    // app's items by id.
    NSMenuItem *last_app = nil;
    bool own_about = false;
    NSMutableDictionary<NSString *, NSMenuItem *> *chained = [NSMutableDictionary dictionary];
    NSMutableDictionary<NSString *, NSMenuItem *> *by_id = [NSMutableDictionary dictionary];
    for (NSUInteger i = 0u; i + MENU_ITEM_FIELDS <= g_menu_items.count; i += MENU_ITEM_FIELDS) {
        NSString *ident = g_menu_items[i], *title = g_menu_items[i + 1u], *place = g_menu_items[i + 2u];
        NSString *after = g_menu_items[i + 3u], *replaces = g_menu_items[i + 4u], *key = g_menu_items[i + 5u];
        NSInteger mods = g_menu_items[i + 6u].integerValue, flags = g_menu_items[i + 7u].integerValue;
        NSMenu *menu = bar_menu(place);
        NSMenuItem *item = nil;
        if (flags & MENU_SEPARATOR) {
            item = [NSMenuItem separatorItem];
        } else {
            UiMenuTarget *target = [[UiMenuTarget alloc] init];
            target->_id = ident;
            target->_enabled = (flags & MENU_ENABLED) != 0;
            target->_keysFirst = (flags & MENU_KEYS_FIRST) != 0;
            item = [[NSMenuItem alloc] initWithTitle:title action:@selector(termyMenuAction:) keyEquivalent:key];
            item.keyEquivalentModifierMask = menu_mask(mods);
            item.target = target;
            item.representedObject = target; // keeps it
        }
        NSString *anchor = after.length > 0u ? after : replaces;
        NSMenuItem *behind = nil;
        if (anchor.length > 0u) {
            behind = chained[anchor];
            if (behind.menu != menu) behind = by_id[anchor];
            if (behind.menu != menu) behind = native_item(menu, anchor);
        }
        if (flags & MENU_ABOUT) {
            NSMenuItem *standard = native_item(menu, @"orderFrontStandardAboutPanel:");
            if (standard) {
                standard.hidden = YES;
                [g_menu_hidden addObject:standard];
            }
            [menu insertItem:item atIndex:0];
            own_about = true;
        } else if (behind) {
            [menu insertItem:item atIndex:[menu indexOfItem:behind] + 1];
            chained[anchor] = item;
        } else if (place.length == 0u) {
            NSInteger at = last_app ? [menu indexOfItem:last_app] + 1
                : (own_about || native_item(menu, @"orderFrontStandardAboutPanel:") ? 1 : 0);
            [menu insertItem:item atIndex:at];
            last_app = item;
        } else {
            [menu addItem:item];
        }
        NSMenuItem *stands_for = replaces.length > 0u ? native_item(menu, replaces) : nil;
        if (stands_for) {
            stands_for.hidden = YES;
            [g_menu_hidden addObject:stands_for];
        }
        if (!(flags & MENU_SEPARATOR) && ident.length > 0u) by_id[ident] = item;
        [g_menu_placed addObject:item];
    }
    // Dictation and the emoji panel stay last in Edit.
    NSMenu *edit = bar_menu(@"Edit");
    if (edit.itemArray.lastObject.tag != MENU_TAG_EDIT_LAST) {
        for (NSMenuItem *item in [edit.itemArray copy]) {
            if (item.tag != MENU_TAG_EDIT_LAST) continue;
            [edit removeItem:item];
            [edit addItem:item];
        }
    }
    share_out_keys();
}

static void build_native_menus(void) {
    build_standard_menus();
    place_app_items();
}

uint64_t blood_ui_set_menu(const uint8_t *items, uint64_t len) {
    if ((len > 0u && !items) || ![NSThread isMainThread]) return 0u;
    @autoreleasepool {
        NSArray<NSString *> *strings = mac_strings(items, len);
        if (strings.count % MENU_ITEM_FIELDS != 0u) return 0u;
        g_menu_items = strings;
        // Before the first window there is no bar yet; ensure_app_initialized makes it with these.
        if (g_menu_bar) place_app_items();
    }
    return 1u;
}

// --- Pop-up menus ------------------------------------------------------------------------------

// Takes the pick of a pop-up menu: an item's tag is its place in the ids.
@interface UiPopupTarget : NSObject {
@public
    NSMutableArray<NSString *> *_ids;
    NSString *_picked;
}
- (void)termyPopupPick:(NSMenuItem *)sender;
@end

@implementation UiPopupTarget
- (void)termyPopupPick:(NSMenuItem *)sender {
    if (sender.tag >= 0 && (NSUInteger)sender.tag < _ids.count) _picked = _ids[(NSUInteger)sender.tag];
}
@end

static NSMenu *make_popup(NSArray<NSString *> *strings, UiPopupTarget *target) {
    NSMenu *menu = [[NSMenu alloc] initWithTitle:@""];
    menu.autoenablesItems = NO;
    menu.userInterfaceLayoutDirection = NSUserInterfaceLayoutDirectionLeftToRight;
    for (NSUInteger i = 0u; i + MENU_ITEM_FIELDS <= strings.count; i += MENU_ITEM_FIELDS) {
        NSInteger flags = strings[i + 7u].integerValue;
        if (flags & MENU_SEPARATOR) {
            [menu addItem:[NSMenuItem separatorItem]];
            continue;
        }
        NSMenuItem *item = [[NSMenuItem alloc] initWithTitle:strings[i + 1u] action:@selector(termyPopupPick:) keyEquivalent:strings[i + 5u]];
        item.keyEquivalentModifierMask = menu_mask(strings[i + 6u].integerValue);
        item.target = target;
        item.tag = (NSInteger)target->_ids.count;
        item.enabled = (flags & MENU_ENABLED) != 0;
        [target->_ids addObject:strings[i]];
        [menu addItem:item];
    }
    return menu;
}

// A menu holds the main thread until it closes, so it opens from the run loop, inside the next poll,
// where no window is borrowed and no handler of the app runs.
uint64_t blood_ui_popup_menu(uint64_t host, float x, float y, const uint8_t *items, uint64_t len) {
    if (!items || len == 0u || !isfinite(x) || !isfinite(y) || ![NSThread isMainThread]) return 0u;
    @autoreleasepool {
        NSArray<NSString *> *strings = mac_strings(items, len);
        if (strings.count == 0u || strings.count % MENU_ITEM_FIELDS != 0u) return 0u;
        NSView *view = nil;
        NSPoint at = NSZeroPoint;
        {
            BORROW_SHELL(s, host);
            if (!s || s->headless || !s->metal_view) return 0u;
            CGFloat scale = s->ui_scale > 0.0f ? (CGFloat)s->ui_scale : 1.0;
            // The view is flipped, so a point of the window is one of the view.
            at = NSMakePoint((CGFloat)x * scale, (CGFloat)y * scale);
            view = s->metal_view;
        }
        UiPopupTarget *target = [[UiPopupTarget alloc] init];
        target->_ids = [NSMutableArray array];
        NSMenu *menu = make_popup(strings, target);
        CFRunLoopRef loop = CFRunLoopGetMain();
        CFRunLoopPerformBlock(loop, kCFRunLoopDefaultMode, ^{
            @autoreleasepool {
                // One whose window closed or hid by now is dismissed.
                if (view.window.isVisible) (void)[menu popUpMenuPositioningItem:nil atLocation:at inView:view];
                // AppKit may keep the items a while longer than their target.
                for (NSMenuItem *item in menu.itemArray) {
                    item.target = nil;
                    item.action = NULL;
                }
                mac_note_to(host, UI_NOTE_POPUP, 0, 0, target->_picked ? @[ target->_picked ] : nil);
            }
        });
        CFRunLoopWakeUp(loop);
    }
    return 1u;
}

static bool item_has_chord(NSMenuItem *item, NSEvent *e) {
    NSString *key = item.keyEquivalent.lowercaseString;
    if (key.length == 0u || (item.keyEquivalentModifierMask & menu_flags) != (e.modifierFlags & menu_flags)) return false;
    return [e.charactersIgnoringModifiers.lowercaseString isEqualToString:key] ||
        [[e charactersByApplyingModifiers:0].lowercaseString isEqualToString:key];
}

// Runs the item of the menu bar a chord names, and says whether one took it. The chords of standard
// items and of items the window's keys come before are left for the app.
static bool menu_bar_perform_key(NSEvent *e) {
    if (!g_menu_bar || e.type != NSEventTypeKeyDown) return false;
    for (NSMenuItem *top in g_menu_bar.itemArray) {
        for (NSMenuItem *item in top.submenu.itemArray) {
            if (item.tag == MENU_TAG_STANDARD && item_has_chord(item, e)) return false;
        }
    }
    g_menu_by_key = true;
    g_menu_yields = false;
    bool ran = [g_menu_bar performKeyEquivalent:e];
    g_menu_by_key = false;
    return ran && !g_menu_yields;
}
