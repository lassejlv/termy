// Termy: the notes the app takes with ui.Window.take_note, and three things that become one: the
// system going light or dark, files dropped on a window, and what comes to the app as a whole. Part
// of shell_mac.m, which includes it before blood_ui_open; the .inc suffix keeps it in the native
// object cache key. Main thread only, as AppKit is.

// Strings from Blood, each ended by a zero byte.
static NSArray<NSString *> *mac_strings(const uint8_t *bytes, uint64_t len) {
    NSMutableArray<NSString *> *out = [NSMutableArray array];
    uint64_t from = 0u;
    for (uint64_t i = 0u; i < len; i++) {
        if (bytes[i] != 0u) continue;
        NSString *string = [[NSString alloc] initWithBytes:bytes + from length:(NSUInteger)(i - from) encoding:NSUTF8StringEncoding];
        [out addObject:string ?: @""];
        from = i + 1u;
    }
    return out;
}

// --- Notes -----------------------------------------------------------------------------------

// Notes for a window that is not open yet: a launch by a link or a file comes before the first one.
static NSMutableArray<NSData *> *g_early_notes = nil;

static NSData *mac_note_data(uint32_t kind, int32_t a, int32_t b, NSArray<NSString *> *strings) {
    uint32_t head[3] = { kind, (uint32_t)a, (uint32_t)b };
    NSMutableData *data = [NSMutableData dataWithBytes:head length:sizeof(head)];
    for (NSString *string in strings) {
        const char *utf8 = string.UTF8String;
        if (!utf8) utf8 = "";
        [data appendBytes:utf8 length:strlen(utf8) + 1u];
    }
    return data;
}

static void mac_note_push(MacShell *s, NSData *note) {
    if (!s->notes) s->notes = [[NSMutableArray alloc] init];
    [s->notes addObject:note];
    inbox_push(s, (HostEvent){ .kind = UI_EV_HOTKEY, .a = UI_NOTE_HOTKEY, .t_ns = shell_now_ns(s) });
    post_wakeup_event();
}

static void mac_note(MacShell *s, uint32_t kind, int32_t a, int32_t b, NSArray<NSString *> *strings) {
    if (!s || s->headless) return;
    // A window on the move leaves one note behind it, however far it goes before the app looks.
    if (kind == UI_NOTE_MOVED && [s->notes.lastObject isEqualToData:mac_note_data(kind, a, b, strings)]) return;
    mac_note_push(s, mac_note_data(kind, a, b, strings));
}

static void mac_note_to(uint64_t handle, uint32_t kind, int32_t a, int32_t b, NSArray<NSString *> *strings) {
    BORROW_SHELL(s, handle);
    mac_note(s, kind, a, b, strings);
}

// To the window with the keyboard, else the one a click on the Dock icon would show, else the next
// one to open.
static void mac_note_app(uint32_t kind, int32_t a, int32_t b, NSArray<NSString *> *strings) {
    uint64_t handle = 0uLL;
    {
        MacShell *key __attribute__((cleanup(shell_borrow_cleanup))) = borrow_shell_for_nswindow([NSApp keyWindow], &handle);
        if (!key) handle = 0uLL;
    }
    if (handle == 0uLL) {
        PickReopenCtx ctx = { .handle = 0uLL, .prio = 0u };
        (void)ui_host_table_for_each(&g_shells, visit_pick_reopen_shell, &ctx);
        handle = ctx.handle;
    }
    if (handle != 0uLL) {
        mac_note_to(handle, kind, a, b, strings);
        return;
    }
    if (!g_early_notes) g_early_notes = [[NSMutableArray alloc] init];
    [g_early_notes addObject:mac_note_data(kind, a, b, strings)];
}

static void mac_take_early_notes(MacShell *s) {
    NSArray<NSData *> *early = g_early_notes;
    g_early_notes = nil;
    for (NSData *note in early) mac_note_push(s, note);
}

static uint64_t take_note_from(NSMutableArray<NSData *> *notes, uint8_t *out, uint64_t cap) {
    if (notes.count == 0u) return 0u;
    NSData *note = notes[0];
    uint64_t len = (uint64_t)note.length;
    if (!out || cap < len) return len;
    memcpy(out, note.bytes, (size_t)len);
    [notes removeObjectAtIndex:0];
    return len;
}

// With no host, what has come while no window is open.
uint64_t blood_ui_take_note(uint64_t host, uint8_t *out, uint64_t cap) {
    if (host == 0uLL) return take_note_from(g_early_notes, out, cap);
    BORROW_SHELL(s, host);
    return s && !s->headless ? take_note_from(s->notes, out, cap) : 0u;
}

// --- Light and dark --------------------------------------------------------------------------

static bool appearance_dark(NSAppearance *appearance) {
    NSAppearanceName best = [appearance bestMatchFromAppearancesWithNames:@[ NSAppearanceNameAqua, NSAppearanceNameDarkAqua ]];
    return [best isEqualToString:NSAppearanceNameDarkAqua];
}

uint64_t blood_ui_system_appearance(void) {
    @autoreleasepool {
        // The app sets its windows' appearance and never NSApp's, whose own is thus the system's.
        if (NSApp && [NSThread isMainThread]) return appearance_dark(NSApp.effectiveAppearance) ? 2u : 1u;
        NSString *style = [[NSUserDefaults standardUserDefaults] stringForKey:@"AppleInterfaceStyle"];
        return [style isEqualToString:@"Dark"] ? 2u : 1u;
    }
}

static bool visit_note_appearance(void *ptr, void *ctx) {
    mac_note((MacShell *)ptr, UI_NOTE_APPEARANCE, *(const int32_t *)ctx, 0, nil);
    return false;
}

@interface UiAppearanceWatch : NSObject {
    bool _dark;
}
@end

@implementation UiAppearanceWatch
- (instancetype)init {
    self = [super init];
    if (self) {
        _dark = appearance_dark(NSApp.effectiveAppearance);
        [NSApp addObserver:self forKeyPath:@"effectiveAppearance" options:0 context:NULL];
    }
    return self;
}
- (void)observeValueForKeyPath:(NSString *)path ofObject:(id)object change:(NSDictionary *)change context:(void *)context {
    (void)path; (void)object; (void)change; (void)context;
    bool dark = appearance_dark(NSApp.effectiveAppearance);
    if (dark == _dark) return;
    _dark = dark;
    int32_t a = dark ? 1 : 0;
    (void)ui_host_table_for_each(&g_shells, visit_note_appearance, &a);
}
@end

static void mac_watch_appearance(void) {
    static UiAppearanceWatch *watch;
    if (!watch) watch = [[UiAppearanceWatch alloc] init];
}

// --- Dropped files ---------------------------------------------------------------------------

// The image types a drag may carry bare, with the extension their file gets. A TIFF becomes a PNG.
static NSString *image_type_extension(NSString *type) {
    static NSDictionary<NSString *, NSString *> *known;
    if (!known) {
        known = @{ @"public.png" : @"png", @"public.jpeg" : @"jpg", @"com.compuserve.gif" : @"gif",
                   @"org.webmproject.webp" : @"webp", @"public.heic" : @"heic", @"public.tiff" : @"png" };
    }
    return type ? known[type] : nil;
}

static NSArray<NSString *> *image_types(void) {
    return @[ @"public.png", @"public.jpeg", @"com.compuserve.gif", @"org.webmproject.webp", @"public.heic", @"public.tiff" ];
}

static NSArray<NSPasteboardType> *mac_dragged_types(void) {
    NSArray *files = @[ NSPasteboardTypeFileURL ];
    return [[files arrayByAddingObjectsFromArray:image_types()] arrayByAddingObjectsFromArray:NSFilePromiseReceiver.readableDraggedTypes];
}

static NSString *dropped_file_path(NSPasteboardItem *item) {
    NSString *string = [item stringForType:NSPasteboardTypeFileURL];
    NSURL *url = string ? [NSURL URLWithString:string].filePathURL : nil;
    return url.path;
}

static bool promises_a_file(NSPasteboardItem *item) {
    return [item availableTypeFromArray:NSFilePromiseReceiver.readableDraggedTypes] != nil;
}

static bool takes_drag(NSPasteboard *pb) {
    for (NSPasteboardItem *item in pb.pasteboardItems) {
        if (dropped_file_path(item) || promises_a_file(item) || [item availableTypeFromArray:image_types()]) return true;
    }
    return false;
}

// A folder of its own for what one drop brings that is no file yet.
static NSURL *drop_folder(void) {
    static unsigned next = 0u;
    NSString *name = [NSString stringWithFormat:@"termy-drops/%d-%.0f-%u", getpid(), [NSDate date].timeIntervalSince1970 * 1000.0, next++];
    NSURL *dir = [NSURL fileURLWithPath:[NSTemporaryDirectory() stringByAppendingPathComponent:name] isDirectory:YES];
    return [[NSFileManager defaultManager] createDirectoryAtURL:dir withIntermediateDirectories:YES attributes:nil error:NULL] ? dir : nil;
}

// What an image dragged off a page is called: the last part of its address, else "Image".
static NSString *dropped_image_name(NSPasteboardItem *item) {
    NSString *address = [item stringForType:@"public.url"];
    NSString *name = address ? [NSURL URLWithString:address].path.lastPathComponent.stringByDeletingPathExtension : nil;
    if (name.length == 0u || [name hasPrefix:@"."] || [name isEqualToString:@"/"]) return @"Image";
    if (name.length > 80u) name = [name substringWithRange:[name rangeOfComposedCharacterSequencesForRange:NSMakeRange(0u, 80u)]];
    return [[name stringByReplacingOccurrencesOfString:@":" withString:@""] stringByReplacingOccurrencesOfString:@"\\" withString:@""];
}

// Writes the image `item` carries into `dir`; its path, or nil.
static NSString *write_dropped_image(NSPasteboardItem *item, NSURL *dir) {
    NSString *type = [item availableTypeFromArray:image_types()];
    NSData *data = type ? [item dataForType:type] : nil;
    if (!data || !dir) return nil;
    if ([type isEqualToString:@"public.tiff"]) {
        data = [[NSBitmapImageRep imageRepWithData:data] representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
        if (!data) return nil;
    }
    NSString *name = dropped_image_name(item);
    NSString *extension = image_type_extension(type);
    NSURL *file = [dir URLByAppendingPathComponent:[name stringByAppendingPathExtension:extension]];
    for (unsigned i = 2u; [file checkResourceIsReachableAndReturnError:NULL]; i++) {
        file = [dir URLByAppendingPathComponent:[[NSString stringWithFormat:@"%@ %u", name, i] stringByAppendingPathExtension:extension]];
    }
    return [data writeToURL:file atomically:YES] ? file.path : nil;
}

// A drop whose files other apps are still writing. It becomes one note once the last has come.
@interface UiPromisedDrop : NSObject {
@public
    uint64_t _shell;
    int32_t _x, _y;
    NSUInteger _expected, _finished;
    bool _receiving;
    NSMutableArray<NSString *> *_paths;
    // Kept until the files are there: a receiver that goes takes its promise along.
    NSArray<NSFilePromiseReceiver *> *_receivers;
}
- (void)finished:(NSString *)path;
- (void)settle;
@end

@implementation UiPromisedDrop
- (void)settle {
    if (_receiving || _finished < _expected) return;
    _receivers = nil;
    if (_paths.count > 0u) mac_note_to(_shell, UI_NOTE_DROP, _x, _y, _paths);
    [_paths removeAllObjects];
}
- (void)finished:(NSString *)path {
    if (path) [_paths addObject:path];
    _finished++;
    [self settle];
}
@end

static bool perform_drop(MacShell *s, NSPasteboard *pb, NSPoint at) {
    NSMutableArray<NSString *> *paths = [NSMutableArray array];
    NSURL *dir = nil;
    bool promised = false;
    for (NSPasteboardItem *item in pb.pasteboardItems) {
        NSString *path = dropped_file_path(item);
        if (!path && promises_a_file(item)) {
            promised = true;
            continue;
        }
        if (!path) {
            if (!dir) dir = drop_folder();
            path = write_dropped_image(item, dir);
        }
        if (path) [paths addObject:path];
    }
    double inv_ui = (s->ui_scale > 0.0f) ? (1.0 / (double)s->ui_scale) : 1.0;
    int32_t x = (int32_t)lround(at.x * inv_ui * 16.0);
    int32_t y = (int32_t)lround(at.y * inv_ui * 16.0);
    NSArray<NSFilePromiseReceiver *> *receivers = promised
        ? [pb readObjectsForClasses:@[ [NSFilePromiseReceiver class] ] options:@{}] : nil;
    if (receivers.count > 0u && !dir) dir = drop_folder();
    if (receivers.count == 0u || !dir) {
        if (paths.count == 0u) return false;
        mac_note(s, UI_NOTE_DROP, x, y, paths);
        return true;
    }
    UiPromisedDrop *drop = [[UiPromisedDrop alloc] init];
    drop->_shell = s->handle;
    drop->_x = x;
    drop->_y = y;
    drop->_paths = paths;
    drop->_receivers = receivers;
    drop->_receiving = true;
    NSOperationQueue *queue = [[NSOperationQueue alloc] init];
    for (NSFilePromiseReceiver *receiver in receivers) {
        [receiver receivePromisedFilesAtDestination:dir options:@{} operationQueue:queue reader:^(NSURL *url, NSError *error) {
            NSString *path = error ? nil : url.path;
            dispatch_async(dispatch_get_main_queue(), ^{ [drop finished:path]; });
        }];
        NSUInteger files = receiver.fileNames.count;
        if (files == 0u) files = receiver.fileTypes.count;
        drop->_expected += files > 0u ? files : 1u;
    }
    drop->_receiving = false;
    [drop settle];
    return true;
}

@interface UiMetalView (Drops)
@end

@implementation UiMetalView (Drops)
- (NSDragOperation)draggingEntered:(id<NSDraggingInfo>)info {
    NSDragOperation offered = info.draggingSourceOperationMask;
    NSDragOperation take = (offered & NSDragOperationCopy) ? NSDragOperationCopy : (offered & NSDragOperationGeneric);
    return takes_drag(info.draggingPasteboard) ? take : NSDragOperationNone;
}
- (BOOL)prepareForDragOperation:(id<NSDraggingInfo>)info { (void)info; return YES; }
- (BOOL)performDragOperation:(id<NSDraggingInfo>)info {
    NSPoint at = [self convertPoint:info.draggingLocation fromView:nil];
    BORROW_SHELL(s, self.shellHandle);
    return s && perform_drop(s, info.draggingPasteboard, at);
}
@end
