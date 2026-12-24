/* Headless Objective-C tests for `pkg/ui_desktop/mac/desktop_mac.m` using fake
 * `UNUserNotificationCenter`, `NSPasteboard`, and URL opener hooks. Never invokes real
 * system notifications, the real pasteboard, dialogs, or external URL handlers.
 */
#include "../desktop_abi.h"
#include "desktop_mac_test_hooks.h"

#import <AppKit/AppKit.h>
#import <CoreFoundation/CoreFoundation.h>
#import <Foundation/Foundation.h>
#import <UserNotifications/UserNotifications.h>
#import <stdatomic.h>
#import <stdbool.h>
#import <stdint.h>
#import <stdio.h>
#import <stdlib.h>
#import <string.h>
#import <time.h>
#import <unistd.h>

#if !__has_feature(objc_arc)
#error "pkg/ui_desktop/mac/desktop_mac_tests.m must be compiled with -fobjc-arc"
#endif

#define CHECK(cond, msg)                                                                           \
    do {                                                                                           \
        if (!(cond)) {                                                                             \
            fprintf(stderr, "FAIL (%s:%d): %s\n", __FILE__, __LINE__, (msg));                      \
            exit(1);                                                                               \
        }                                                                                          \
    } while (0)

@interface FakeNotifSettings : NSObject
@property (nonatomic, assign) UNAuthorizationStatus authorizationStatus;
@end

@implementation FakeNotifSettings
@end

@interface FakeNotifRequest : NSObject
@property (nonatomic, copy) NSString *identifier;
@end

@implementation FakeNotifRequest
@end

@interface FakeNotif : NSObject
@property (nonatomic, strong) FakeNotifRequest *request;
@end

@implementation FakeNotif
@end

@interface FakeNotifResponse : NSObject
@property (nonatomic, copy) NSString *actionIdentifier;
@property (nonatomic, strong) FakeNotif *notification;
@end

@implementation FakeNotifResponse
@end

@interface DummyPriorDelegate : NSObject <UNUserNotificationCenterDelegate>
@end

@implementation DummyPriorDelegate
@end

typedef enum {
    FAKE_DELIVERY_MANUAL = 0,
    FAKE_DELIVERY_SYNC = 1,
    FAKE_DELIVERY_MAIN_ASYNC = 2,
    FAKE_DELIVERY_BG_ASYNC = 3,
} fake_delivery_mode_t;

typedef void (^fake_settings_cb_t)(UNNotificationSettings *settings);
typedef void (^fake_auth_cb_t)(BOOL granted, NSError * _Nullable error);

@interface FakeNotifCenter : NSObject {
    _Atomic bool _hasDelegateAtomic;
}
@property (nonatomic, weak) id<UNUserNotificationCenterDelegate> delegate;
@property (nonatomic, assign) UNAuthorizationStatus status;
@property (nonatomic, assign) BOOL returnNilSettings;
@property (nonatomic, assign) BOOL grantOnRequest;
@property (nonatomic, assign) BOOL errorOnRequest;
@property (nonatomic, assign) BOOL rejectDelegate;
@property (nonatomic, assign) BOOL throwOnGetDelegate;
@property (nonatomic, assign) BOOL throwOnSetDelegate;
@property (nonatomic, assign) BOOL throwOnGetSettings;
@property (nonatomic, assign) BOOL throwOnRequestAuth;
@property (nonatomic, assign) BOOL throwOnAddRequest;
@property (nonatomic, assign) BOOL throwOnRemove;
@property (nonatomic, assign) fake_delivery_mode_t settingsMode;
@property (nonatomic, assign) fake_delivery_mode_t authMode;
@property (nonatomic, assign) int settingsCalls;
@property (nonatomic, assign) int requestAuthCalls;
@property (nonatomic, assign) int setDelegateCalls;
@property (nonatomic, assign) int coldStartCompletions;
@property (nonatomic, assign) int clickCompletions;
@property (nonatomic, strong) dispatch_group_t bgGroup;
@property (nonatomic, copy) NSString *coldStartClickId;
@property (nonatomic, copy) fake_settings_cb_t pendingSettingsCb;
@property (nonatomic, copy) fake_auth_cb_t pendingAuthCb;
@property (nonatomic, strong) NSMutableArray<NSString *> *deliveredIds;
@property (nonatomic, strong) NSMutableArray<NSString *> *deliveredTitles;
@property (nonatomic, strong) NSMutableArray<NSString *> *deliveredBodies;
@property (nonatomic, strong) NSMutableArray<NSString *> *deliveredSubtitles;
@property (nonatomic, strong) NSMutableArray<NSString *> *removedPendingIds;
@property (nonatomic, strong) NSMutableArray<NSString *> *removedDeliveredIds;
- (BOOL)hasDelegateAtomic;
- (void)completeSettings;
- (void)completeAuth;
- (void)simulateClick:(NSString *)identifier action:(NSString *)action;
@end

@implementation FakeNotifCenter

- (instancetype)init {
    self = [super init];
    if (self != nil) {
        atomic_init(&_hasDelegateAtomic, false);
        _status = UNAuthorizationStatusNotDetermined;
        _deliveredIds = [NSMutableArray array];
        _deliveredTitles = [NSMutableArray array];
        _deliveredBodies = [NSMutableArray array];
        _deliveredSubtitles = [NSMutableArray array];
        _removedPendingIds = [NSMutableArray array];
        _removedDeliveredIds = [NSMutableArray array];
        _bgGroup = dispatch_group_create();
        _settingsMode = FAKE_DELIVERY_MANUAL;
        _authMode = FAKE_DELIVERY_MANUAL;
    }
    return self;
}

- (BOOL)hasDelegateAtomic {
    return atomic_load_explicit(&_hasDelegateAtomic, memory_order_acquire) ? YES : NO;
}

@synthesize delegate = _delegate;

- (id<UNUserNotificationCenterDelegate>)delegate {
    if (self.throwOnGetDelegate) {
        @throw [NSException exceptionWithName:@"FakeCenterError" reason:@"getDelegate" userInfo:nil];
    }
    return _delegate;
}

- (void)setDelegate:(id<UNUserNotificationCenterDelegate>)delegate {
    CHECK([NSThread isMainThread], "setDelegate must run on main thread");
    self.setDelegateCalls += 1;
    if (self.throwOnSetDelegate) {
        @throw [NSException exceptionWithName:@"FakeCenterError" reason:@"setDelegate" userInfo:nil];
    }
    if (self.rejectDelegate) {
        return;
    }
    _delegate = delegate;
    atomic_store_explicit(&_hasDelegateAtomic, delegate != nil, memory_order_release);
    if (delegate != nil && self.coldStartClickId != nil) {
        NSString *cid = self.coldStartClickId;
        self.coldStartClickId = nil;
        FakeNotifResponse *resp = [self makeResponse:cid action:UNNotificationDefaultActionIdentifier];
        [delegate userNotificationCenter:(UNUserNotificationCenter *)self
          didReceiveNotificationResponse:(UNNotificationResponse *)resp
                   withCompletionHandler:^{
            self.coldStartCompletions += 1;
        }];
    }
}

- (FakeNotifResponse *)makeResponse:(NSString *)identifier action:(NSString *)action {
    FakeNotifRequest *req = [[FakeNotifRequest alloc] init];
    req.identifier = identifier;
    FakeNotif *notif = [[FakeNotif alloc] init];
    notif.request = req;
    FakeNotifResponse *resp = [[FakeNotifResponse alloc] init];
    resp.actionIdentifier = action;
    resp.notification = notif;
    return resp;
}

- (void)simulateClick:(NSString *)identifier action:(NSString *)action {
    id<UNUserNotificationCenterDelegate> del = self.delegate;
    CHECK(del != nil, "simulateClick requires installed delegate");
    FakeNotifResponse *resp = [self makeResponse:identifier action:action];
    [del userNotificationCenter:(UNUserNotificationCenter *)self
 didReceiveNotificationResponse:(UNNotificationResponse *)resp
          withCompletionHandler:^{
        self.clickCompletions += 1;
    }];
}

- (UNNotificationSettings *)currentSettingsSnapshot {
    if (self.returnNilSettings) return nil;
    FakeNotifSettings *s = [[FakeNotifSettings alloc] init];
    s.authorizationStatus = self.status;
    return (UNNotificationSettings *)s;
}

- (void)dispatchBlock:(dispatch_block_t)blk mode:(fake_delivery_mode_t)mode {
    switch (mode) {
        case FAKE_DELIVERY_SYNC:
            blk();
            break;
        case FAKE_DELIVERY_MAIN_ASYNC:
            dispatch_async(dispatch_get_main_queue(), blk);
            break;
        case FAKE_DELIVERY_BG_ASYNC:
            dispatch_group_async(self.bgGroup, dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), blk);
            break;
        case FAKE_DELIVERY_MANUAL:
            break;
    }
}

- (void)getNotificationSettingsWithCompletionHandler:(void (^)(UNNotificationSettings *))completionHandler {
    CHECK([NSThread isMainThread], "getNotificationSettings must run on main thread");
    self.settingsCalls += 1;
    if (self.throwOnGetSettings) {
        @throw [NSException exceptionWithName:@"FakeCenterError" reason:@"getSettings" userInfo:nil];
    }
    if (self.settingsMode == FAKE_DELIVERY_MANUAL) {
        self.pendingSettingsCb = completionHandler;
        return;
    }
    UNNotificationSettings *snap = [self currentSettingsSnapshot];
    [self dispatchBlock:^{
        completionHandler(snap);
    } mode:self.settingsMode];
}

- (void)completeSettings {
    CHECK(self.pendingSettingsCb != nil, "expected pending settings callback");
    fake_settings_cb_t cb = self.pendingSettingsCb;
    self.pendingSettingsCb = nil;
    cb([self currentSettingsSnapshot]);
}

- (void)requestAuthorizationWithOptions:(__unused UNAuthorizationOptions)options
                      completionHandler:(void (^)(BOOL, NSError * _Nullable))completionHandler {
    CHECK([NSThread isMainThread], "requestAuthorization must run on main thread");
    self.requestAuthCalls += 1;
    if (self.throwOnRequestAuth) {
        @throw [NSException exceptionWithName:@"FakeCenterError" reason:@"requestAuth" userInfo:nil];
    }
    if (self.authMode == FAKE_DELIVERY_MANUAL) {
        self.pendingAuthCb = completionHandler;
        return;
    }
    BOOL err = self.errorOnRequest;
    BOOL granted = !err && self.grantOnRequest;
    if (!err) {
        self.status = granted ? UNAuthorizationStatusAuthorized : UNAuthorizationStatusDenied;
    }
    NSError *nsErr = err ? [NSError errorWithDomain:@"FakeAuth" code:42 userInfo:nil] : nil;
    [self dispatchBlock:^{
        completionHandler(granted, nsErr);
    } mode:self.authMode];
}

- (void)completeAuth {
    CHECK(self.pendingAuthCb != nil, "expected pending auth callback");
    fake_auth_cb_t cb = self.pendingAuthCb;
    self.pendingAuthCb = nil;
    BOOL err = self.errorOnRequest;
    BOOL granted = !err && self.grantOnRequest;
    if (!err) {
        self.status = granted ? UNAuthorizationStatusAuthorized : UNAuthorizationStatusDenied;
    }
    NSError *nsErr = err ? [NSError errorWithDomain:@"FakeAuth" code:42 userInfo:nil] : nil;
    cb(granted, nsErr);
}

- (void)addNotificationRequest:(UNNotificationRequest *)request
         withCompletionHandler:(void (^ _Nullable)(NSError * _Nullable))completionHandler {
    CHECK([NSThread isMainThread], "addNotificationRequest must run on main thread");
    if (self.throwOnAddRequest) {
        @throw [NSException exceptionWithName:@"FakeCenterError" reason:@"addRequest" userInfo:nil];
    }
    [self.deliveredIds addObject:(request.identifier ?: @"")];
    [self.deliveredTitles addObject:(request.content.title ?: @"")];
    [self.deliveredBodies addObject:(request.content.body ?: @"")];
    [self.deliveredSubtitles addObject:(request.content.subtitle ?: @"")];
    if (completionHandler != nil) {
        completionHandler(nil);
    }
}

- (void)removePendingNotificationRequestsWithIdentifiers:(NSArray<NSString *> *)identifiers {
    CHECK([NSThread isMainThread], "removePendingNotificationRequests must run on main thread");
    if (self.throwOnRemove) {
        @throw [NSException exceptionWithName:@"FakeCenterError" reason:@"removePending" userInfo:nil];
    }
    [self.removedPendingIds addObjectsFromArray:identifiers];
}

- (void)removeDeliveredNotificationsWithIdentifiers:(NSArray<NSString *> *)identifiers {
    CHECK([NSThread isMainThread], "removeDeliveredNotifications must run on main thread");
    if (self.throwOnRemove) {
        @throw [NSException exceptionWithName:@"FakeCenterError" reason:@"removeDelivered" userInfo:nil];
    }
    [self.removedDeliveredIds addObjectsFromArray:identifiers];
}

@end

static void drain_main_queue(void) {
    __block bool done = false;
    dispatch_async(dispatch_get_main_queue(), ^{
        done = true;
    });
    NSDate *deadline = [NSDate dateWithTimeIntervalSinceNow:2.0];
    while (!done) {
        CHECK([deadline timeIntervalSinceNow] > 0.0, "timed out draining main queue");
        CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.005, true);
    }
}

static void pump_main_until(BOOL (^pred)(void), NSTimeInterval timeoutSec, const char *label) {
    NSDate *deadline = [NSDate dateWithTimeIntervalSinceNow:timeoutSec];
    while (!pred()) {
        CHECK([deadline timeIntervalSinceNow] > 0.0, label);
        CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.005, true);
    }
}

static int32_t post_note(const char *ident, const char *title, const char *body, const char *subtitle) {
    uint32_t hasSub = (subtitle != NULL) ? 1u : 0u;
    uint32_t hasId = (ident != NULL) ? 1u : 0u;
    return blood_ui_desktop_notify(
        (const uint8_t *)title, (uint64_t)strlen(title),
        (const uint8_t *)body, (uint64_t)strlen(body),
        hasSub, (const uint8_t *)subtitle, hasSub ? (uint64_t)strlen(subtitle) : 0u,
        hasId, (const uint8_t *)ident, hasId ? (uint64_t)strlen(ident) : 0u
    );
}

static NSString *poll_click_string(int32_t *outRc) {
    uint64_t tok = 0;
    uint64_t len = 0;
    int32_t rc = blood_ui_desktop_poll_notification_click(&tok, &len);
    if (outRc != NULL) *outRc = rc;
    if (rc != BLOOD_DESKTOP_OK || tok == 0 || len == 0) {
        CHECK(tok == 0 && len == 0, "empty or failed poll must zero out-params");
        return nil;
    }
    NSMutableData *buf = [NSMutableData dataWithLength:(NSUInteger)len];
    uint64_t copied = blood_ui_desktop_result_copy(tok, (uint8_t *)buf.mutableBytes, len);
    blood_ui_desktop_result_free(tok);
    CHECK(copied == len, "result_copy must copy exact length");
    return [[NSString alloc] initWithData:buf encoding:NSUTF8StringEncoding];
}

@interface FakeFileRefURL : NSURL
@property (nonatomic, strong) NSURL *resolvedURL;
@end

@implementation FakeFileRefURL
- (BOOL)isFileURL {
    return YES;
}
- (BOOL)isFileReferenceURL {
    return YES;
}
- (NSURL *)filePathURL {
    return self.resolvedURL;
}
@end

@interface FakeOversizedData : NSData
@property (nonatomic, assign) NSUInteger fakeLength;
@end

@implementation FakeOversizedData
- (NSUInteger)length {
    return self.fakeLength;
}
- (const void *)bytes {
    static const uint8_t kByte = 0u;
    return &kByte;
}
@end

@interface FakePasteboard : NSObject
@property (nonatomic, strong) NSArray *objectsToRead;
@property (nonatomic, strong) NSMutableArray *writtenObjects;
@property (nonatomic, strong) NSMutableDictionary<NSPasteboardType, NSData *> *dataByType;
@property (nonatomic, strong) NSDictionary *lastReadOptions;
@property (nonatomic, assign) int clearCount;
@property (nonatomic, assign) BOOL writeObjectsReturnsNo;
@property (nonatomic, assign) BOOL setDataReturnsNo;
@property (nonatomic, assign) BOOL throwOnReadObjects;
@property (nonatomic, assign) BOOL throwOnWriteObjects;
@property (nonatomic, assign) BOOL throwOnDataForType;
@property (nonatomic, assign) BOOL throwOnSetData;
@end

@implementation FakePasteboard

- (instancetype)init {
    self = [super init];
    if (self != nil) {
        _writtenObjects = [NSMutableArray array];
        _dataByType = [NSMutableDictionary dictionary];
    }
    return self;
}

- (NSInteger)clearContents {
    CHECK([NSThread isMainThread], "clearContents must run on main thread");
    self.clearCount += 1;
    self.objectsToRead = nil;
    [self.writtenObjects removeAllObjects];
    [self.dataByType removeAllObjects];
    return self.clearCount;
}

- (NSArray *)readObjectsForClasses:(__unused NSArray<Class> *)classArray
                           options:(NSDictionary<NSPasteboardReadingOptionKey, id> *)options {
    CHECK([NSThread isMainThread], "readObjectsForClasses must run on main thread");
    self.lastReadOptions = options;
    if (self.throwOnReadObjects) {
        @throw [NSException exceptionWithName:@"FakePasteboardError" reason:@"readObjects" userInfo:nil];
    }
    return self.objectsToRead;
}

- (BOOL)writeObjects:(NSArray<id<NSPasteboardWriting>> *)objects {
    CHECK([NSThread isMainThread], "writeObjects must run on main thread");
    if (self.throwOnWriteObjects) {
        @throw [NSException exceptionWithName:@"FakePasteboardError" reason:@"writeObjects" userInfo:nil];
    }
    if (self.writeObjectsReturnsNo) {
        return NO;
    }
    [self.writtenObjects setArray:objects];
    self.objectsToRead = [objects copy];
    return YES;
}

- (NSData *)dataForType:(NSPasteboardType)dataType {
    CHECK([NSThread isMainThread], "dataForType must run on main thread");
    if (self.throwOnDataForType) {
        @throw [NSException exceptionWithName:@"FakePasteboardError" reason:@"dataForType" userInfo:nil];
    }
    return self.dataByType[dataType];
}

- (BOOL)setData:(NSData *)data forType:(NSPasteboardType)dataType {
    CHECK([NSThread isMainThread], "setData must run on main thread");
    if (self.throwOnSetData) {
        @throw [NSException exceptionWithName:@"FakePasteboardError" reason:@"setData" userInfo:nil];
    }
    if (self.setDataReturnsNo) {
        return NO;
    }
    self.dataByType[dataType] = [data copy];
    return YES;
}

@end

static FakePasteboard *setup_pasteboard(void) {
    blood_ui_desktop_test_reset();
    FakePasteboard *pb = [[FakePasteboard alloc] init];
    blood_ui_desktop_test_set_pasteboard(pb);
    return pb;
}

static NSData *copy_and_free_token(uint64_t tok, uint64_t len) {
    NSMutableData *buf = [NSMutableData dataWithLength:(NSUInteger)len + 4u];
    uint8_t *p = (uint8_t *)buf.mutableBytes;
    memset(p, 0xa5, (size_t)len + 4u);
    uint64_t got = blood_ui_desktop_result_copy(tok, p, len);
    blood_ui_desktop_result_free(tok);
    CHECK(got == len, "result_copy must copy exact payload length");
    CHECK(p[len] == 0xa5 && p[len + 1] == 0xa5 && p[len + 2] == 0xa5 && p[len + 3] == 0xa5,
          "result_copy must not write past payload");
    return [NSData dataWithBytes:p length:(NSUInteger)len];
}

static int32_t off_main_poll_rc_no_pump(void) {
    __block int32_t rc = -999;
    dispatch_semaphore_t done = dispatch_semaphore_create(0);
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{
        (void)poll_click_string(&rc);
        dispatch_semaphore_signal(done);
    });
    CHECK(dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_SEC)) == 0,
          "off-main poll must return without pumping");
    return rc;
}

static void test_result_slots_exhaustion_and_copy_errors(void) {
    FakePasteboard *pb = setup_pasteboard();

    /* Empty payloads return OK with zeroed token and length even when pre-filled. */
    uint64_t tok = 0xdeadbeefULL;
    uint64_t len = 0xcafebabeULL;
    CHECK(blood_ui_desktop_clipboard_read_png(&tok, &len) == BLOOD_DESKTOP_OK, "empty png ok");
    CHECK(tok == 0 && len == 0, "empty png zeros out-params");

    tok = 0xdeadbeefULL;
    len = 0xcafebabeULL;
    CHECK(blood_ui_desktop_clipboard_read_files(&tok, &len) == BLOOD_DESKTOP_OK, "empty files ok");
    CHECK(tok == 0 && len == 0, "empty files zeros out-params");

    /* Invalid/unknown/NULL/zero/short copy errors preserve buffer and slot (ABI returns 0). */
    const uint8_t payload[] = { 'h', 'e', 'l', 'l', 'o', 0u, 'w', 'o', 'r', 'l', 'd' };
    pb.dataByType[NSPasteboardTypePNG] = [NSData dataWithBytes:payload length:sizeof(payload)];
    CHECK(blood_ui_desktop_clipboard_read_png(&tok, &len) == BLOOD_DESKTOP_OK, "seed slot ok");
    CHECK(tok != 0 && len == sizeof(payload), "seed slot token and len");

    uint8_t buf[32];
    memset(buf, 0x5a, sizeof(buf));
    CHECK(blood_ui_desktop_result_copy(0, buf, sizeof(buf)) == 0, "copy token 0 returns 0");
    CHECK(blood_ui_desktop_result_copy(999999, buf, sizeof(buf)) == 0, "copy unknown token returns 0");
    CHECK(blood_ui_desktop_result_copy(tok, NULL, sizeof(buf)) == 0, "copy NULL out returns 0");
    CHECK(blood_ui_desktop_result_copy(tok, buf, 0) == 0, "copy zero cap returns 0");
    CHECK(blood_ui_desktop_result_copy(tok, buf, 1) == 0, "copy tiny cap returns 0");
    CHECK(blood_ui_desktop_result_copy(tok, buf, len - 1) == 0, "copy len-1 cap returns 0");
    for (size_t i = 0; i < sizeof(buf); i++) {
        CHECK(buf[i] == 0x5a, "failed result_copy must leave output buffer untouched");
    }

    /* Slot remains readable after failed short copy; exact and oversized buffers succeed. */
    CHECK(blood_ui_desktop_result_copy(tok, buf, len) == len, "copy exact cap succeeds");
    CHECK(memcmp(buf, payload, sizeof(payload)) == 0, "copy exact bytes match");
    CHECK(buf[len] == 0x5a, "copy exact cap does not overflow");

    memset(buf, 0x3c, sizeof(buf));
    CHECK(blood_ui_desktop_result_copy(tok, buf, sizeof(buf)) == len, "copy larger cap succeeds");
    CHECK(memcmp(buf, payload, sizeof(payload)) == 0, "copy larger cap bytes match");
    CHECK(buf[len] == 0x3c, "copy larger cap leaves trailing bytes intact");

    /* Free, double-free, and copy-after-free. */
    blood_ui_desktop_result_free(0);
    blood_ui_desktop_result_free(999999);
    blood_ui_desktop_result_free(tok);
    blood_ui_desktop_result_free(tok);
    memset(buf, 0x7e, sizeof(buf));
    CHECK(blood_ui_desktop_result_copy(tok, buf, sizeof(buf)) == 0, "copy freed token returns 0");
    CHECK(buf[0] == 0x7e, "copy freed token leaves buffer untouched");

    /* 64-slot exhaustion: fail closed on 65th, preserve click FIFO head, reuse cleanly on free. */
    FakeNotifCenter *center = [[FakeNotifCenter alloc] init];
    blood_ui_desktop_test_set_notification_center(center);
    blood_ui_desktop_test_set_has_bundle(1);
    int32_t rc = 0;
    CHECK(poll_click_string(&rc) == nil && rc == BLOOD_DESKTOP_OK, "attach delegate before filling slots");

    enum { SLOT_CAP = 64 };
    uint64_t toks[SLOT_CAP];
    uint64_t lens[SLOT_CAP];
    for (int i = 0; i < SLOT_CAP; i++) {
        char msg[16];
        int n = snprintf(msg, sizeof(msg), "slot-%02d", i);
        CHECK(n > 0, "format slot payload");
        pb.dataByType[NSPasteboardTypePNG] = [NSData dataWithBytes:msg length:(NSUInteger)n];
        toks[i] = 0xdeadULL;
        lens[i] = 0xbeefULL;
        CHECK(blood_ui_desktop_clipboard_read_png(&toks[i], &lens[i]) == BLOOD_DESKTOP_OK, "allocate slot");
        CHECK(toks[i] != 0 && lens[i] == (uint64_t)n, "slot token/len valid");
        for (int j = 0; j < i; j++) {
            CHECK(toks[i] != toks[j], "slot tokens must be distinct");
        }
    }

    /* 65th fails closed across PNG, file-URL, and notification-click callers. */
    tok = 0xdeadULL;
    len = 0xbeefULL;
    CHECK(blood_ui_desktop_clipboard_read_png(&tok, &len) == BLOOD_DESKTOP_ERR_FAILED, "65th png fails");
    CHECK(tok == 0 && len == 0, "65th png zeros out-params");

    pb.objectsToRead = @[[NSURL fileURLWithPath:@"/tmp/full.txt"]];
    tok = 0xdeadULL;
    len = 0xbeefULL;
    CHECK(blood_ui_desktop_clipboard_read_files(&tok, &len) == BLOOD_DESKTOP_ERR_FAILED, "65th files fails");
    CHECK(tok == 0 && len == 0, "65th files zeros out-params");

    [center simulateClick:@"preserve-fifo" action:UNNotificationDefaultActionIdentifier];
    tok = 0xdeadULL;
    len = 0xbeefULL;
    CHECK(blood_ui_desktop_poll_notification_click(&tok, &len) == BLOOD_DESKTOP_ERR_FAILED, "65th poll fails");
    CHECK(tok == 0 && len == 0, "65th poll zeros out-params");

    /* Freeing one slot lets the preserved click succeed with a fresh token; no stale data leaks. */
    uint64_t freedTok = toks[17];
    blood_ui_desktop_result_free(freedTok);
    uint64_t reuseTok = 0;
    uint64_t reuseLen = 0;
    CHECK(blood_ui_desktop_poll_notification_click(&reuseTok, &reuseLen) == BLOOD_DESKTOP_OK, "poll after free ok");
    CHECK(reuseTok != 0 && reuseTok != freedTok, "reused slot receives fresh token");
    CHECK(blood_ui_desktop_result_copy(freedTok, buf, sizeof(buf)) == 0, "stale freed token stays invalid");
    NSData *clickData = copy_and_free_token(reuseTok, reuseLen);
    NSString *clickStr = [[NSString alloc] initWithData:clickData encoding:NSUTF8StringEncoding];
    CHECK([clickStr isEqualToString:@"preserve-fifo"], "failed poll preserved FIFO head");

    /* Every remaining slot retains its exact payload without cross-slot corruption. */
    for (int i = 0; i < SLOT_CAP; i++) {
        if (i == 17) continue;
        char expected[16];
        int n = snprintf(expected, sizeof(expected), "slot-%02d", i);
        NSData *got = copy_and_free_token(toks[i], lens[i]);
        CHECK(got.length == (NSUInteger)n && memcmp(got.bytes, expected, (size_t)n) == 0,
              "remaining slot payload intact");
    }
    CHECK(blood_ui_desktop_clipboard_read_png(&tok, &len) == BLOOD_DESKTOP_OK && tok != 0,
          "allocation succeeds after freeing all 64 slots");
    blood_ui_desktop_result_free(tok);
}

static NSData *make_1x1_tiff_data(void) {
    NSBitmapImageRep *rep = [[NSBitmapImageRep alloc]
        initWithBitmapDataPlanes:NULL
                      pixelsWide:1
                      pixelsHigh:1
                   bitsPerSample:8
                 samplesPerPixel:4
                        hasAlpha:YES
                        isPlanar:NO
                  colorSpaceName:NSCalibratedRGBColorSpace
                     bytesPerRow:4
                    bitsPerPixel:32];
    CHECK(rep != nil, "create 1x1 bitmap rep");
    unsigned char *px = rep.bitmapData;
    px[0] = 255; px[1] = 0; px[2] = 0; px[3] = 255;
    NSData *tiff = [rep TIFFRepresentation];
    CHECK(tiff != nil && tiff.length > 0, "encode 1x1 TIFF");
    return tiff;
}

static void test_clipboard_files_and_png(void) {
    FakePasteboard *pb = setup_pasteboard();
    uint64_t tok = 0;
    uint64_t len = 0;

    /* Invalid out-params. */
    CHECK(blood_ui_desktop_clipboard_read_files(NULL, &len) == BLOOD_DESKTOP_ERR_INVALID_ARG, "files read NULL tok");
    CHECK(blood_ui_desktop_clipboard_read_files(&tok, NULL) == BLOOD_DESKTOP_ERR_INVALID_ARG, "files read NULL len");
    CHECK(blood_ui_desktop_clipboard_read_files(&tok, &tok) == BLOOD_DESKTOP_ERR_INVALID_ARG, "files read aliased");
    CHECK(blood_ui_desktop_clipboard_read_png(NULL, &len) == BLOOD_DESKTOP_ERR_INVALID_ARG, "png read NULL tok");
    CHECK(blood_ui_desktop_clipboard_read_png(&tok, NULL) == BLOOD_DESKTOP_ERR_INVALID_ARG, "png read NULL len");
    CHECK(blood_ui_desktop_clipboard_read_png(&tok, &tok) == BLOOD_DESKTOP_ERR_INVALID_ARG, "png read aliased");

    /* Invalid file-list write args do not mutate the pasteboard. */
    const uint8_t dummy[] = { '/', 'a' };
    const uint8_t loneNul[] = { 0u };
    const uint8_t leadNul[] = { 0u, '/', 'a' };
    const uint8_t trailNul[] = { '/', 'a', 0u };
    const uint8_t dblNul[] = { '/', 'a', 0u, 0u, '/', 'b' };
    const uint8_t badUtf8[] = { 0xffu, 0xfeu };
    CHECK(blood_ui_desktop_clipboard_write_files(NULL, 0) == BLOOD_DESKTOP_ERR_INVALID_ARG, "files NULL 0");
    CHECK(blood_ui_desktop_clipboard_write_files(NULL, 2) == BLOOD_DESKTOP_ERR_INVALID_ARG, "files NULL nonzero");
    CHECK(blood_ui_desktop_clipboard_write_files(dummy, 0) == BLOOD_DESKTOP_ERR_INVALID_ARG, "files empty");
    CHECK(blood_ui_desktop_clipboard_write_files(loneNul, sizeof(loneNul)) == BLOOD_DESKTOP_ERR_INVALID_ARG, "files lone NUL");
    CHECK(blood_ui_desktop_clipboard_write_files(leadNul, sizeof(leadNul)) == BLOOD_DESKTOP_ERR_INVALID_ARG, "files lead NUL");
    CHECK(blood_ui_desktop_clipboard_write_files(trailNul, sizeof(trailNul)) == BLOOD_DESKTOP_ERR_INVALID_ARG, "files trail NUL");
    CHECK(blood_ui_desktop_clipboard_write_files(dblNul, sizeof(dblNul)) == BLOOD_DESKTOP_ERR_INVALID_ARG, "files double NUL");
    CHECK(blood_ui_desktop_clipboard_write_files(badUtf8, sizeof(badUtf8)) == BLOOD_DESKTOP_ERR_INVALID_ARG, "files bad UTF-8");
    CHECK(blood_ui_desktop_clipboard_write_files(dummy, BLOOD_DESKTOP_MAX_RESULT_BYTES + 1u) == BLOOD_DESKTOP_ERR_INVALID_ARG,
          "files over aggregate cap");
    NSMutableData *overSingle = [NSMutableData dataWithLength:(NSUInteger)BLOOD_DESKTOP_MAX_INPUT_BYTES + 1u];
    memset(overSingle.mutableBytes, 'a', overSingle.length);
    CHECK(blood_ui_desktop_clipboard_write_files((const uint8_t *)overSingle.bytes, overSingle.length) == BLOOD_DESKTOP_ERR_INVALID_ARG,
          "files over single path cap");
    CHECK(pb.clearCount == 0, "invalid file writes must not clear pasteboard");

    /* Write files clears prior PNG and round-trips UTF-8, spaces, and newlines. */
    const uint8_t seedPng[] = { 0x89u, 'P', 'N', 'G' };
    pb.dataByType[NSPasteboardTypePNG] = [NSData dataWithBytes:seedPng length:sizeof(seedPng)];
    const char multi[] = "/tmp/caf\xc3\xa9/\xe6\x97\xa5\xe6\x9c\xac\xe8\xaa\x9e/doc.txt\0/tmp/with space\nline.bin";
    size_t multiLen = sizeof(multi) - 1u;
    CHECK(blood_ui_desktop_clipboard_write_files((const uint8_t *)multi, multiLen) == BLOOD_DESKTOP_OK,
          "write UTF-8 files ok");
    CHECK(pb.clearCount == 1, "write files cleared contents");
    CHECK(pb.dataByType[NSPasteboardTypePNG] == nil, "write files cleared prior PNG");
    CHECK(blood_ui_desktop_clipboard_read_files(&tok, &len) == BLOOD_DESKTOP_OK, "read UTF-8 files ok");
    CHECK([pb.lastReadOptions[NSPasteboardURLReadingFileURLsOnlyKey] isEqual:@YES],
          "read files requests file URLs only");
    NSData *gotFiles = copy_and_free_token(tok, len);
    /* NSURL fileURLWithPath: normalizes composed accents (e.g. U+00E9) to macOS NFD form. */
    const uint8_t *gf = (const uint8_t *)gotFiles.bytes;
    const uint8_t *sep = (const uint8_t *)memchr(gf, 0, gotFiles.length);
    CHECK(sep != NULL, "UTF-8 file list contains NUL separator");
    size_t firstLen = (size_t)(sep - gf);
    size_t secondLen = gotFiles.length - firstLen - 1u;
    CHECK(memchr(sep + 1, 0, secondLen) == NULL, "UTF-8 file list has exactly two entries");
    NSString *firstPath = [[NSString alloc] initWithBytes:gf length:firstLen encoding:NSUTF8StringEncoding];
    NSString *secondPath = [[NSString alloc] initWithBytes:(sep + 1) length:secondLen encoding:NSUTF8StringEncoding];
    NSString *expectFirst = @"/tmp/caf\u00e9/\u65e5\u672c\u8a9e/doc.txt";
    CHECK([firstPath.precomposedStringWithCanonicalMapping isEqualToString:expectFirst],
          "UTF-8 first path round-trip matches under NFC");
    CHECK([secondPath isEqualToString:@"/tmp/with space\nline.bin"],
          "second path with space and newline matches byte-for-byte");

    /* Relative paths resolve to absolute file URLs. */
    const char rel[] = "rel_probe.txt";
    CHECK(blood_ui_desktop_clipboard_write_files((const uint8_t *)rel, strlen(rel)) == BLOOD_DESKTOP_OK,
          "write relative path ok");
    CHECK(blood_ui_desktop_clipboard_read_files(&tok, &len) == BLOOD_DESKTOP_OK, "read relative path ok");
    NSData *gotRel = copy_and_free_token(tok, len);
    NSString *relStr = [[NSString alloc] initWithData:gotRel encoding:NSUTF8StringEncoding];
    CHECK([relStr hasPrefix:@"/"] && [relStr hasSuffix:@"/rel_probe.txt"], "relative path resolved");

    /* Filtering: skip non-NSURL, non-file URL, and unresolvable file-reference URL; keep resolved. */
    FakeFileRefURL *badRef = [[FakeFileRefURL alloc] initWithString:@"file:///.file/id=1.2"];
    badRef.resolvedURL = nil;
    FakeFileRefURL *goodRef = [[FakeFileRefURL alloc] initWithString:@"file:///.file/id=1.3"];
    goodRef.resolvedURL = [NSURL fileURLWithPath:@"/tmp/resolved.txt"];
    pb.objectsToRead = @[
        @"not-a-url",
        [NSURL URLWithString:@"https://example.com"],
        badRef,
        goodRef,
    ];
    CHECK(blood_ui_desktop_clipboard_read_files(&tok, &len) == BLOOD_DESKTOP_OK, "filtered read files ok");
    NSData *filtered = copy_and_free_token(tok, len);
    NSString *filteredStr = [[NSString alloc] initWithData:filtered encoding:NSUTF8StringEncoding];
    CHECK([filteredStr isEqualToString:@"/tmp/resolved.txt"], "filtered read keeps only resolved file URL");

    /* PNG invalid args. */
    CHECK(blood_ui_desktop_clipboard_write_png(NULL, 0) == BLOOD_DESKTOP_ERR_INVALID_ARG, "png NULL 0");
    CHECK(blood_ui_desktop_clipboard_write_png(NULL, 4) == BLOOD_DESKTOP_ERR_INVALID_ARG, "png NULL nonzero");
    CHECK(blood_ui_desktop_clipboard_write_png(seedPng, 0) == BLOOD_DESKTOP_ERR_INVALID_ARG, "png empty");
    CHECK(blood_ui_desktop_clipboard_write_png(seedPng, BLOOD_DESKTOP_MAX_CLIPBOARD_PNG_BYTES + 1u) == BLOOD_DESKTOP_ERR_INVALID_ARG,
          "png over cap");

    /* PNG round-trip (with embedded NUL) clears prior files; PNG beats TIFF when both present. */
    const uint8_t pngBytes[] = { 0x89u, 'P', 'N', 'G', 0x0du, 0x0au, 0x1au, 0x0au, 0x00u, 0x42u };
    CHECK(blood_ui_desktop_clipboard_write_png(pngBytes, sizeof(pngBytes)) == BLOOD_DESKTOP_OK, "write png ok");
    CHECK(pb.objectsToRead == nil, "write png cleared prior files");
    pb.dataByType[NSPasteboardTypeTIFF] = make_1x1_tiff_data();
    CHECK(blood_ui_desktop_clipboard_read_png(&tok, &len) == BLOOD_DESKTOP_OK, "read png ok");
    NSData *gotPng = copy_and_free_token(tok, len);
    CHECK(gotPng.length == sizeof(pngBytes) && memcmp(gotPng.bytes, pngBytes, sizeof(pngBytes)) == 0,
          "PNG preferred over TIFF and bytes match");

    /* TIFF fallback converts 1x1 TIFF to PNG; corrupt TIFF and oversized payloads fail closed. */
    [pb.dataByType removeObjectForKey:NSPasteboardTypePNG];
    CHECK(blood_ui_desktop_clipboard_read_png(&tok, &len) == BLOOD_DESKTOP_OK && tok != 0, "tiff fallback ok");
    NSData *convPng = copy_and_free_token(tok, len);
    const uint8_t pngSig[8] = { 0x89u, 'P', 'N', 'G', 0x0du, 0x0au, 0x1au, 0x0au };
    CHECK(convPng.length >= 8u && memcmp(convPng.bytes, pngSig, 8u) == 0, "tiff converted to valid PNG");

    pb.dataByType[NSPasteboardTypeTIFF] = [NSData dataWithBytes:"not-a-tiff" length:10];
    CHECK(blood_ui_desktop_clipboard_read_png(&tok, &len) == BLOOD_DESKTOP_ERR_FAILED, "corrupt tiff fails");
    CHECK(tok == 0 && len == 0, "corrupt tiff zeros out-params");

    FakeOversizedData *hugePng = [[FakeOversizedData alloc] init];
    hugePng.fakeLength = (NSUInteger)BLOOD_DESKTOP_MAX_CLIPBOARD_PNG_BYTES + 1u;
    pb.dataByType[NSPasteboardTypePNG] = hugePng;
    CHECK(blood_ui_desktop_clipboard_read_png(&tok, &len) == BLOOD_DESKTOP_ERR_FAILED, "oversized png fails");
    [pb.dataByType removeObjectForKey:NSPasteboardTypePNG];

    FakeOversizedData *hugeTiff = [[FakeOversizedData alloc] init];
    hugeTiff.fakeLength = (NSUInteger)BLOOD_DESKTOP_MAX_CLIPBOARD_TIFF_BYTES + 1u;
    pb.dataByType[NSPasteboardTypeTIFF] = hugeTiff;
    CHECK(blood_ui_desktop_clipboard_read_png(&tok, &len) == BLOOD_DESKTOP_ERR_FAILED, "oversized tiff fails");

    /* Failure returns and exceptions from pasteboard. */
    pb.writeObjectsReturnsNo = YES;
    CHECK(blood_ui_desktop_clipboard_write_files(dummy, sizeof(dummy)) == BLOOD_DESKTOP_ERR_FAILED, "writeObjects NO");
    pb.writeObjectsReturnsNo = NO;
    pb.setDataReturnsNo = YES;
    CHECK(blood_ui_desktop_clipboard_write_png(pngBytes, sizeof(pngBytes)) == BLOOD_DESKTOP_ERR_FAILED, "setData NO");
    pb.setDataReturnsNo = NO;

    pb.throwOnReadObjects = YES;
    CHECK(blood_ui_desktop_clipboard_read_files(&tok, &len) == BLOOD_DESKTOP_ERR_FAILED, "readObjects throw");
    pb.throwOnReadObjects = NO;
    pb.throwOnWriteObjects = YES;
    CHECK(blood_ui_desktop_clipboard_write_files(dummy, sizeof(dummy)) == BLOOD_DESKTOP_ERR_FAILED, "writeObjects throw");
    pb.throwOnWriteObjects = NO;
    pb.throwOnDataForType = YES;
    CHECK(blood_ui_desktop_clipboard_read_png(&tok, &len) == BLOOD_DESKTOP_ERR_FAILED, "dataForType throw");
    pb.throwOnDataForType = NO;
    pb.throwOnSetData = YES;
    CHECK(blood_ui_desktop_clipboard_write_png(pngBytes, sizeof(pngBytes)) == BLOOD_DESKTOP_ERR_FAILED, "setData throw");
    pb.throwOnSetData = NO;

    /* Off-main without NSApp returns ERR_NO_APP; off-main with NSApp dispatches to main queue. */
    blood_ui_desktop_test_set_has_app(0);
    __block int32_t bgRc0 = 0, bgRc1 = 0, bgRc2 = 0, bgRc3 = 0;
    dispatch_semaphore_t noAppDone = dispatch_semaphore_create(0);
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{
        uint64_t t = 0, l = 0;
        bgRc0 = blood_ui_desktop_clipboard_read_files(&t, &l);
        bgRc1 = blood_ui_desktop_clipboard_write_files((const uint8_t *)"/tmp/x", 6);
        bgRc2 = blood_ui_desktop_clipboard_read_png(&t, &l);
        bgRc3 = blood_ui_desktop_clipboard_write_png((const uint8_t *)"\x89PNG", 4);
        dispatch_semaphore_signal(noAppDone);
    });
    CHECK(dispatch_semaphore_wait(noAppDone, dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_SEC)) == 0,
          "off-main clipboard without NSApp returns");
    CHECK(bgRc0 == BLOOD_DESKTOP_ERR_NO_APP && bgRc1 == BLOOD_DESKTOP_ERR_NO_APP &&
          bgRc2 == BLOOD_DESKTOP_ERR_NO_APP && bgRc3 == BLOOD_DESKTOP_ERR_NO_APP,
          "off-main clipboard without NSApp returns NO_APP");

    blood_ui_desktop_test_set_has_app(1);
    __block _Atomic bool bgOk = false;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{
        const uint8_t p[4] = { 1u, 2u, 3u, 4u };
        uint64_t t = 0, l = 0;
        int32_t wrc = blood_ui_desktop_clipboard_write_png(p, sizeof(p));
        int32_t rrc = blood_ui_desktop_clipboard_read_png(&t, &l);
        uint8_t out[4] = { 0 };
        uint64_t got = (t != 0) ? blood_ui_desktop_result_copy(t, out, sizeof(out)) : 0;
        blood_ui_desktop_result_free(t);
        bool ok = (wrc == BLOOD_DESKTOP_OK && rrc == BLOOD_DESKTOP_OK && l == 4u && got == 4u && memcmp(out, p, 4u) == 0);
        atomic_store_explicit(&bgOk, ok, memory_order_release);
    });
    pump_main_until(^BOOL { return atomic_load_explicit(&bgOk, memory_order_acquire); },
                    2.0, "off-main clipboard round-trip with NSApp");

    /* nil pasteboard fails closed. */
    blood_ui_desktop_test_set_pasteboard(nil);
    CHECK(blood_ui_desktop_clipboard_read_files(&tok, &len) == BLOOD_DESKTOP_ERR_FAILED, "nil pb read files");
    CHECK(blood_ui_desktop_clipboard_write_files(dummy, sizeof(dummy)) == BLOOD_DESKTOP_ERR_FAILED, "nil pb write files");
    CHECK(blood_ui_desktop_clipboard_read_png(&tok, &len) == BLOOD_DESKTOP_ERR_FAILED, "nil pb read png");
    CHECK(blood_ui_desktop_clipboard_write_png(pngBytes, sizeof(pngBytes)) == BLOOD_DESKTOP_ERR_FAILED, "nil pb write png");
}

static void test_shared_url_vectors_and_opener(void) {
    blood_ui_desktop_test_reset();
    NSMutableArray<NSString *> *opened = [NSMutableArray array];
    __block BOOL openerResult = YES;
    blood_ui_desktop_test_set_url_opener(^BOOL(NSURL *url) {
        CHECK([NSThread isMainThread], "openURL must run on main thread");
        [opened addObject:(url.absoluteString ?: @"")];
        return openerResult;
    });

    /* Kept in lockstep with `shared_valid_urls` in `pkg/ui_desktop/desktop_tests.blood`. */
    const char *validUrls[] = {
        "https://example.com",
        "https://example.com/a?b=1",
        "https://example.com/path?a=1&b=2#frag",
        "http://localhost:8080",
        "http://localhost:8080/health",
        "mailto:a@b.com",
        "mailto:alice@example.com",
        "mailto:alice@example.com?subject=hello%20world",
        "mailto:?subject=hi",
        "https://user@example.com/path",
        "https://user:pass@[::1]:8443/p?q=1#f",
        "https://[::1]:8080/x",
        "https://[2001:db8::1]/x",
        "https://[::ffff:192.0.2.1]/x",
        "https://[v1.fe80+a]/x",
        "https://example.com:",
        "https://example.com:0",
        "https://example.com:65535",
        "https://@example.com",
        "https://example.com/caf\xc3\xa9",
        "https://m\xc3\xbcnchen.de/path",
        "HTTPS://EXAMPLE.COM/Docs",
        "Http://Example.Org",
        "MailTo:Bob@Example.Com",
    };
    for (size_t i = 0; i < sizeof(validUrls) / sizeof(validUrls[0]); i++) {
        NSUInteger before = opened.count;
        int32_t rc = blood_ui_desktop_open_url((const uint8_t *)validUrls[i], strlen(validUrls[i]));
        CHECK(rc == BLOOD_DESKTOP_OK && opened.count == before + 1u, validUrls[i]);
    }

    [opened removeAllObjects];

    /* Kept in lockstep with `shared_invalid_urls` in `pkg/ui_desktop/desktop_tests.blood`. */
    const char *invalidUrls[] = {
        "",
        "   ",
        "https://example.com/has space",
        " https://example.com",
        "https://example.com ",
        "https://bad host",
        "https://a\nb",
        "https://a\rb",
        "https://a\tb",
        "https://a\x01" "b",
        "https://a\x7f" "b",
        "https://a\xc2\x85" "b",
        "https://example.com\\path",
        "file:///etc/passwd",
        "FILE:///etc/passwd",
        "javascript:alert(1)",
        "JavaScript:alert(1)",
        "ssh://host.example.com",
        "data:text/plain,x",
        "data:text/html,hi",
        "ftp://example.com/file",
        "tel:+15551234567",
        "/relative/path",
        "example.com",
        "https:",
        "https://",
        "https:example.com",
        "http://",
        "https:///",
        "https://?a=1",
        "https://#frag",
        "https://user@",
        "https://:80",
        "https://user@:80",
        "https://a@b@example.com",
        "https://example.com:65536",
        "https://example.com:abc",
        "https://example.com:80:90",
        "https://example.com%2fevil.com",
        "https://example.com%00evil.com",
        "https://example.com%40evil.com",
        "https://example.com%3a80/x",
        "https://example.com%23evil/x",
        "https://example.com%3fevil/x",
        "https://example.com%20evil.com",
        "https://example.com%0aevil.com",
        "https://example.com%7fevil.com",
        "https://example.com%c2%85evil.com",
        "https://exa%2mple.com",
        "https://user%2G@example.com",
        "https://user<bad>@example.com",
        "https://bad^host.com",
        "https://[::1",
        "https://[]",
        "https://[::1]foo",
        "https://[not-ipv6]",
        "https://[1::2::3]",
        "https://[1:::]",
        "https://[1:2:3:4:5:6:7]",
        "https://[1:2:3:4:5:6:7:8:9]",
        "https://[::1%25en0]",
        "https://[::ffff:256.0.0.1]",
        "https://[::ffff:01.0.0.1]",
        "https://[v.a]",
        "https://[v1.]",
        "https://[v1.a/b]",
        "mailto:",
        "mailto:?",
        "mailto:?#frag",
        "mailto:#frag",
        "mailto:#?subject=hi",
        "mailto:/",
        "mailto:/alice@example.com",
        "mailto://alice@example.com",
    };
    for (size_t i = 0; i < sizeof(invalidUrls) / sizeof(invalidUrls[0]); i++) {
        int32_t rc = blood_ui_desktop_open_url((const uint8_t *)invalidUrls[i], strlen(invalidUrls[i]));
        CHECK(rc == BLOOD_DESKTOP_ERR_INVALID_URL, invalidUrls[i]);
    }

    /* C-only boundary cases: embedded NUL, NULL pointers, invalid UTF-8, exact & over MAX_URL_BYTES. */
    const uint8_t withNul[] = "https://example.com/a\0b";
    CHECK(blood_ui_desktop_open_url(withNul, sizeof(withNul) - 1u) == BLOOD_DESKTOP_ERR_INVALID_URL, "url embedded NUL");
    CHECK(blood_ui_desktop_open_url(NULL, 0) == BLOOD_DESKTOP_ERR_INVALID_URL, "url NULL 0");
    CHECK(blood_ui_desktop_open_url(NULL, 5) == BLOOD_DESKTOP_ERR_INVALID_URL, "url NULL nonzero");
    const uint8_t badUtf8[] = { 'h', 't', 't', 'p', 's', ':', '/', '/', 'a', '.', 'c', '/', 0xffu };
    CHECK(blood_ui_desktop_open_url(badUtf8, sizeof(badUtf8)) == BLOOD_DESKTOP_ERR_INVALID_URL, "url invalid UTF-8");
    const uint8_t mixedC1[] = "https://example.com\xc2%85evil.com";
    CHECK(blood_ui_desktop_open_url(mixedC1, sizeof(mixedC1) - 1u) == BLOOD_DESKTOP_ERR_INVALID_URL, "url split C1");
    CHECK(opened.count == 0, "rejected URLs must never reach opener");

    const char *prefix = "https://example.com/";
    size_t plen = strlen(prefix);
    NSMutableData *limitBuf = [NSMutableData dataWithLength:(NSUInteger)BLOOD_DESKTOP_MAX_URL_BYTES + 1u];
    memcpy(limitBuf.mutableBytes, prefix, plen);
    memset((uint8_t *)limitBuf.mutableBytes + plen, 'a', limitBuf.length - plen);
    CHECK(blood_ui_desktop_open_url((const uint8_t *)limitBuf.bytes, BLOOD_DESKTOP_MAX_URL_BYTES) == BLOOD_DESKTOP_OK,
          "url at MAX_URL_BYTES accepted");
    CHECK(blood_ui_desktop_open_url((const uint8_t *)limitBuf.bytes, BLOOD_DESKTOP_MAX_URL_BYTES + 1u) == BLOOD_DESKTOP_ERR_INVALID_URL,
          "url over MAX_URL_BYTES rejected");

    /* Opener failure and off-main async dispatch. */
    openerResult = NO;
    CHECK(blood_ui_desktop_open_url((const uint8_t *)"https://example.com/fail", 24) == BLOOD_DESKTOP_ERR_FAILED,
          "opener NO returns ERR_FAILED on main");

    openerResult = YES;
    [opened removeAllObjects];
    __block int32_t bgRc = -999;
    dispatch_semaphore_t done = dispatch_semaphore_create(0);
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{
        bgRc = blood_ui_desktop_open_url((const uint8_t *)"https://example.com/bg", 22);
        dispatch_semaphore_signal(done);
    });
    CHECK(dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_SEC)) == 0, "bg open_url returned");
    CHECK(bgRc == BLOOD_DESKTOP_OK, "bg open_url returns OK once queued");
    drain_main_queue();
    CHECK(opened.count == 1 && [opened[0] isEqualToString:@"https://example.com/bg"], "bg open_url ran on main");
}

static void test_dialogs_badge_and_shared_extension_vectors(void) {
    blood_ui_desktop_test_reset();
    CHECK(NSApp == nil, "headless test process must keep NSApp nil");

    uint64_t tok = 0;
    uint64_t len = 0;

    /* Invalid out-params, flags, and text args fail before NSApp check. */
    CHECK(blood_ui_desktop_open_files(NULL, 0, NULL, 0, NULL, 0, NULL, 0, BLOOD_DESKTOP_OPEN_FILES, NULL, &len) == BLOOD_DESKTOP_ERR_INVALID_ARG,
          "open NULL tok");
    CHECK(blood_ui_desktop_open_files(NULL, 0, NULL, 0, NULL, 0, NULL, 0, BLOOD_DESKTOP_OPEN_FILES, &tok, NULL) == BLOOD_DESKTOP_ERR_INVALID_ARG,
          "open NULL len");
    CHECK(blood_ui_desktop_open_files(NULL, 0, NULL, 0, NULL, 0, NULL, 0, BLOOD_DESKTOP_OPEN_FILES, &tok, &tok) == BLOOD_DESKTOP_ERR_INVALID_ARG,
          "open aliased out");
    CHECK(blood_ui_desktop_open_files(NULL, 0, NULL, 0, NULL, 0, NULL, 0, 0u, &tok, &len) == BLOOD_DESKTOP_ERR_INVALID_ARG,
          "open empty flags");
    CHECK(blood_ui_desktop_open_files(NULL, 0, NULL, 0, NULL, 0, NULL, 0, 8u, &tok, &len) == BLOOD_DESKTOP_ERR_INVALID_ARG,
          "open unknown flag");
    CHECK(blood_ui_desktop_save_file(NULL, 0, NULL, 0, NULL, 0, NULL, 0, NULL, 0, &tok, &tok) == BLOOD_DESKTOP_ERR_INVALID_ARG,
          "save aliased out");

    const uint8_t nulTxt[] = { 'a', 0u, 'b' };
    const uint8_t badUtf8[] = { 0xffu, 0xfeu };
    CHECK(blood_ui_desktop_open_files(nulTxt, sizeof(nulTxt), NULL, 0, NULL, 0, NULL, 0, BLOOD_DESKTOP_OPEN_FILES, &tok, &len) == BLOOD_DESKTOP_ERR_INVALID_ARG,
          "open title NUL");
    CHECK(blood_ui_desktop_open_files(NULL, 0, badUtf8, sizeof(badUtf8), NULL, 0, NULL, 0, BLOOD_DESKTOP_OPEN_FILES, &tok, &len) == BLOOD_DESKTOP_ERR_INVALID_ARG,
          "open prompt bad UTF-8");
    CHECK(blood_ui_desktop_open_files(NULL, 0, NULL, 0, nulTxt, sizeof(nulTxt), NULL, 0, BLOOD_DESKTOP_OPEN_FILES, &tok, &len) == BLOOD_DESKTOP_ERR_INVALID_ARG,
          "open dir NUL");
    CHECK(blood_ui_desktop_save_file(NULL, 0, NULL, 0, NULL, 0, nulTxt, sizeof(nulTxt), NULL, 0, &tok, &len) == BLOOD_DESKTOP_ERR_INVALID_ARG,
          "save default_name NUL");
    CHECK(blood_ui_desktop_open_files(NULL, 1, NULL, 0, NULL, 0, NULL, 0, BLOOD_DESKTOP_OPEN_FILES, &tok, &len) == BLOOD_DESKTOP_ERR_INVALID_ARG,
          "open NULL nonzero title");
    CHECK(blood_ui_desktop_open_files((const uint8_t *)"x", BLOOD_DESKTOP_MAX_INPUT_BYTES + 1u, NULL, 0, NULL, 0, NULL, 0, BLOOD_DESKTOP_OPEN_FILES, &tok, &len) == BLOOD_DESKTOP_ERR_INVALID_ARG,
          "open oversized title");

    /* Kept in lockstep with `shared_valid_exts` / `shared_invalid_exts` in `desktop_tests.blood`. */
    const char *validExts[] = {
        "png",
        "PDF",
        "txt",
        "md",
        "c++",
        "f90",
        "rs",
        "unknownextxyz999",
        "png\nPDF\ntxt",
    };
    for (size_t i = 0; i < sizeof(validExts) / sizeof(validExts[0]); i++) {
        tok = 0xdeadULL; len = 0xbeefULL;
        int32_t orc = blood_ui_desktop_open_files(NULL, 0, NULL, 0, NULL, 0,
                                                  (const uint8_t *)validExts[i], strlen(validExts[i]),
                                                  BLOOD_DESKTOP_OPEN_FILES, &tok, &len);
        CHECK(orc == BLOOD_DESKTOP_ERR_NO_APP && tok == 0 && len == 0, validExts[i]);
        tok = 0xdeadULL; len = 0xbeefULL;
        int32_t src = blood_ui_desktop_save_file(NULL, 0, NULL, 0, NULL, 0, NULL, 0,
                                                 (const uint8_t *)validExts[i], strlen(validExts[i]),
                                                 &tok, &len);
        CHECK(src == BLOOD_DESKTOP_ERR_NO_APP && tok == 0 && len == 0, validExts[i]);
    }
    CHECK(blood_ui_desktop_open_files(NULL, 0, NULL, 0, NULL, 0, NULL, 0, BLOOD_DESKTOP_OPEN_FILES, &tok, &len) == BLOOD_DESKTOP_ERR_NO_APP,
          "empty extension list reaches NO_APP");

    const char *invalidExts[] = {
        ".png",
        "../x",
        "a/b",
        "a\\b",
        "a.b",
        "tar.gz",
        "a.",
        "a b",
        "png ",
        "pn\rg",
        "pn\tg",
        "pn\x01" "g",
        "pn\x7f" "g",
        "\n",
        "\npng",
        "png\n",
        "png\n\ntxt",
    };
    for (size_t i = 0; i < sizeof(invalidExts) / sizeof(invalidExts[0]); i++) {
        tok = 0xdeadULL; len = 0xbeefULL;
        int32_t orc = blood_ui_desktop_open_files(NULL, 0, NULL, 0, NULL, 0,
                                                  (const uint8_t *)invalidExts[i], strlen(invalidExts[i]),
                                                  BLOOD_DESKTOP_OPEN_FILES, &tok, &len);
        CHECK(orc == BLOOD_DESKTOP_ERR_INVALID_ARG && tok == 0 && len == 0, invalidExts[i]);
        tok = 0xdeadULL; len = 0xbeefULL;
        int32_t src = blood_ui_desktop_save_file(NULL, 0, NULL, 0, NULL, 0, NULL, 0,
                                                 (const uint8_t *)invalidExts[i], strlen(invalidExts[i]),
                                                 &tok, &len);
        CHECK(src == BLOOD_DESKTOP_ERR_INVALID_ARG && tok == 0 && len == 0, invalidExts[i]);
    }
    CHECK(blood_ui_desktop_open_files(NULL, 0, NULL, 0, NULL, 0, nulTxt, sizeof(nulTxt), BLOOD_DESKTOP_OPEN_FILES, &tok, &len) == BLOOD_DESKTOP_ERR_INVALID_ARG,
          "ext NUL");
    CHECK(blood_ui_desktop_open_files(NULL, 0, NULL, 0, NULL, 0, badUtf8, sizeof(badUtf8), BLOOD_DESKTOP_OPEN_FILES, &tok, &len) == BLOOD_DESKTOP_ERR_INVALID_ARG,
          "ext bad UTF-8");
    CHECK(blood_ui_desktop_open_files(NULL, 0, NULL, 0, NULL, 0, NULL, 3, BLOOD_DESKTOP_OPEN_FILES, &tok, &len) == BLOOD_DESKTOP_ERR_INVALID_ARG,
          "ext NULL nonzero");
    CHECK(blood_ui_desktop_open_files(NULL, 0, NULL, 0, NULL, 0, (const uint8_t *)"a", BLOOD_DESKTOP_MAX_INPUT_BYTES + 1u, BLOOD_DESKTOP_OPEN_FILES, &tok, &len) == BLOOD_DESKTOP_ERR_INVALID_ARG,
          "ext over cap");

    /* Dock badge validation & headless NO_APP on main thread. */
    CHECK(blood_ui_desktop_set_dock_badge(0u, (const uint8_t *)"1", 1) == BLOOD_DESKTOP_ERR_INVALID_ARG, "badge has_label=0 len!=0");
    CHECK(blood_ui_desktop_set_dock_badge(1u, nulTxt, sizeof(nulTxt)) == BLOOD_DESKTOP_ERR_INVALID_ARG, "badge NUL");
    CHECK(blood_ui_desktop_set_dock_badge(1u, badUtf8, sizeof(badUtf8)) == BLOOD_DESKTOP_ERR_INVALID_ARG, "badge bad UTF-8");
    CHECK(blood_ui_desktop_set_dock_badge(1u, (const uint8_t *)"3", 1) == BLOOD_DESKTOP_ERR_NO_APP, "badge valid NO_APP");
    CHECK(blood_ui_desktop_set_dock_badge(0u, NULL, 0) == BLOOD_DESKTOP_ERR_NO_APP, "badge clear NO_APP");

    /* Notification & poll argument validation. */
    CHECK(blood_ui_desktop_notify((const uint8_t *)"T", 1, (const uint8_t *)"B", 1, 0u, (const uint8_t *)"S", 1, 0u, NULL, 0) == BLOOD_DESKTOP_ERR_INVALID_ARG,
          "notify has_sub=0 len!=0");
    CHECK(blood_ui_desktop_notify((const uint8_t *)"T", 1, (const uint8_t *)"B", 1, 0u, NULL, 0, 0u, (const uint8_t *)"I", 1) == BLOOD_DESKTOP_ERR_INVALID_ARG,
          "notify has_id=0 len!=0");
    CHECK(blood_ui_desktop_notify((const uint8_t *)"T", 1, (const uint8_t *)"B", 1, 0u, NULL, 0, 1u, (const uint8_t *)"", 0) == BLOOD_DESKTOP_ERR_INVALID_ARG,
          "notify has_id=1 len==0");
    CHECK(blood_ui_desktop_notify(nulTxt, sizeof(nulTxt), (const uint8_t *)"B", 1, 0u, NULL, 0, 0u, NULL, 0) == BLOOD_DESKTOP_ERR_INVALID_ARG,
          "notify title NUL");
    CHECK(blood_ui_desktop_notify((const uint8_t *)"T", 1, badUtf8, sizeof(badUtf8), 0u, NULL, 0, 0u, NULL, 0) == BLOOD_DESKTOP_ERR_INVALID_ARG,
          "notify body bad UTF-8");
    CHECK(blood_ui_desktop_poll_notification_click(NULL, &len) == BLOOD_DESKTOP_ERR_INVALID_ARG, "poll NULL tok");
    CHECK(blood_ui_desktop_poll_notification_click(&tok, NULL) == BLOOD_DESKTOP_ERR_INVALID_ARG, "poll NULL len");
    CHECK(blood_ui_desktop_poll_notification_click(&tok, &tok) == BLOOD_DESKTOP_ERR_INVALID_ARG, "poll aliased out");
}

static FakeNotifCenter *setup_bundled(void) {
    blood_ui_desktop_test_reset();
    FakeNotifCenter *center = [[FakeNotifCenter alloc] init];
    blood_ui_desktop_test_set_notification_center(center);
    blood_ui_desktop_test_set_has_bundle(1);
    return center;
}

/* ---- Tests ---- */

static void test_bundle_guard_and_nil_center(void) {
    blood_ui_desktop_test_reset();
    /* Real unbundled CLI process fails fast without touching UNUserNotificationCenter. */
    CHECK(post_note("u1", "T", "B", NULL) == BLOOD_DESKTOP_ERR_NO_BUNDLE, "unbundled notify");
    int32_t rc = 0;
    CHECK(poll_click_string(&rc) == nil && rc == BLOOD_DESKTOP_ERR_NO_BUNDLE, "unbundled poll");

    blood_ui_desktop_test_set_has_bundle(1);
    blood_ui_desktop_test_set_notification_center(nil);
    CHECK(post_note("u2", "T", "B", NULL) == BLOOD_DESKTOP_ERR_FAILED, "nil center notify");
    CHECK(poll_click_string(&rc) == nil && rc == BLOOD_DESKTOP_ERR_FAILED, "nil center poll");
}

static void test_denial_recheck_restore_revoke_and_reset(void) {
    FakeNotifCenter *c = setup_bundled();
    c.status = UNAuthorizationStatusNotDetermined;
    c.grantOnRequest = NO;

    /* 1. Initial notify: NotDetermined -> requestAuthorization -> denied, 0 delivered. */
    CHECK(post_note("n1", "T1", "B1", "S1") == BLOOD_DESKTOP_OK, "n1 queued");
    CHECK(c.settingsCalls == 1 && c.requestAuthCalls == 0, "n1 checks settings first");
    CHECK(c.delegate != nil, "delegate attached on first notify");
    [c completeSettings];
    drain_main_queue();
    CHECK(c.requestAuthCalls == 1, "n1 prompts when NotDetermined");
    [c completeAuth];
    drain_main_queue();
    CHECK(c.status == UNAuthorizationStatusDenied, "fake status updated to denied");
    CHECK(c.deliveredIds.count == 0, "n1 dropped on denial");

    /* 2. Subsequent notify while still denied: rechecks settings, does NOT re-prompt, 0 delivered. */
    CHECK(post_note("n2", "T2", "B2", NULL) == BLOOD_DESKTOP_OK, "n2 queued");
    CHECK(c.settingsCalls == 2 && c.requestAuthCalls == 1, "n2 rechecks settings without re-prompting");
    [c completeSettings];
    drain_main_queue();
    CHECK(c.requestAuthCalls == 1 && c.deliveredIds.count == 0, "n2 dropped while still denied");

    /* 3. User restores permission (Denied -> Authorized): next notify rechecks and delivers n3 only. */
    c.status = UNAuthorizationStatusAuthorized;
    CHECK(post_note("n3", "T3", "B3", "Sub3") == BLOOD_DESKTOP_OK, "n3 queued");
    CHECK(c.settingsCalls == 3 && c.requestAuthCalls == 1, "n3 rechecks settings without re-prompting");
    [c completeSettings];
    drain_main_queue();
    CHECK(c.deliveredIds.count == 1, "n3 delivered after restoration");
    CHECK([c.deliveredIds[0] isEqualToString:@"n3"], "n3 id matches");
    CHECK([c.deliveredTitles[0] isEqualToString:@"T3"], "n3 title matches");
    CHECK([c.deliveredBodies[0] isEqualToString:@"B3"], "n3 body matches");
    CHECK([c.deliveredSubtitles[0] isEqualToString:@"Sub3"], "n3 subtitle matches");

    /* 4. User revokes permission (Authorized -> Denied): next notify does NOT deliver. */
    c.status = UNAuthorizationStatusDenied;
    CHECK(post_note("n4", "T4", "B4", NULL) == BLOOD_DESKTOP_OK, "n4 queued");
    CHECK(c.settingsCalls == 4 && c.requestAuthCalls == 1, "n4 rechecks settings");
    [c completeSettings];
    drain_main_queue();
    CHECK(c.deliveredIds.count == 1, "n4 dropped after revocation");

    /* 5. User restores to Provisional: delivers without re-prompting. */
    c.status = UNAuthorizationStatusProvisional;
    CHECK(post_note("n5", "T5", "B5", NULL) == BLOOD_DESKTOP_OK, "n5 queued");
    [c completeSettings];
    drain_main_queue();
    CHECK(c.requestAuthCalls == 1 && c.deliveredIds.count == 2, "n5 delivered under Provisional");
    CHECK([c.deliveredIds[1] isEqualToString:@"n5"], "n5 id matches");

    /* 6. Permission reset to NotDetermined: re-prompts once and delivers on grant. */
    c.status = UNAuthorizationStatusNotDetermined;
    c.grantOnRequest = YES;
    CHECK(post_note("n6", "T6", "B6", NULL) == BLOOD_DESKTOP_OK, "n6 queued");
    [c completeSettings];
    drain_main_queue();
    CHECK(c.requestAuthCalls == 2, "n6 re-prompts after reset");
    [c completeAuth];
    drain_main_queue();
    CHECK(c.deliveredIds.count == 3 && [c.deliveredIds[2] isEqualToString:@"n6"], "n6 delivered");
}

static void test_duplicate_callbacks_errors_and_nil_settings(void) {
    FakeNotifCenter *c = setup_bundled();
    c.status = UNAuthorizationStatusNotDetermined;
    c.errorOnRequest = YES;

    /* requestAuthorization error drops queued notifications and does not wedge state. */
    CHECK(post_note("e1", "T", "B", NULL) == BLOOD_DESKTOP_OK, "e1 queued");
    [c completeSettings];
    drain_main_queue();
    [c completeAuth];
    drain_main_queue();
    CHECK(c.deliveredIds.count == 0, "e1 dropped on auth error");

    /* nil settings drops queued notifications without crashing or wedging. */
    c.errorOnRequest = NO;
    c.returnNilSettings = YES;
    CHECK(post_note("e2", "T", "B", NULL) == BLOOD_DESKTOP_OK, "e2 queued");
    [c completeSettings];
    drain_main_queue();
    CHECK(c.deliveredIds.count == 0, "e2 dropped on nil settings");

    /* Duplicate completion handler invocation is ignored (no double delivery or clobbering). */
    c.returnNilSettings = NO;
    c.status = UNAuthorizationStatusAuthorized;
    CHECK(post_note("e3", "T", "B", NULL) == BLOOD_DESKTOP_OK, "e3 queued");
    fake_settings_cb_t saved = c.pendingSettingsCb;
    c.pendingSettingsCb = nil;
    UNNotificationSettings *snap = [c currentSettingsSnapshot];
    saved(snap);
    saved(snap);
    drain_main_queue();
    CHECK(c.deliveredIds.count == 1 && [c.deliveredIds[0] isEqualToString:@"e3"], "dup settings cb ignored");
    /* Stale callback invoked during a later in-flight cycle is also ignored. */
    CHECK(post_note("e4", "T", "B", NULL) == BLOOD_DESKTOP_OK, "e4 queued");
    saved(snap);
    drain_main_queue();
    CHECK(c.deliveredIds.count == 1, "stale settings cb from prior epoch ignored");
    [c completeSettings];
    drain_main_queue();
    CHECK(c.deliveredIds.count == 2 && [c.deliveredIds[1] isEqualToString:@"e4"], "e4 delivered");

    /* Duplicate and stale requestAuthorization callback invocations are ignored. */
    c = setup_bundled();
    c.status = UNAuthorizationStatusNotDetermined;
    c.grantOnRequest = YES;
    CHECK(post_note("a1", "T", "B", NULL) == BLOOD_DESKTOP_OK, "a1 queued");
    [c completeSettings];
    drain_main_queue();
    fake_auth_cb_t savedAuth = c.pendingAuthCb;
    CHECK(savedAuth != nil, "expected pending auth callback");
    c.pendingAuthCb = nil;
    c.status = UNAuthorizationStatusAuthorized;
    savedAuth(YES, nil);
    savedAuth(YES, nil);
    drain_main_queue();
    CHECK(c.deliveredIds.count == 1 && [c.deliveredIds[0] isEqualToString:@"a1"], "dup auth cb ignored");

    CHECK(post_note("a2", "T", "B", NULL) == BLOOD_DESKTOP_OK, "a2 queued");
    savedAuth(YES, nil);
    drain_main_queue();
    CHECK(c.deliveredIds.count == 1, "stale auth cb from prior epoch ignored");
    [c completeSettings];
    drain_main_queue();
    CHECK(c.deliveredIds.count == 2 && [c.deliveredIds[1] isEqualToString:@"a2"], "a2 delivered");

    /* Stale settings and auth callbacks fired across test_reset are ignored. */
    c = setup_bundled();
    c.status = UNAuthorizationStatusNotDetermined;
    CHECK(post_note("pre", "T", "B", NULL) == BLOOD_DESKTOP_OK, "pre queued");
    fake_settings_cb_t preResetSettings = c.pendingSettingsCb;
    CHECK(preResetSettings != nil, "pre-reset settings cb");
    [c completeSettings];
    drain_main_queue();
    fake_auth_cb_t preResetAuth = c.pendingAuthCb;
    CHECK(preResetAuth != nil, "pre-reset auth cb");
    c.pendingAuthCb = nil;

    FakeNotifCenter *c2 = setup_bundled();
    c2.status = UNAuthorizationStatusAuthorized;
    CHECK(post_note("r1", "T", "B", NULL) == BLOOD_DESKTOP_OK, "r1 queued after reset");
    UNNotificationSettings *authSnap = [c2 currentSettingsSnapshot];
    preResetSettings(authSnap);
    preResetAuth(YES, nil);
    drain_main_queue();
    CHECK(c2.deliveredIds.count == 0, "pre-reset callbacks must not deliver r1");
    [c2 completeSettings];
    drain_main_queue();
    CHECK(c2.deliveredIds.count == 1 && [c2.deliveredIds[0] isEqualToString:@"r1"], "r1 delivered normally");
}

static void test_pending_queue_coalescing_and_cap(void) {
    FakeNotifCenter *c = setup_bundled();
    c.status = UNAuthorizationStatusNotDetermined;
    c.grantOnRequest = YES;

    CHECK(post_note("q0", "T", "B", NULL) == BLOOD_DESKTOP_OK, "q0 queued");
    CHECK(post_note("q1", "T", "B", NULL) == BLOOD_DESKTOP_OK, "q1 queued during settings");
    CHECK(c.settingsCalls == 1, "coalesced into one settings check");
    [c completeSettings];
    drain_main_queue();
    CHECK(c.requestAuthCalls == 1, "prompt started");
    CHECK(post_note("q2", "T", "B", NULL) == BLOOD_DESKTOP_OK, "q2 queued during prompt");
    [c completeAuth];
    drain_main_queue();
    CHECK(c.deliveredIds.count == 3, "all three coalesced notifications delivered");
    CHECK([c.deliveredIds[0] isEqualToString:@"q0"], "q0 order");
    CHECK([c.deliveredIds[1] isEqualToString:@"q1"], "q1 order");
    CHECK([c.deliveredIds[2] isEqualToString:@"q2"], "q2 order");

    /* Cap 64: overflow drops oldest. */
    c.deliveredIds = [NSMutableArray array];
    c.status = UNAuthorizationStatusAuthorized;
    for (int i = 0; i < 67; i++) {
        char idbuf[16];
        snprintf(idbuf, sizeof(idbuf), "b%d", i);
        CHECK(post_note(idbuf, "T", "B", NULL) == BLOOD_DESKTOP_OK, "burst queued");
    }
    CHECK(c.settingsCalls == 2, "burst uses single settings check");
    [c completeSettings];
    drain_main_queue();
    CHECK(c.deliveredIds.count == 64, "pending queue capped at 64");
    CHECK([c.deliveredIds[0] isEqualToString:@"b3"], "oldest 3 dropped");
    CHECK([c.deliveredIds[63] isEqualToString:@"b66"], "newest kept");
}

static void test_callback_threading_modes_and_exceptions(void) {
    fake_delivery_mode_t modes[] = {
        FAKE_DELIVERY_SYNC,
        FAKE_DELIVERY_MAIN_ASYNC,
        FAKE_DELIVERY_BG_ASYNC,
    };
    for (size_t i = 0; i < sizeof(modes) / sizeof(modes[0]); i++) {
        FakeNotifCenter *c = setup_bundled();
        c.settingsMode = modes[i];
        c.authMode = modes[i];
        c.status = UNAuthorizationStatusNotDetermined;
        c.grantOnRequest = NO;

        CHECK(post_note("m1", "T", "B", NULL) == BLOOD_DESKTOP_OK, "mode m1");
        pump_main_until(^BOOL { return c.status == UNAuthorizationStatusDenied && c.requestAuthCalls == 1; },
                        2.0, "mode denial");
        CHECK(dispatch_group_wait(c.bgGroup, dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_SEC)) == 0,
              "mode denial bg callbacks");
        drain_main_queue();
        drain_main_queue();
        CHECK(c.deliveredIds.count == 0, "mode denial delivered 0");

        c.status = UNAuthorizationStatusAuthorized;
        CHECK(post_note("m2", "T", "B", NULL) == BLOOD_DESKTOP_OK, "mode m2");
        pump_main_until(^BOOL { return c.deliveredIds.count == 1; }, 2.0, "mode restore");
        CHECK([c.deliveredIds[0] isEqualToString:@"m2"], "mode restore delivered m2");
    }

    /* Exceptions in getSettings, requestAuth, and addRequest must not crash or wedge. */
    FakeNotifCenter *c = setup_bundled();
    c.throwOnGetSettings = YES;
    CHECK(post_note("x1", "T", "B", NULL) == BLOOD_DESKTOP_ERR_FAILED, "getSettings throw returns FAILED");
    c.throwOnGetSettings = NO;

    c.status = UNAuthorizationStatusNotDetermined;
    c.throwOnRequestAuth = YES;
    CHECK(post_note("x2", "T", "B", NULL) == BLOOD_DESKTOP_OK, "x2 queued");
    [c completeSettings];
    drain_main_queue();
    c.throwOnRequestAuth = NO;
    CHECK(c.deliveredIds.count == 0, "x2 dropped after requestAuth throw");

    c.status = UNAuthorizationStatusAuthorized;
    c.throwOnAddRequest = YES;
    CHECK(post_note("x3", "T", "B", NULL) == BLOOD_DESKTOP_OK, "x3 queued");
    [c completeSettings];
    drain_main_queue();
    c.throwOnAddRequest = NO;

    CHECK(post_note("x4", "T", "B", NULL) == BLOOD_DESKTOP_OK, "x4 queued after recovery");
    [c completeSettings];
    drain_main_queue();
    CHECK(c.deliveredIds.count == 1 && [c.deliveredIds[0] isEqualToString:@"x4"], "recovered cleanly");
}

static void test_off_main_poll_sync_and_cold_start_click(void) {
    /* 1. Off-main poll with no NSApp fails fast with ERR_NO_APP without pumping main queue. */
    FakeNotifCenter *c = setup_bundled();
    blood_ui_desktop_test_set_has_app(0);
    __block int32_t noAppRc = BLOOD_DESKTOP_OK;
    __block NSString *noAppId = nil;
    dispatch_semaphore_t noAppDone = dispatch_semaphore_create(0);
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{
        noAppId = poll_click_string(&noAppRc);
        dispatch_semaphore_signal(noAppDone);
    });
    long waited = dispatch_semaphore_wait(noAppDone, dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_SEC));
    CHECK(waited == 0, "off-main poll without NSApp must not block");
    CHECK(noAppRc == BLOOD_DESKTOP_ERR_NO_APP && noAppId == nil, "off-main poll without NSApp returns NO_APP");
    CHECK(c.delegate == nil, "delegate still nil when NSApp absent");

    /* 2. Two concurrent off-main polls with NSApp block until main queue installs delegate,
     *    observe delegate attached before returning, and capture a cold-start click. */
    c = setup_bundled();
    blood_ui_desktop_test_set_has_app(1);
    c.coldStartClickId = @"cold-launch-42";

    __block _Atomic bool started0 = false;
    __block _Atomic bool started1 = false;
    __block _Atomic bool done0 = false;
    __block _Atomic bool done1 = false;
    __block _Atomic bool sawDel0 = false;
    __block _Atomic bool sawDel1 = false;
    __block int32_t rc0 = -999;
    __block int32_t rc1 = -999;
    __block NSString *id0 = nil;
    __block NSString *id1 = nil;

    dispatch_async(dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{
        atomic_store_explicit(&started0, true, memory_order_release);
        id0 = poll_click_string(&rc0);
        atomic_store_explicit(&sawDel0, [c hasDelegateAtomic] ? true : false, memory_order_release);
        atomic_store_explicit(&done0, true, memory_order_release);
    });
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{
        atomic_store_explicit(&started1, true, memory_order_release);
        id1 = poll_click_string(&rc1);
        atomic_store_explicit(&sawDel1, [c hasDelegateAtomic] ? true : false, memory_order_release);
        atomic_store_explicit(&done1, true, memory_order_release);
    });

    /* Wait for both workers to enter, then pause briefly WITHOUT pumping the main run loop. */
    NSDate *startDeadline = [NSDate dateWithTimeIntervalSinceNow:2.0];
    while (!atomic_load_explicit(&started0, memory_order_acquire) ||
           !atomic_load_explicit(&started1, memory_order_acquire)) {
        CHECK([startDeadline timeIntervalSinceNow] > 0.0, "timed out waiting for poll workers to start");
        usleep(1000);
    }
    usleep(15000);
    CHECK(!atomic_load_explicit(&done0, memory_order_acquire), "worker 0 must wait for delegate install");
    CHECK(!atomic_load_explicit(&done1, memory_order_acquire), "worker 1 must wait for delegate install");
    CHECK(c.delegate == nil, "delegate not installed before main loop pumps");

    pump_main_until(^BOOL {
        return atomic_load_explicit(&done0, memory_order_acquire) &&
               atomic_load_explicit(&done1, memory_order_acquire);
    }, 2.0, "concurrent off-main polls");

    CHECK(rc0 == BLOOD_DESKTOP_OK && rc1 == BLOOD_DESKTOP_OK, "both polls succeeded");
    CHECK(atomic_load_explicit(&sawDel0, memory_order_acquire), "worker 0 saw installed delegate");
    CHECK(atomic_load_explicit(&sawDel1, memory_order_acquire), "worker 1 saw installed delegate");
    CHECK(c.delegate != nil && c.setDelegateCalls == 1, "delegate installed exactly once");
    CHECK(c.coldStartCompletions == 1, "cold-start completionHandler invoked");
    BOOL got0 = [id0 isEqualToString:@"cold-launch-42"] && id1 == nil;
    BOOL got1 = [id1 isEqualToString:@"cold-launch-42"] && id0 == nil;
    CHECK(got0 || got1, "exactly one worker received the cold-start click");

    /* 3. Once installed, off-main poll reads the queue without synchronizing with the main queue. */
    [c simulateClick:@"warm-click" action:UNNotificationDefaultActionIdentifier];
    CHECK(c.clickCompletions == 1, "warm click completionHandler invoked");
    __block int32_t warmRc = -999;
    __block NSString *warmId = nil;
    dispatch_semaphore_t warmDone = dispatch_semaphore_create(0);
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{
        warmId = poll_click_string(&warmRc);
        dispatch_semaphore_signal(warmDone);
    });
    waited = dispatch_semaphore_wait(warmDone, dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_SEC));
    CHECK(waited == 0, "post-install off-main poll must not require main queue");
    CHECK(warmRc == BLOOD_DESKTOP_OK && [warmId isEqualToString:@"warm-click"], "warm click received");
}

static void test_delegate_replacement_refusal_and_click_fifo(void) {
    /* Exclusive delegate replacement. */
    FakeNotifCenter *c = setup_bundled();
    DummyPriorDelegate *prior = [[DummyPriorDelegate alloc] init];
    c.delegate = prior;
    int32_t rc = 0;
    CHECK(poll_click_string(&rc) == nil && rc == BLOOD_DESKTOP_OK, "on-main poll attaches delegate");
    CHECK(c.delegate != nil && c.delegate != prior, "prior delegate replaced");

    /* Dismiss action ignored; regular clicks follow FIFO and cap 64 drop-oldest. */
    [c simulateClick:@"dismissed" action:UNNotificationDismissActionIdentifier];
    CHECK(poll_click_string(&rc) == nil && rc == BLOOD_DESKTOP_OK, "dismiss action ignored");
    for (int i = 0; i < (int)BLOOD_DESKTOP_NOTIF_CLICK_CAP + 2; i++) {
        [c simulateClick:[NSString stringWithFormat:@"c%d", i]
                  action:UNNotificationDefaultActionIdentifier];
    }
    for (int i = 2; i < (int)BLOOD_DESKTOP_NOTIF_CLICK_CAP + 2; i++) {
        NSString *got = poll_click_string(&rc);
        CHECK(rc == BLOOD_DESKTOP_OK, "fifo poll ok");
        NSString *expected = [NSString stringWithFormat:@"c%d", i];
        CHECK([got isEqualToString:expected], "fifo order and drop-oldest");
    }
    CHECK(poll_click_string(&rc) == nil && rc == BLOOD_DESKTOP_OK, "fifo drained");

    /* Delegate refusal returns ERR_FAILED on-main and off-main. */
    c = setup_bundled();
    c.rejectDelegate = YES;
    blood_ui_desktop_test_set_has_app(1);
    CHECK(poll_click_string(&rc) == nil && rc == BLOOD_DESKTOP_ERR_FAILED, "refused delegate on-main");

    __block _Atomic bool refDone = false;
    __block int32_t refRc = 0;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{
        (void)poll_click_string(&refRc);
        atomic_store_explicit(&refDone, true, memory_order_release);
    });
    pump_main_until(^BOOL { return atomic_load_explicit(&refDone, memory_order_acquire); }, 2.0, "refused off-main");
    CHECK(refRc == BLOOD_DESKTOP_ERR_FAILED, "refused delegate off-main");

    /* setDelegate throwing returns ERR_FAILED without crashing. */
    c = setup_bundled();
    c.throwOnSetDelegate = YES;
    CHECK(poll_click_string(&rc) == nil && rc == BLOOD_DESKTOP_ERR_FAILED, "setDelegate throw on-main");
    c.throwOnSetDelegate = NO;
    CHECK(poll_click_string(&rc) == nil && rc == BLOOD_DESKTOP_OK, "setDelegate recovers");

    /* Off-main notify validates and queues asynchronously. */
    c = setup_bundled();
    c.status = UNAuthorizationStatusAuthorized;
    c.settingsMode = FAKE_DELIVERY_BG_ASYNC;
    __block _Atomic bool notifyDone = false;
    __block int32_t notifyRc = -999;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{
        notifyRc = post_note("bg1", "BG", "Body", NULL);
        atomic_store_explicit(&notifyDone, true, memory_order_release);
    });
    pump_main_until(^BOOL {
        return atomic_load_explicit(&notifyDone, memory_order_acquire) && c.deliveredIds.count == 1;
    }, 2.0, "off-main notify");
    CHECK(notifyRc == BLOOD_DESKTOP_OK && [c.deliveredIds[0] isEqualToString:@"bg1"], "off-main notify delivered");
}

static void test_off_main_poll_bounded_timeout_and_coalesced_retry(void) {
    FakeNotifCenter *c = setup_bundled();
    blood_ui_desktop_test_set_has_app(1);
    blood_ui_desktop_test_set_delegate_install_timeout_ns(50 * (int64_t)NSEC_PER_MSEC);

    /* Main thread blocks joining the worker without pumping the main queue (deadlock repro). */
    __block int32_t rc = BLOOD_DESKTOP_OK;
    __block NSString *ident = nil;
    dispatch_semaphore_t done = dispatch_semaphore_create(0);
    uint64_t t0 = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{
        ident = poll_click_string(&rc);
        dispatch_semaphore_signal(done);
    });
    long waited = dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_SEC));
    double elapsed = (double)(clock_gettime_nsec_np(CLOCK_UPTIME_RAW) - t0) / (double)NSEC_PER_SEC;
    CHECK(waited == 0, "off-main poll must return after bounded timeout without deadlock");
    CHECK(rc == BLOOD_DESKTOP_ERR_FAILED && ident == nil, "timed-out cold poll returns ERR_FAILED");
    CHECK(elapsed >= 0.02, "timeout must wait near the configured 50 ms bound");
    CHECK(elapsed < 1.5, "timeout must stay bounded");
    CHECK(c.delegate == nil, "delegate remains uninstalled while main queue is unpumped");
    CHECK(blood_ui_desktop_test_delegate_install_dispatches() == 1u, "exactly one install dispatched");

    /* Repeated retries against the still-unpumped main queue coalesce onto the single queued block. */
    blood_ui_desktop_test_set_delegate_install_timeout_ns(0);
    dispatch_semaphore_t loopDone = dispatch_semaphore_create(0);
    __block int failedCount = 0;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{
        for (int i = 0; i < 50; i++) {
            int32_t r = BLOOD_DESKTOP_OK;
            if (poll_click_string(&r) == nil && r == BLOOD_DESKTOP_ERR_FAILED) {
                failedCount += 1;
            }
        }
        dispatch_semaphore_signal(loopDone);
    });
    CHECK(dispatch_semaphore_wait(loopDone, dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_SEC)) == 0,
          "retry loop must finish");
    CHECK(failedCount == 50, "all retries failed while main queue unpumped");
    CHECK(c.delegate == nil, "delegate still nil before pumping");
    CHECK(blood_ui_desktop_test_delegate_install_dispatches() == 1u, "retries must not flood main queue");

    /* Once the main queue pumps, the single queued install completes idempotently. */
    drain_main_queue();
    CHECK(c.delegate != nil && c.setDelegateCalls == 1, "single queued install attached delegate");

    /* Subsequent off-main poll takes the fast path and returns OK without pumping or dispatching. */
    dispatch_semaphore_t okDone = dispatch_semaphore_create(0);
    __block int32_t okRc = -999;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{
        (void)poll_click_string(&okRc);
        dispatch_semaphore_signal(okDone);
    });
    CHECK(dispatch_semaphore_wait(okDone, dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_SEC)) == 0,
          "post-install off-main poll must not block");
    CHECK(okRc == BLOOD_DESKTOP_OK, "post-install off-main poll returns OK");
    CHECK(blood_ui_desktop_test_delegate_install_dispatches() == 1u, "no extra dispatch after install");

    /* A stale queued install block drained after test_reset must be a safe no-op. */
    c = setup_bundled();
    blood_ui_desktop_test_set_has_app(1);
    blood_ui_desktop_test_set_delegate_install_timeout_ns(0);
    dispatch_semaphore_t staleDone = dispatch_semaphore_create(0);
    __block int32_t staleRc = 0;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{
        (void)poll_click_string(&staleRc);
        dispatch_semaphore_signal(staleDone);
    });
    CHECK(dispatch_semaphore_wait(staleDone, dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_SEC)) == 0,
          "stale timeout poll returned");
    CHECK(staleRc == BLOOD_DESKTOP_ERR_FAILED, "stale timeout poll returns ERR_FAILED");
    CHECK(blood_ui_desktop_test_delegate_install_dispatches() == 1u, "stale timeout dispatched once");
    FakeNotifCenter *c2 = setup_bundled();
    drain_main_queue();
    CHECK(c.delegate == nil && c2.delegate == nil && c2.setDelegateCalls == 0,
          "stale queued install ignored after reset");
}

static void test_warm_to_failed_clears_installed_flag(void) {
    /* 1. Center becomes nil after a prior successful install. */
    FakeNotifCenter *c = setup_bundled();
    blood_ui_desktop_test_set_has_app(1);
    int32_t rc = 0;
    CHECK(poll_click_string(&rc) == nil && rc == BLOOD_DESKTOP_OK, "warm install succeeded");
    CHECK(c.delegate != nil, "delegate attached");

    blood_ui_desktop_test_set_notification_center(nil);
    CHECK(poll_click_string(&rc) == nil && rc == BLOOD_DESKTOP_ERR_FAILED, "on-main poll fails when center nil");

    __block _Atomic bool done = false;
    __block int32_t offRc = BLOOD_DESKTOP_OK;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{
        (void)poll_click_string(&offRc);
        atomic_store_explicit(&done, true, memory_order_release);
    });
    pump_main_until(^BOOL { return atomic_load_explicit(&done, memory_order_acquire); }, 2.0, "warm-to-nil off-main");
    CHECK(offRc == BLOOD_DESKTOP_ERR_FAILED, "off-main poll must not return stale OK after nil center");

    /* 2. center.delegate getter throws after a prior successful install. */
    c = setup_bundled();
    CHECK(poll_click_string(&rc) == nil && rc == BLOOD_DESKTOP_OK, "warm install 2 succeeded");
    c.throwOnGetDelegate = YES;
    CHECK(poll_click_string(&rc) == nil && rc == BLOOD_DESKTOP_ERR_FAILED, "on-main poll fails on getter throw");
    blood_ui_desktop_test_set_has_app(0);
    dispatch_semaphore_t noAppDone = dispatch_semaphore_create(0);
    __block int32_t noAppRc = BLOOD_DESKTOP_OK;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{
        (void)poll_click_string(&noAppRc);
        dispatch_semaphore_signal(noAppDone);
    });
    CHECK(dispatch_semaphore_wait(noAppDone, dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_SEC)) == 0,
          "off-main no-app poll returned");
    CHECK(noAppRc == BLOOD_DESKTOP_ERR_NO_APP, "installed flag cleared on getter throw");
    c.throwOnGetDelegate = NO;

    /* 3. notify(), deliver(), and NotDetermined callback clear installed flag on nil center. */
    c = setup_bundled();
    CHECK(poll_click_string(&rc) == nil && rc == BLOOD_DESKTOP_OK, "warm install 3 succeeded");
    blood_ui_desktop_test_set_notification_center(nil);
    CHECK(post_note("wn1", "T", "B", NULL) == BLOOD_DESKTOP_ERR_FAILED, "notify fails on nil center");
    blood_ui_desktop_test_set_has_app(0);
    CHECK(off_main_poll_rc_no_pump() == BLOOD_DESKTOP_ERR_NO_APP, "notify nil cleared installed flag");

    c = setup_bundled();
    c.status = UNAuthorizationStatusAuthorized;
    CHECK(post_note("wn2", "T", "B", NULL) == BLOOD_DESKTOP_OK, "wn2 queued");
    blood_ui_desktop_test_set_notification_center(nil);
    [c completeSettings];
    drain_main_queue();
    blood_ui_desktop_test_set_has_app(0);
    CHECK(off_main_poll_rc_no_pump() == BLOOD_DESKTOP_ERR_NO_APP, "deliver nil cleared installed flag");

    c = setup_bundled();
    c.status = UNAuthorizationStatusNotDetermined;
    CHECK(post_note("wn3", "T", "B", NULL) == BLOOD_DESKTOP_OK, "wn3 queued");
    blood_ui_desktop_test_set_notification_center(nil);
    [c completeSettings];
    drain_main_queue();
    blood_ui_desktop_test_set_has_app(0);
    CHECK(off_main_poll_rc_no_pump() == BLOOD_DESKTOP_ERR_NO_APP, "NotDetermined nil cleared installed flag");

    /* 4. center.delegate cleared + getter throws during main-thread notify must clear installed flag
     * so a subsequent worker poll does not return stale OK without reinstalling the delegate. */
    c = setup_bundled();
    blood_ui_desktop_test_set_has_app(1);
    CHECK(poll_click_string(&rc) == nil && rc == BLOOD_DESKTOP_OK, "warm install 4 succeeded");
    c.delegate = nil;
    c.throwOnGetDelegate = YES;
    CHECK(post_note("wn4", "T", "B", NULL) == BLOOD_DESKTOP_ERR_FAILED, "notify fails on getter throw");
    c.throwOnGetDelegate = NO;
    __block _Atomic bool done4 = false;
    __block int32_t offRc4 = BLOOD_DESKTOP_ERR_FAILED;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{
        (void)poll_click_string(&offRc4);
        atomic_store_explicit(&done4, true, memory_order_release);
    });
    pump_main_until(^BOOL { return atomic_load_explicit(&done4, memory_order_acquire); }, 2.0, "worker reinstall after notify throw");
    CHECK(offRc4 == BLOOD_DESKTOP_OK, "worker poll succeeds after reinstalling delegate");
    CHECK(c.delegate != nil, "delegate reinstalled by worker poll after notify getter throw");
}

static void test_reveal_file_and_dismiss_notification(void) {
    blood_ui_desktop_test_reset();
    NSMutableArray<NSString *> *revealed = [NSMutableArray array];
    __block BOOL throwOnReveal = NO;
    blood_ui_desktop_test_set_file_revealer(^(NSURL * _Nonnull url) {
        CHECK([NSThread isMainThread], "file revealer must run on main thread");
        CHECK(url.isFileURL, "file revealer must receive a file URL");
        if (throwOnReveal) {
            @throw [NSException exceptionWithName:@"FakeRevealError" reason:@"boom" userInfo:nil];
        }
        [revealed addObject:url.path];
    });

    /* Reveal validation (rejected before checking NSApp). */
    const uint8_t nulPath[] = { '/', 't', 0u, 'a' };
    const uint8_t badUtf8[] = { '/', 0xffu };
    CHECK(blood_ui_desktop_reveal_file((const uint8_t *)"", 0) == BLOOD_DESKTOP_ERR_INVALID_ARG, "reveal empty");
    CHECK(blood_ui_desktop_reveal_file(NULL, 0) == BLOOD_DESKTOP_ERR_INVALID_ARG, "reveal NULL 0");
    CHECK(blood_ui_desktop_reveal_file(NULL, 4) == BLOOD_DESKTOP_ERR_INVALID_ARG, "reveal NULL nonzero");
    CHECK(blood_ui_desktop_reveal_file(nulPath, sizeof(nulPath)) == BLOOD_DESKTOP_ERR_INVALID_ARG, "reveal NUL");
    CHECK(blood_ui_desktop_reveal_file(badUtf8, sizeof(badUtf8)) == BLOOD_DESKTOP_ERR_INVALID_ARG, "reveal bad UTF-8");
    CHECK(blood_ui_desktop_reveal_file((const uint8_t *)"/a", BLOOD_DESKTOP_MAX_INPUT_BYTES + 1u) == BLOOD_DESKTOP_ERR_INVALID_ARG, "reveal over cap");
    CHECK(blood_ui_desktop_reveal_file((const uint8_t *)"rel/path", 8) == BLOOD_DESKTOP_ERR_INVALID_ARG, "reveal relative");
    CHECK(blood_ui_desktop_reveal_file((const uint8_t *)"C:\\foo", 6) == BLOOD_DESKTOP_ERR_INVALID_ARG, "reveal windows path");
    CHECK(blood_ui_desktop_reveal_file((const uint8_t *)"\\foo", 4) == BLOOD_DESKTOP_ERR_INVALID_ARG, "reveal backslash");

    /* Headless NO_APP on both main and background threads. */
    CHECK(blood_ui_desktop_reveal_file((const uint8_t *)"/tmp", 4) == BLOOD_DESKTOP_ERR_NO_APP, "reveal main NO_APP");
    __block int32_t bgNoApp = 0;
    dispatch_semaphore_t semNoApp = dispatch_semaphore_create(0);
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{
        bgNoApp = blood_ui_desktop_reveal_file((const uint8_t *)"/tmp", 4);
        dispatch_semaphore_signal(semNoApp);
    });
    CHECK(dispatch_semaphore_wait(semNoApp, dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_SEC)) == 0, "bg reveal NO_APP returned");
    CHECK(bgNoApp == BLOOD_DESKTOP_ERR_NO_APP, "reveal bg NO_APP");
    CHECK(revealed.count == 0, "rejected/headless reveal must not invoke revealer");

    /* With active app: missing fails, existing succeeds, throwing fails, off-main dispatches to main. */
    blood_ui_desktop_test_set_has_app(1);
    const char *missing = "/nonexistent-blood-ui-desktop-reveal-test-path";
    CHECK(blood_ui_desktop_reveal_file((const uint8_t *)missing, strlen(missing)) == BLOOD_DESKTOP_ERR_FAILED, "reveal missing");
    CHECK(revealed.count == 0, "missing path must not invoke revealer");

    char tmpl[] = "/tmp/blood_desktop_reveal_XXXXXX";
    int fd = mkstemp(tmpl);
    CHECK(fd >= 0, "mkstemp succeeded");
    close(fd);
    NSString *tmpStr = [NSString stringWithUTF8String:tmpl];

    CHECK(blood_ui_desktop_reveal_file((const uint8_t *)tmpl, strlen(tmpl)) == BLOOD_DESKTOP_OK, "reveal existing");
    CHECK(revealed.count == 1 && [revealed[0] isEqualToString:tmpStr], "reveal passed exact path");

    throwOnReveal = YES;
    CHECK(blood_ui_desktop_reveal_file((const uint8_t *)tmpl, strlen(tmpl)) == BLOOD_DESKTOP_ERR_FAILED, "reveal throw");
    throwOnReveal = NO;

    [revealed removeAllObjects];
    __block int32_t bgReveal = -999;
    dispatch_semaphore_t semRev = dispatch_semaphore_create(0);
    const char *tmpPath = tmpl;
    size_t tmpLen = strlen(tmpl);
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{
        bgReveal = blood_ui_desktop_reveal_file((const uint8_t *)tmpPath, tmpLen);
        dispatch_semaphore_signal(semRev);
    });
    CHECK(dispatch_semaphore_wait(semRev, dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_SEC)) == 0, "bg reveal returned");
    CHECK(bgReveal == BLOOD_DESKTOP_OK, "bg reveal OK once queued");
    drain_main_queue();
    CHECK(revealed.count == 1 && [revealed[0] isEqualToString:tmpStr], "bg reveal ran on main");
    unlink(tmpl);

    /* Dismiss notification validation and bundle/center guards. */
    blood_ui_desktop_test_reset();
    CHECK(blood_ui_desktop_dismiss_notification((const uint8_t *)"", 0) == BLOOD_DESKTOP_ERR_INVALID_ARG, "dismiss empty");
    CHECK(blood_ui_desktop_dismiss_notification(NULL, 0) == BLOOD_DESKTOP_ERR_INVALID_ARG, "dismiss NULL 0");
    CHECK(blood_ui_desktop_dismiss_notification(NULL, 2) == BLOOD_DESKTOP_ERR_INVALID_ARG, "dismiss NULL nonzero");
    CHECK(blood_ui_desktop_dismiss_notification(nulPath, sizeof(nulPath)) == BLOOD_DESKTOP_ERR_INVALID_ARG, "dismiss NUL");
    CHECK(blood_ui_desktop_dismiss_notification(badUtf8, sizeof(badUtf8)) == BLOOD_DESKTOP_ERR_INVALID_ARG, "dismiss bad UTF-8");
    CHECK(blood_ui_desktop_dismiss_notification((const uint8_t *)"a", BLOOD_DESKTOP_MAX_INPUT_BYTES + 1u) == BLOOD_DESKTOP_ERR_INVALID_ARG, "dismiss over cap");
    CHECK(blood_ui_desktop_dismiss_notification((const uint8_t *)"d1", 2) == BLOOD_DESKTOP_ERR_NO_BUNDLE, "dismiss unbundled");

    blood_ui_desktop_test_set_has_bundle(1);
    blood_ui_desktop_test_set_notification_center(nil);
    CHECK(blood_ui_desktop_dismiss_notification((const uint8_t *)"d1", 2) == BLOOD_DESKTOP_ERR_FAILED, "dismiss nil center");

    /* Pending queue filtering + UNUserNotificationCenter removal. */
    FakeNotifCenter *c = setup_bundled();
    c.status = UNAuthorizationStatusAuthorized;
    CHECK(post_note("d1", "T1", "B1", NULL) == BLOOD_DESKTOP_OK, "post d1 first");
    CHECK(post_note("d2", "T2", "B2", NULL) == BLOOD_DESKTOP_OK, "post d2");
    CHECK(post_note("d1", "T1b", "B1b", NULL) == BLOOD_DESKTOP_OK, "post d1 dup");
    CHECK(blood_ui_desktop_dismiss_notification((const uint8_t *)"d1", 2) == BLOOD_DESKTOP_OK, "dismiss d1");
    [c completeSettings];
    drain_main_queue();
    CHECK(c.deliveredIds.count == 1 && [c.deliveredIds[0] isEqualToString:@"d2"], "only d2 delivered after dismissing d1");
    CHECK([c.removedPendingIds isEqualToArray:@[@"d1"]], "removedPendingIds has d1");
    CHECK([c.removedDeliveredIds isEqualToArray:@[@"d1"]], "removedDeliveredIds has d1");

    /* Dismiss already-delivered id and verify throw still filters pending queue. */
    CHECK(blood_ui_desktop_dismiss_notification((const uint8_t *)"d2", 2) == BLOOD_DESKTOP_OK, "dismiss d2");
    CHECK(([c.removedDeliveredIds isEqualToArray:@[@"d1", @"d2"]]), "removedDeliveredIds has d1 and d2");

    CHECK(post_note("d3", "T3", "B3", NULL) == BLOOD_DESKTOP_OK, "post d3");
    c.throwOnRemove = YES;
    CHECK(blood_ui_desktop_dismiss_notification((const uint8_t *)"d3", 2) == BLOOD_DESKTOP_ERR_FAILED, "dismiss throw");
    c.throwOnRemove = NO;
    [c completeSettings];
    drain_main_queue();
    CHECK(c.deliveredIds.count == 1, "d3 filtered out before throw");

    /* Dismissing all queued notifications during NotDetermined check skips auth prompt. */
    FakeNotifCenter *c2 = setup_bundled();
    c2.status = UNAuthorizationStatusNotDetermined;
    c2.grantOnRequest = YES;
    CHECK(post_note("only", "T", "B", NULL) == BLOOD_DESKTOP_OK, "post only while NotDetermined");
    CHECK(c2.settingsCalls == 1 && c2.requestAuthCalls == 0, "only started settings check");
    CHECK(blood_ui_desktop_dismiss_notification((const uint8_t *)"only", 4) == BLOOD_DESKTOP_OK, "dismiss only");
    [c2 completeSettings];
    drain_main_queue();
    CHECK(c2.requestAuthCalls == 0, "dismissing all queued notifications skips auth prompt");
    CHECK(c2.deliveredIds.count == 0, "no notification delivered after dismiss");
    CHECK(post_note("after", "T2", "B2", NULL) == BLOOD_DESKTOP_OK, "post after skipped prompt");
    CHECK(c2.settingsCalls == 2 && c2.requestAuthCalls == 0, "subsequent notify starts fresh settings check");
    [c2 completeSettings];
    drain_main_queue();
    CHECK(c2.requestAuthCalls == 1, "subsequent notify prompts when NotDetermined");
    [c2 completeAuth];
    drain_main_queue();
    CHECK(c2.deliveredIds.count == 1 && [c2.deliveredIds[0] isEqualToString:@"after"], "subsequent notify delivered");

    c = setup_bundled();
    c.status = UNAuthorizationStatusAuthorized;

    /* Off-main dismiss dispatches to main queue. */
    __block int32_t bgDismiss = -999;
    dispatch_semaphore_t semDis = dispatch_semaphore_create(0);
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{
        bgDismiss = blood_ui_desktop_dismiss_notification((const uint8_t *)"d4", 2);
        dispatch_semaphore_signal(semDis);
    });
    CHECK(dispatch_semaphore_wait(semDis, dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_SEC)) == 0, "bg dismiss returned");
    CHECK(bgDismiss == BLOOD_DESKTOP_OK, "bg dismiss OK once queued");
    drain_main_queue();
    CHECK([c.removedPendingIds.lastObject isEqualToString:@"d4"], "bg dismiss removed pending on main");
    CHECK([c.removedDeliveredIds.lastObject isEqualToString:@"d4"], "bg dismiss removed delivered on main");
}

int main(void) {
    @autoreleasepool {
        test_bundle_guard_and_nil_center();
        test_reveal_file_and_dismiss_notification();
        test_denial_recheck_restore_revoke_and_reset();
        test_duplicate_callbacks_errors_and_nil_settings();
        test_pending_queue_coalescing_and_cap();
        test_callback_threading_modes_and_exceptions();
        test_off_main_poll_sync_and_cold_start_click();
        test_off_main_poll_bounded_timeout_and_coalesced_retry();
        test_warm_to_failed_clears_installed_flag();
        test_delegate_replacement_refusal_and_click_fifo();
        test_result_slots_exhaustion_and_copy_errors();
        test_clipboard_files_and_png();
        test_shared_url_vectors_and_opener();
        test_dialogs_badge_and_shared_extension_vectors();
        blood_ui_desktop_test_reset();
    }
    printf("desktop_mac_tests=ok\n");
    return 0;
}
