/* macOS desktop integration for `pkg/ui_desktop` (ARC only):
 * - Modal NSOpenPanel / NSSavePanel
 * - NSApp.dockTile.badgeLabel
 * - NSWorkspace openURL: with strict https/http/mailto scheme validation
 * - UNUserNotificationCenter guarded against missing .app bundle identifiers, plus click FIFO
 * - NSPasteboard file-URL and PNG/TIFF->PNG read/write
 * Note: window-level file drop (NSDraggingDestination) is wired on pkg/ui's NSWindow, not here.
 */
#include "../desktop_abi.h"

#import <AppKit/AppKit.h>
#import <Foundation/Foundation.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#import <UserNotifications/UserNotifications.h>
#import <pthread.h>
#import <stdatomic.h>
#import <stdbool.h>
#import <stddef.h>
#import <stdint.h>
#import <stdlib.h>
#import <string.h>

#if !__has_feature(objc_arc)
#error "pkg/ui_desktop/mac/desktop_mac.m must be compiled with -fobjc-arc"
#endif

#ifdef BLOOD_UI_DESKTOP_TESTING
#include "desktop_mac_test_hooks.h"
static bool g_test_use_notif_center = false;
static id g_test_notif_center = nil;
static _Atomic int g_test_has_bundle = -1;
static _Atomic int g_test_has_app = -1;
static _Atomic int64_t g_test_install_timeout_ns = -1;
static _Atomic uint64_t g_test_install_dispatches = 0;
static _Atomic uint64_t g_test_install_epoch = 0;
static bool g_test_use_pasteboard = false;
static id g_test_pasteboard = nil;
static BOOL (^g_test_url_opener)(NSURL *url) = nil;
static void (^g_test_file_revealer)(NSURL *url) = nil;
#endif

static bool desktop_copy_utf8(
    const uint8_t *ptr,
    uint64_t len,
    bool empty_as_string,
    uint64_t max_len,
    NSString * __strong *out
) {
    *out = nil;
    if (len == 0) {
        if (empty_as_string) {
            *out = @"";
        }
        return true;
    }
    if (ptr == NULL) return false;
    if (len > (uint64_t)SIZE_MAX || len > (uint64_t)NSUIntegerMax || len > max_len) {
        return false;
    }
    size_t n = (size_t)len;
    if (memchr(ptr, 0, n) != NULL) return false;
    NSString *s = [[NSString alloc] initWithBytes:ptr length:(NSUInteger)n encoding:NSUTF8StringEncoding];
    if (s == nil) return false;
    *out = s;
    return true;
}

static bool desktop_parse_extensions(
    const uint8_t *ptr,
    uint64_t len,
    NSArray<UTType *> * __strong *out
) {
    *out = nil;
    if (len == 0) return true;
    if (ptr == NULL) return false;
    if (len > (uint64_t)SIZE_MAX || len > (uint64_t)NSUIntegerMax || len > BLOOD_DESKTOP_MAX_INPUT_BYTES) {
        return false;
    }
    size_t n = (size_t)len;
    if (memchr(ptr, 0, n) != NULL) return false;
    NSMutableArray<UTType *> *types = [NSMutableArray array];
    size_t start = 0;
    while (start <= n) {
        size_t end = start;
        while (end < n && ptr[end] != (uint8_t)'\n') {
            end++;
        }
        size_t seg_len = end - start;
        if (seg_len == 0) return false;
        for (size_t i = start; i < end; i++) {
            uint8_t b = ptr[i];
            if (b <= 0x20u || b == 0x7fu || b == (uint8_t)'.' || b == (uint8_t)'/' || b == (uint8_t)'\\') {
                return false;
            }
        }
        NSString *ext = [[NSString alloc] initWithBytes:(ptr + start)
                                                 length:(NSUInteger)seg_len
                                               encoding:NSUTF8StringEncoding];
        if (ext == nil) return false;
        UTType *ut = [UTType typeWithFilenameExtension:ext];
        if (ut == nil) return false;
        [types addObject:ut];
        if (end == n) break;
        start = end + 1;
    }
    *out = [types copy];
    return true;
}

static bool desktop_append_file_url_path(NSMutableData *encoded, NSURL *url) {
    if (url == nil || !url.isFileURL) return false;
    NSString *path = url.path;
    if (path == nil || path.length == 0) return false;
    NSData *d = [path dataUsingEncoding:NSUTF8StringEncoding];
    if (d == nil || d.length == 0 || memchr(d.bytes, 0, d.length) != NULL) return false;
    uint64_t dlen = (uint64_t)d.length;
    if (dlen > BLOOD_DESKTOP_MAX_INPUT_BYTES) return false;
    size_t sep = (encoded.length > 0) ? 1u : 0u;
    if (dlen > BLOOD_DESKTOP_MAX_RESULT_BYTES ||
        (uint64_t)sep > BLOOD_DESKTOP_MAX_RESULT_BYTES - dlen ||
        (uint64_t)encoded.length > BLOOD_DESKTOP_MAX_RESULT_BYTES - dlen - (uint64_t)sep) {
        return false;
    }
    if (sep > 0) {
        const uint8_t nul = 0u;
        [encoded appendBytes:&nul length:1];
    }
    [encoded appendData:d];
    return true;
}

static bool desktop_parse_nul_file_urls(
    const uint8_t *ptr,
    uint64_t len,
    NSArray<NSURL *> * __strong *out
) {
    *out = nil;
    if (ptr == NULL || len == 0) return false;
    if (len > (uint64_t)SIZE_MAX || len > (uint64_t)NSUIntegerMax || len > BLOOD_DESKTOP_MAX_RESULT_BYTES) {
        return false;
    }
    size_t n = (size_t)len;
    NSMutableArray<NSURL *> *urls = [NSMutableArray array];
    size_t start = 0;
    while (start <= n) {
        const uint8_t *nul = (start < n) ? (const uint8_t *)memchr(ptr + start, 0, n - start) : NULL;
        size_t end = (nul != NULL) ? (size_t)(nul - ptr) : n;
        size_t seg_len = end - start;
        if (seg_len == 0 || (uint64_t)seg_len > BLOOD_DESKTOP_MAX_INPUT_BYTES) {
            return false;
        }
        NSString *path = [[NSString alloc] initWithBytes:(ptr + start)
                                                  length:(NSUInteger)seg_len
                                                encoding:NSUTF8StringEncoding];
        if (path == nil || path.length == 0) return false;
        NSURL *url = [NSURL fileURLWithPath:path];
        if (url == nil) return false;
        [urls addObject:url];
        if (end == n) break;
        start = end + 1;
    }
    if (urls.count == 0) return false;
    *out = [urls copy];
    return true;
}

static bool desktop_can_use_notifications(void) {
#ifdef BLOOD_UI_DESKTOP_TESTING
    int override = atomic_load_explicit(&g_test_has_bundle, memory_order_acquire);
    if (override >= 0) return override != 0;
#endif
    NSBundle *bundle = [NSBundle mainBundle];
    if (bundle == nil || bundle.bundleIdentifier.length == 0) return false;
    NSString *ext = bundle.bundleURL.pathExtension;
    if (ext == nil || ext.length == 0) return false;
    return [ext caseInsensitiveCompare:@"app"] == NSOrderedSame;
}

static bool desktop_has_app(void) {
#ifdef BLOOD_UI_DESKTOP_TESTING
    int override = atomic_load_explicit(&g_test_has_app, memory_order_acquire);
    if (override >= 0) return override != 0;
#endif
    return NSApp != nil;
}

/* Must run exclusively on the main queue/thread. */
static UNUserNotificationCenter *desktop_notification_center(void) {
#ifdef BLOOD_UI_DESKTOP_TESTING
    if (g_test_use_notif_center) {
        return (UNUserNotificationCenter *)g_test_notif_center;
    }
#endif
    return [UNUserNotificationCenter currentNotificationCenter];
}

/* Must run exclusively on the main queue/thread. */
static NSPasteboard *desktop_pasteboard(void) {
#ifdef BLOOD_UI_DESKTOP_TESTING
    if (g_test_use_pasteboard) {
        return (NSPasteboard *)g_test_pasteboard;
    }
#endif
    return [NSPasteboard generalPasteboard];
}

/* Must run exclusively on the main queue/thread. */
static BOOL desktop_open_url_on_main(NSURL *url) {
#ifdef BLOOD_UI_DESKTOP_TESTING
    if (g_test_url_opener != nil) {
        return g_test_url_opener(url);
    }
#endif
    return [[NSWorkspace sharedWorkspace] openURL:url];
}

/* Must run exclusively on the main queue/thread. */
static void desktop_reveal_url_on_main(NSURL *url) {
#ifdef BLOOD_UI_DESKTOP_TESTING
    if (g_test_file_revealer != nil) {
        g_test_file_revealer(url);
        return;
    }
#endif
    [[NSWorkspace sharedWorkspace] activateFileViewerSelectingURLs:@[url]];
}

static int desktop_hex_value(uint8_t b) {
    if (b >= (uint8_t)'0' && b <= (uint8_t)'9') return (int)(b - (uint8_t)'0');
    if (b >= (uint8_t)'a' && b <= (uint8_t)'f') return 10 + (int)(b - (uint8_t)'a');
    if (b >= (uint8_t)'A' && b <= (uint8_t)'F') return 10 + (int)(b - (uint8_t)'A');
    return -1;
}

static uint8_t desktop_ascii_lower(uint8_t b) {
    return (b >= (uint8_t)'A' && b <= (uint8_t)'Z') ? (uint8_t)(b + 32u) : b;
}

static bool desktop_has_ascii_iprefix(const uint8_t *ptr, size_t len, const char *prefix_lower, size_t plen) {
    if (len < plen) return false;
    for (size_t i = 0; i < plen; i++) {
        if (desktop_ascii_lower(ptr[i]) != (uint8_t)prefix_lower[i]) return false;
    }
    return true;
}

/* Matches `std.url.is_ipvfuture_byte` (RFC 3986 §3.2.2 `unreserved / sub-delims / ":"`). */
static bool desktop_is_rfc3986_userinfo_byte(uint8_t b) {
    if (b < 64u) {
        return (UINT64_C(0x2fff7fd200000000) & (UINT64_C(1) << b)) != 0u;
    }
    if (b < 128u) {
        return (UINT64_C(0x47fffffe87fffffe) & (UINT64_C(1) << (b - 64u))) != 0u;
    }
    return false;
}

/* Matches `std.url.is_forbidden_host_decoded` (WHATWG forbidden host bytes plus C0/DEL). */
static bool desktop_is_forbidden_host_decoded(uint8_t b) {
    return b <= 0x20u || b == 0x7fu ||
           b == (uint8_t)'#' || b == (uint8_t)'/' || b == (uint8_t)':' ||
           b == (uint8_t)'<' || b == (uint8_t)'>' || b == (uint8_t)'?' ||
           b == (uint8_t)'@' || b == (uint8_t)'[' || b == (uint8_t)'\\' ||
           b == (uint8_t)']' || b == (uint8_t)'^' || b == (uint8_t)'|';
}

static bool desktop_scan_pct_byte(const uint8_t *ptr, size_t i, size_t limit, uint8_t *out) {
    if (limit - i < 3u) return false;
    int hi = desktop_hex_value(ptr[i + 1u]);
    int lo = desktop_hex_value(ptr[i + 2u]);
    if (hi < 0 || lo < 0) return false;
    *out = (uint8_t)(((unsigned)hi << 4u) | (unsigned)lo);
    return true;
}

static bool desktop_scan_ipv4_tail(const uint8_t *ptr, size_t from, size_t close) {
    size_t i = from;
    for (int oct = 0; oct < 4; oct++) {
        if (i >= close || ptr[i] < (uint8_t)'0' || ptr[i] > (uint8_t)'9') return false;
        uint8_t b0 = ptr[i++];
        uint32_t v = (uint32_t)(b0 - (uint8_t)'0');
        if (b0 == (uint8_t)'0') {
            if (i < close && ptr[i] >= (uint8_t)'0' && ptr[i] <= (uint8_t)'9') return false;
        } else {
            while (i < close && ptr[i] >= (uint8_t)'0' && ptr[i] <= (uint8_t)'9') {
                v = v * 10u + (uint32_t)(ptr[i++] - (uint8_t)'0');
                if (v > 255u) return false;
            }
        }
        if (oct < 3) {
            if (i >= close || ptr[i] != (uint8_t)'.') return false;
            i++;
        }
    }
    return i == close;
}

static bool desktop_scan_ipv6_host(const uint8_t *ptr, size_t inner_start, size_t close) {
    size_t i = inner_start;
    uint32_t groups = 0u;
    bool seen_dc = false;
    if (i < close && ptr[i] == (uint8_t)':') {
        if (i + 1u >= close || ptr[i + 1u] != (uint8_t)':') return false;
        seen_dc = true;
        i += 2u;
    }
    while (i < close) {
        size_t gstart = i;
        uint32_t hlen = 0u;
        while (i < close && desktop_hex_value(ptr[i]) >= 0) {
            if (hlen == 4u) return false;
            hlen++;
            i++;
        }
        if (i < close && ptr[i] == (uint8_t)'.') {
            if (!desktop_scan_ipv4_tail(ptr, gstart, close)) return false;
            groups += 2u;
            break;
        }
        if (hlen == 0u) return false;
        groups++;
        if (i == close) break;
        if (ptr[i] != (uint8_t)':') return false;
        i++;
        if (i == close) return false;
        if (ptr[i] == (uint8_t)':') {
            if (seen_dc) return false;
            seen_dc = true;
            i++;
            if (i < close && ptr[i] == (uint8_t)':') return false;
        }
    }
    return seen_dc ? (groups <= 7u) : (groups == 8u);
}

static bool desktop_scan_bracket_host(const uint8_t *ptr, size_t host_start, size_t auth_end, size_t *out_end) {
    size_t inner_start = host_start + 1u;
    size_t close = inner_start;
    while (close < auth_end && ptr[close] != (uint8_t)']') {
        close++;
    }
    if (close >= auth_end || close == inner_start) return false;
    uint8_t head = ptr[inner_start];
    if (head == (uint8_t)'v' || head == (uint8_t)'V') {
        size_t i = inner_start + 1u;
        while (i < close && ptr[i] != (uint8_t)'.') {
            if (desktop_hex_value(ptr[i]) < 0) return false;
            i++;
        }
        if (i == inner_start + 1u || i + 1u >= close) return false;
        for (size_t j = i + 1u; j < close; j++) {
            if (!desktop_is_rfc3986_userinfo_byte(ptr[j])) return false;
        }
    } else if (!desktop_scan_ipv6_host(ptr, inner_start, close)) {
        return false;
    }
    *out_end = close + 1u;
    return true;
}

/* Validates `http://` / `https://` authority bytes using the same rules as `std.url.parse` so
 * direct C callers cannot slip duplicate `@`, out-of-range ports, malformed `%XX`, percent-encoded
 * forbidden/C1 host bytes, or invalid IP-literals past `NSURL`'s permissive parser. */
static bool desktop_url_authority_valid(const uint8_t *ptr, size_t auth_start, size_t auth_end) {
    size_t at_sign = auth_end;
    for (size_t i = auth_start; i < auth_end; i++) {
        if (ptr[i] == (uint8_t)'@') {
            if (at_sign < auth_end) return false;
            at_sign = i;
        }
    }
    if (at_sign < auth_end) {
        size_t i = auth_start;
        while (i < at_sign) {
            uint8_t b = ptr[i];
            if (b == (uint8_t)'%') {
                uint8_t dec = 0u;
                if (!desktop_scan_pct_byte(ptr, i, at_sign, &dec)) return false;
                i += 3u;
            } else if (b >= 128u || desktop_is_rfc3986_userinfo_byte(b)) {
                i++;
            } else {
                return false;
            }
        }
    }
    size_t host_start = (at_sign < auth_end) ? (at_sign + 1u) : auth_start;
    if (host_start >= auth_end) return false;
    size_t host_end = host_start;
    if (ptr[host_start] == (uint8_t)'[') {
        if (!desktop_scan_bracket_host(ptr, host_start, auth_end, &host_end)) return false;
    } else {
        size_t i = host_start;
        bool prev_c2 = false;
        while (i < auth_end && ptr[i] != (uint8_t)':') {
            uint8_t b = ptr[i];
            uint8_t dec = b;
            if (b == (uint8_t)'%') {
                if (!desktop_scan_pct_byte(ptr, i, auth_end, &dec)) return false;
                if (desktop_is_forbidden_host_decoded(dec)) return false;
                i += 3u;
            } else if (b >= 128u || desktop_is_rfc3986_userinfo_byte(b)) {
                i++;
            } else {
                return false;
            }
            if (prev_c2 && dec >= 0x80u && dec <= 0x9fu) return false;
            prev_c2 = (dec == 0xc2u);
        }
        host_end = i;
    }
    if (host_end == host_start) return false;
    if (host_end < auth_end) {
        if (ptr[host_end] != (uint8_t)':') return false;
        uint32_t port = 0u;
        for (size_t i = host_end + 1u; i < auth_end; i++) {
            uint8_t b = ptr[i];
            if (b < (uint8_t)'0' || b > (uint8_t)'9') return false;
            if (port > 6553u || (port == 6553u && b > (uint8_t)'5')) return false;
            port = port * 10u + (uint32_t)(b - (uint8_t)'0');
        }
    }
    return true;
}

static bool desktop_url_bytes_valid(const uint8_t *ptr, uint64_t len) {
    if (ptr == NULL || len == 0) return false;
    if (len > (uint64_t)SIZE_MAX || len > (uint64_t)NSUIntegerMax || len > BLOOD_DESKTOP_MAX_URL_BYTES) {
        return false;
    }
    size_t n = (size_t)len;
    for (size_t i = 0; i < n; i++) {
        uint8_t b = ptr[i];
        if (b <= 0x20u || b == 0x7fu || b == (uint8_t)'\\') return false;
        if (b == 0xc2u && i + 1 < n && ptr[i + 1] >= 0x80u && ptr[i + 1] <= 0x9fu) return false;
    }
    return true;
}

static NSURL *desktop_parse_allowed_url(const uint8_t *ptr, uint64_t len) {
    if (!desktop_url_bytes_valid(ptr, len)) return nil;
    size_t n = (size_t)len;
    bool is_http_like = false;
    NSString *expectedScheme = nil;
    size_t auth_start = 0u;
    if (desktop_has_ascii_iprefix(ptr, n, "https://", 8u)) {
        is_http_like = true;
        expectedScheme = @"https";
        auth_start = 8u;
    } else if (desktop_has_ascii_iprefix(ptr, n, "http://", 7u)) {
        is_http_like = true;
        expectedScheme = @"http";
        auth_start = 7u;
    } else if (desktop_has_ascii_iprefix(ptr, n, "mailto:", 7u)) {
        expectedScheme = @"mailto";
        if (n <= 7u || ptr[7] == (uint8_t)'/') return nil;
        size_t path_end = 7u;
        while (path_end < n && ptr[path_end] != (uint8_t)'?' && ptr[path_end] != (uint8_t)'#') {
            path_end++;
        }
        bool has_path = (path_end > 7u);
        bool has_query = false;
        if (path_end < n && ptr[path_end] == (uint8_t)'?') {
            size_t q_start = path_end + 1u;
            size_t q_end = q_start;
            while (q_end < n && ptr[q_end] != (uint8_t)'#') {
                q_end++;
            }
            has_query = (q_end > q_start);
        }
        if (!has_path && !has_query) return nil;
    } else {
        return nil;
    }
    if (is_http_like) {
        size_t auth_end = auth_start;
        while (auth_end < n &&
               ptr[auth_end] != (uint8_t)'/' &&
               ptr[auth_end] != (uint8_t)'?' &&
               ptr[auth_end] != (uint8_t)'#') {
            auth_end++;
        }
        if (!desktop_url_authority_valid(ptr, auth_start, auth_end)) return nil;
    }
    NSString *urlStr = [[NSString alloc] initWithBytes:ptr
                                                length:(NSUInteger)n
                                              encoding:NSUTF8StringEncoding];
    if (urlStr == nil) return nil;
    NSURL *url = [NSURL URLWithString:urlStr];
    if (url == nil || url.scheme == nil) return nil;
    if ([url.scheme caseInsensitiveCompare:expectedScheme] != NSOrderedSame) return nil;
    if (is_http_like && (url.host == nil || url.host.length == 0)) return nil;
    return url;
}

/* ---- Bounded mutex-guarded result buffer table ---- */

#define BLOOD_DESKTOP_SLOT_CAP 64

typedef struct {
    uint64_t token;
    uint8_t *data;
    size_t len;
} blood_desktop_slot_t;

static pthread_mutex_t g_slots_mu = PTHREAD_MUTEX_INITIALIZER;
static blood_desktop_slot_t g_slots[BLOOD_DESKTOP_SLOT_CAP];
static uint64_t g_next_token = 1;

static bool desktop_slot_store_bounded(
    const void *bytes,
    size_t len,
    uint64_t max_len,
    uint64_t *out_token,
    uint64_t *out_len
) {
    *out_token = 0;
    *out_len = 0;
    if (len == 0) return true;
    if (bytes == NULL || (uint64_t)len > max_len) return false;
    uint8_t *copy = (uint8_t *)malloc(len);
    if (copy == NULL) return false;
    memcpy(copy, bytes, len);

    bool stored = false;
    uint64_t tok = 0;
    pthread_mutex_lock(&g_slots_mu);
    for (int i = 0; i < BLOOD_DESKTOP_SLOT_CAP; i++) {
        if (g_slots[i].token == 0) {
            tok = g_next_token++;
            if (g_next_token == 0) g_next_token = 1;
            g_slots[i].token = tok;
            g_slots[i].data = copy;
            g_slots[i].len = len;
            stored = true;
            break;
        }
    }
    pthread_mutex_unlock(&g_slots_mu);
    if (!stored) {
        free(copy);
        return false;
    }
    *out_token = tok;
    *out_len = (uint64_t)len;
    return true;
}

uint64_t blood_ui_desktop_result_copy(uint64_t token, uint8_t *out, uint64_t out_cap) {
    if (token == 0 || out == NULL || out_cap == 0) return 0;
    uint64_t written = 0;
    pthread_mutex_lock(&g_slots_mu);
    for (int i = 0; i < BLOOD_DESKTOP_SLOT_CAP; i++) {
        if (g_slots[i].token == token) {
            if (g_slots[i].data != NULL && (uint64_t)g_slots[i].len <= out_cap) {
                memcpy(out, g_slots[i].data, g_slots[i].len);
                written = (uint64_t)g_slots[i].len;
            }
            break;
        }
    }
    pthread_mutex_unlock(&g_slots_mu);
    return written;
}

void blood_ui_desktop_result_free(uint64_t token) {
    if (token == 0) return;
    uint8_t *to_free = NULL;
    pthread_mutex_lock(&g_slots_mu);
    for (int i = 0; i < BLOOD_DESKTOP_SLOT_CAP; i++) {
        if (g_slots[i].token == token) {
            to_free = g_slots[i].data;
            g_slots[i].token = 0;
            g_slots[i].data = NULL;
            g_slots[i].len = 0;
            break;
        }
    }
    pthread_mutex_unlock(&g_slots_mu);
    free(to_free);
}

/* ---- File dialogs ---- */

int32_t blood_ui_desktop_open_files(
    const uint8_t *title_ptr, uint64_t title_len,
    const uint8_t *prompt_ptr, uint64_t prompt_len,
    const uint8_t *dir_ptr, uint64_t dir_len,
    const uint8_t *exts_ptr, uint64_t exts_len,
    uint32_t flags,
    uint64_t *out_token,
    uint64_t *out_len
) {
    if (out_token == NULL || out_len == NULL || out_token == out_len) return BLOOD_DESKTOP_ERR_INVALID_ARG;
    *out_token = 0;
    *out_len = 0;
    if ((flags & ~(BLOOD_DESKTOP_OPEN_FILES | BLOOD_DESKTOP_OPEN_DIRS | BLOOD_DESKTOP_OPEN_MULTI)) != 0u) {
        return BLOOD_DESKTOP_ERR_INVALID_ARG;
    }
    if ((flags & (BLOOD_DESKTOP_OPEN_FILES | BLOOD_DESKTOP_OPEN_DIRS)) == 0u) {
        return BLOOD_DESKTOP_ERR_INVALID_ARG;
    }
    @autoreleasepool {
        NSString *title = nil;
        NSString *prompt = nil;
        NSString *dir = nil;
        NSArray<UTType *> *types = nil;
        if (!desktop_copy_utf8(title_ptr, title_len, false, BLOOD_DESKTOP_MAX_INPUT_BYTES, &title) ||
            !desktop_copy_utf8(prompt_ptr, prompt_len, false, BLOOD_DESKTOP_MAX_INPUT_BYTES, &prompt) ||
            !desktop_copy_utf8(dir_ptr, dir_len, false, BLOOD_DESKTOP_MAX_INPUT_BYTES, &dir) ||
            !desktop_parse_extensions(exts_ptr, exts_len, &types)) {
            return BLOOD_DESKTOP_ERR_INVALID_ARG;
        }
        /* Guard before allocating the block or synchronizing with the main queue so headless
         * callers fail fast and never deadlock waiting on an unpumped main queue. */
        if (NSApp == nil) return BLOOD_DESKTOP_ERR_NO_APP;
        BOOL is_main = [NSThread isMainThread];

        __block int32_t status = BLOOD_DESKTOP_ERR_FAILED;
        __block uint64_t tok = 0;
        __block uint64_t total_len = 0;
        dispatch_block_t blk = ^{
            @autoreleasepool {
                if (NSApp == nil) {
                    status = BLOOD_DESKTOP_ERR_NO_APP;
                    return;
                }
                NSOpenPanel *panel = [NSOpenPanel openPanel];
                if (panel == nil) {
                    status = BLOOD_DESKTOP_ERR_FAILED;
                    return;
                }
                panel.canChooseFiles = (flags & BLOOD_DESKTOP_OPEN_FILES) != 0u ? YES : NO;
                panel.canChooseDirectories = (flags & BLOOD_DESKTOP_OPEN_DIRS) != 0u ? YES : NO;
                panel.allowsMultipleSelection = (flags & BLOOD_DESKTOP_OPEN_MULTI) != 0u ? YES : NO;
                panel.resolvesAliases = YES;
                if (title != nil) panel.title = title;
                if (prompt != nil) panel.prompt = prompt;
                if (dir != nil) panel.directoryURL = [NSURL fileURLWithPath:dir isDirectory:YES];
                if (types != nil && types.count > 0) panel.allowedContentTypes = types;

                NSModalResponse resp = [panel runModal];
                if (resp != NSModalResponseOK) {
                    status = BLOOD_DESKTOP_CANCELLED;
                    return;
                }
                NSMutableData *encoded = [NSMutableData data];
                for (NSURL *u in panel.URLs) {
                    if (!desktop_append_file_url_path(encoded, u)) {
                        status = BLOOD_DESKTOP_ERR_FAILED;
                        return;
                    }
                }
                if (!desktop_slot_store_bounded(encoded.bytes, encoded.length, BLOOD_DESKTOP_MAX_RESULT_BYTES, &tok, &total_len)) {
                    status = BLOOD_DESKTOP_ERR_FAILED;
                    return;
                }
                status = BLOOD_DESKTOP_OK;
            }
        };
        if (is_main) {
            blk();
        } else {
            dispatch_sync(dispatch_get_main_queue(), blk);
        }
        *out_token = tok;
        *out_len = total_len;
        return status;
    }
}

int32_t blood_ui_desktop_save_file(
    const uint8_t *title_ptr, uint64_t title_len,
    const uint8_t *prompt_ptr, uint64_t prompt_len,
    const uint8_t *dir_ptr, uint64_t dir_len,
    const uint8_t *default_name_ptr, uint64_t default_name_len,
    const uint8_t *exts_ptr, uint64_t exts_len,
    uint64_t *out_token,
    uint64_t *out_len
) {
    if (out_token == NULL || out_len == NULL || out_token == out_len) return BLOOD_DESKTOP_ERR_INVALID_ARG;
    *out_token = 0;
    *out_len = 0;
    @autoreleasepool {
        NSString *title = nil;
        NSString *prompt = nil;
        NSString *dir = nil;
        NSString *defaultName = nil;
        NSArray<UTType *> *types = nil;
        if (!desktop_copy_utf8(title_ptr, title_len, false, BLOOD_DESKTOP_MAX_INPUT_BYTES, &title) ||
            !desktop_copy_utf8(prompt_ptr, prompt_len, false, BLOOD_DESKTOP_MAX_INPUT_BYTES, &prompt) ||
            !desktop_copy_utf8(dir_ptr, dir_len, false, BLOOD_DESKTOP_MAX_INPUT_BYTES, &dir) ||
            !desktop_copy_utf8(default_name_ptr, default_name_len, false, BLOOD_DESKTOP_MAX_INPUT_BYTES, &defaultName) ||
            !desktop_parse_extensions(exts_ptr, exts_len, &types)) {
            return BLOOD_DESKTOP_ERR_INVALID_ARG;
        }
        /* Guard before allocating the block or synchronizing with the main queue so headless
         * callers fail fast and never deadlock waiting on an unpumped main queue. */
        if (NSApp == nil) return BLOOD_DESKTOP_ERR_NO_APP;
        BOOL is_main = [NSThread isMainThread];

        __block int32_t status = BLOOD_DESKTOP_ERR_FAILED;
        __block uint64_t tok = 0;
        __block uint64_t total_len = 0;
        dispatch_block_t blk = ^{
            @autoreleasepool {
                if (NSApp == nil) {
                    status = BLOOD_DESKTOP_ERR_NO_APP;
                    return;
                }
                NSSavePanel *panel = [NSSavePanel savePanel];
                if (panel == nil) {
                    status = BLOOD_DESKTOP_ERR_FAILED;
                    return;
                }
                panel.canCreateDirectories = YES;
                if (title != nil) panel.title = title;
                if (prompt != nil) panel.prompt = prompt;
                if (dir != nil) panel.directoryURL = [NSURL fileURLWithPath:dir isDirectory:YES];
                if (defaultName != nil) panel.nameFieldStringValue = defaultName;
                if (types != nil && types.count > 0) panel.allowedContentTypes = types;

                NSModalResponse resp = [panel runModal];
                if (resp != NSModalResponseOK) {
                    status = BLOOD_DESKTOP_CANCELLED;
                    return;
                }
                NSURL *u = panel.URL;
                if (u == nil || !u.isFileURL) {
                    status = BLOOD_DESKTOP_ERR_FAILED;
                    return;
                }
                NSString *path = u.path;
                if (path == nil || path.length == 0) {
                    status = BLOOD_DESKTOP_ERR_FAILED;
                    return;
                }
                NSData *d = [path dataUsingEncoding:NSUTF8StringEncoding];
                if (d == nil || d.length == 0 || memchr(d.bytes, 0, d.length) != NULL) {
                    status = BLOOD_DESKTOP_ERR_FAILED;
                    return;
                }
                if (!desktop_slot_store_bounded(d.bytes, d.length, BLOOD_DESKTOP_MAX_RESULT_BYTES, &tok, &total_len)) {
                    status = BLOOD_DESKTOP_ERR_FAILED;
                    return;
                }
                status = BLOOD_DESKTOP_OK;
            }
        };
        if (is_main) {
            blk();
        } else {
            dispatch_sync(dispatch_get_main_queue(), blk);
        }
        *out_token = tok;
        *out_len = total_len;
        return status;
    }
}

/* ---- Dock badge ---- */

static int32_t desktop_apply_dock_badge_on_main(NSString *label) {
    if (NSApp == nil) return BLOOD_DESKTOP_ERR_NO_APP;
    NSDockTile *tile = NSApp.dockTile;
    if (tile == nil) return BLOOD_DESKTOP_ERR_FAILED;
    NSString *cur = tile.badgeLabel;
    if (!((cur == nil && label == nil) || (cur != nil && label != nil && [cur isEqualToString:label]))) {
        tile.badgeLabel = label;
    }
    return BLOOD_DESKTOP_OK;
}

int32_t blood_ui_desktop_set_dock_badge(uint32_t has_label, const uint8_t *label_ptr, uint64_t label_len) {
    if (has_label == 0u && label_len != 0) return BLOOD_DESKTOP_ERR_INVALID_ARG;
    @autoreleasepool {
        NSString *label = nil;
        if (has_label != 0u) {
            if (!desktop_copy_utf8(label_ptr, label_len, true, BLOOD_DESKTOP_MAX_INPUT_BYTES, &label)) {
                return BLOOD_DESKTOP_ERR_INVALID_ARG;
            }
            if (label.length == 0) {
                label = nil;
            }
        }
        /* `label` is copied into an ARC-owned NSString above before any async dispatch. */
        if ([NSThread isMainThread]) {
            return desktop_apply_dock_badge_on_main(label);
        }
        dispatch_async(dispatch_get_main_queue(), ^{
            @autoreleasepool {
                (void)desktop_apply_dock_badge_on_main(label);
            }
        });
        return BLOOD_DESKTOP_OK;
    }
}

/* ---- Open URL ---- */

int32_t blood_ui_desktop_open_url(const uint8_t *url_ptr, uint64_t url_len) {
    @autoreleasepool {
        /* Copy and validate into an ARC-owned NSURL before any async dispatch. */
        NSURL *url = desktop_parse_allowed_url(url_ptr, url_len);
        if (url == nil) return BLOOD_DESKTOP_ERR_INVALID_URL;
        if ([NSThread isMainThread]) {
            BOOL ok = desktop_open_url_on_main(url);
            return ok ? BLOOD_DESKTOP_OK : BLOOD_DESKTOP_ERR_FAILED;
        }
        dispatch_async(dispatch_get_main_queue(), ^{
            @autoreleasepool {
                (void)desktop_open_url_on_main(url);
            }
        });
        return BLOOD_DESKTOP_OK;
    }
}

/* ---- Reveal file ---- */

/* Must run exclusively on the main queue/thread. */
static int32_t desktop_reveal_file_on_main(NSString *path) {
    if (!desktop_has_app()) return BLOOD_DESKTOP_ERR_NO_APP;
    NSURL *url = nil;
    @try {
        if (![[NSFileManager defaultManager] fileExistsAtPath:path]) {
            return BLOOD_DESKTOP_ERR_FAILED;
        }
        url = [NSURL fileURLWithPath:path];
        if (url == nil) return BLOOD_DESKTOP_ERR_FAILED;
        desktop_reveal_url_on_main(url);
        return BLOOD_DESKTOP_OK;
    } @catch (__unused NSException *ex) {
        return BLOOD_DESKTOP_ERR_FAILED;
    }
}

int32_t blood_ui_desktop_reveal_file(const uint8_t *path_ptr, uint64_t path_len) {
    if (path_len == 0) return BLOOD_DESKTOP_ERR_INVALID_ARG;
    @autoreleasepool {
        /* Copy and validate into an ARC-owned NSString before any async dispatch. */
        NSString *path = nil;
        if (!desktop_copy_utf8(path_ptr, path_len, false, BLOOD_DESKTOP_MAX_INPUT_BYTES, &path) ||
            path == nil || path.length == 0 || ![path hasPrefix:@"/"]) {
            return BLOOD_DESKTOP_ERR_INVALID_ARG;
        }
        if (!desktop_has_app()) return BLOOD_DESKTOP_ERR_NO_APP;
        if ([NSThread isMainThread]) {
            return desktop_reveal_file_on_main(path);
        }
        dispatch_async(dispatch_get_main_queue(), ^{
            @autoreleasepool {
                (void)desktop_reveal_file_on_main(path);
            }
        });
        return BLOOD_DESKTOP_OK;
    }
}

/* ---- User notifications & click FIFO ---- */

#define BLOOD_DESKTOP_PENDING_NOTIF_CAP 64

/* Lock order: `g_notif_clicks_mu` -> `g_slots_mu` (`g_slots_mu` is a strict leaf lock). */
static pthread_mutex_t g_notif_clicks_mu = PTHREAD_MUTEX_INITIALIZER;
static NSMutableArray<NSData *> *g_notif_clicks = nil;

static void desktop_notif_clicks_push(NSData *payload) {
    pthread_mutex_lock(&g_notif_clicks_mu);
    @try {
        if (g_notif_clicks == nil) {
            g_notif_clicks = [NSMutableArray array];
        }
        if (g_notif_clicks.count >= BLOOD_DESKTOP_NOTIF_CLICK_CAP) {
            [g_notif_clicks removeObjectAtIndex:0];
        }
        [g_notif_clicks addObject:payload];
    } @finally {
        pthread_mutex_unlock(&g_notif_clicks_mu);
    }
}

@interface BloodDesktopNotifDelegate : NSObject <UNUserNotificationCenterDelegate>
@end

@implementation BloodDesktopNotifDelegate
- (void)userNotificationCenter:(__unused UNUserNotificationCenter *)center
didReceiveNotificationResponse:(UNNotificationResponse *)response
         withCompletionHandler:(void (^)(void))completionHandler {
    @autoreleasepool {
        NSString *ident = nil;
        NSData *d = nil;
        NSData *payload = nil;
        @try {
            if (response != nil &&
                ![response.actionIdentifier isEqualToString:UNNotificationDismissActionIdentifier]) {
                ident = response.notification.request.identifier;
                if (ident != nil && ident.length > 0) {
                    d = [ident dataUsingEncoding:NSUTF8StringEncoding];
                    if (d != nil && d.length > 0 &&
                        (uint64_t)d.length <= BLOOD_DESKTOP_MAX_INPUT_BYTES &&
                        memchr(d.bytes, 0, d.length) == NULL) {
                        payload = d;
                    }
                }
            }
            if (payload != nil) {
                desktop_notif_clicks_push(payload);
                // Termy: which button it was, for the window host to pass on.
                bool on_body = [response.actionIdentifier isEqualToString:UNNotificationDefaultActionIdentifier];
                NSDictionary *what = @{ @"id" : ident, @"action" : on_body ? @"" : response.actionIdentifier };
                dispatch_async(dispatch_get_main_queue(), ^{
                    [[NSNotificationCenter defaultCenter] postNotificationName:@BLOOD_DESKTOP_NOTIF_CLICKED object:nil userInfo:what];
                });
            }
        } @catch (NSException *ex) {
            (void)ex;
        } @finally {
            if (completionHandler != nil) {
                completionHandler();
            }
        }
    }
}
// Termy: shown while the app is in front too, as Rune shows them; the app decides when to post.
- (void)userNotificationCenter:(__unused UNUserNotificationCenter *)center
       willPresentNotification:(UNNotification *)notification
         withCompletionHandler:(void (^)(UNNotificationPresentationOptions))completionHandler {
    UNNotificationPresentationOptions options = notification.request.content.sound != nil ? UNNotificationPresentationOptionSound : 0;
    if (@available(macOS 11.0, *)) {
        options |= UNNotificationPresentationOptionList | UNNotificationPresentationOptionBanner;
    } else {
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
        options |= UNNotificationPresentationOptionAlert;
#pragma clang diagnostic pop
    }
    completionHandler(options);
}
@end

/* Accessed exclusively on the main queue/thread (strong global retains weak `center.delegate`).
 * Authorization is rechecked via `getNotificationSettingsWithCompletionHandler:` whenever no
 * settings check or prompt is already in flight so permission restoration and revocation take
 * effect without latching denial or re-prompting. */
static bool g_notif_auth_in_flight = false;
static uint64_t g_notif_auth_epoch = 0;
static NSMutableArray<UNNotificationRequest *> *g_pending_notifs = nil;
static BloodDesktopNotifDelegate *g_notif_delegate = nil;
static _Atomic bool g_notif_delegate_installed = false;

static void desktop_ensure_notif_delegate_on_main(UNUserNotificationCenter *center) {
    if (center == nil) {
        atomic_store_explicit(&g_notif_delegate_installed, false, memory_order_release);
        return;
    }
    @try {
        if (g_notif_delegate == nil) {
            g_notif_delegate = [[BloodDesktopNotifDelegate alloc] init];
        }
        if (g_notif_delegate != nil && center.delegate != g_notif_delegate) {
            atomic_store_explicit(&g_notif_delegate_installed, false, memory_order_release);
            center.delegate = g_notif_delegate;
        }
        bool attached = (g_notif_delegate != nil && center.delegate == g_notif_delegate);
        atomic_store_explicit(&g_notif_delegate_installed, attached, memory_order_release);
    } @catch (__unused NSException *ex) {
        atomic_store_explicit(&g_notif_delegate_installed, false, memory_order_release);
        @throw;
    }
}

#define BLOOD_DESKTOP_DELEGATE_INSTALL_TIMEOUT_NS ((int64_t)(2 * NSEC_PER_SEC))

@interface BloodNotifInstallWait : NSObject {
@public
    dispatch_group_t group;
    _Atomic int32_t status;
#ifdef BLOOD_UI_DESKTOP_TESTING
    uint64_t epoch;
#endif
}
@end

@implementation BloodNotifInstallWait
- (instancetype)init {
    self = [super init];
    if (self != nil) {
        group = dispatch_group_create();
        if (group == nil) return nil;
        atomic_init(&status, BLOOD_DESKTOP_ERR_FAILED);
        dispatch_group_enter(group);
    }
    return self;
}
@end

/* Strict leaf lock guarding `g_notif_delegate_install_wait` (never held while waiting,
 * dispatching, or calling into `UNUserNotificationCenter`). Coalesces concurrent and timed-out
 * cold-install calls into one queued main-queue block so poll loops cannot flood the main queue. */
static pthread_mutex_t g_notif_install_mu = PTHREAD_MUTEX_INITIALIZER;
static BloodNotifInstallWait *g_notif_delegate_install_wait = nil;

static int64_t desktop_delegate_install_timeout_ns(void) {
#ifdef BLOOD_UI_DESKTOP_TESTING
    int64_t override = atomic_load_explicit(&g_test_install_timeout_ns, memory_order_acquire);
    if (override >= 0) return override;
#endif
    return BLOOD_DESKTOP_DELEGATE_INSTALL_TIMEOUT_NS;
}

/* Must run exclusively on the main queue/thread. */
static int32_t desktop_install_notif_delegate_on_main(void) {
    UNUserNotificationCenter *center = nil;
    @try {
        center = desktop_notification_center();
        if (center == nil) {
            atomic_store_explicit(&g_notif_delegate_installed, false, memory_order_release);
            return BLOOD_DESKTOP_ERR_FAILED;
        }
        desktop_ensure_notif_delegate_on_main(center);
        if (!atomic_load_explicit(&g_notif_delegate_installed, memory_order_acquire)) {
            return BLOOD_DESKTOP_ERR_FAILED;
        }
        return BLOOD_DESKTOP_OK;
    } @catch (__unused NSException *ex) {
        atomic_store_explicit(&g_notif_delegate_installed, false, memory_order_release);
        return BLOOD_DESKTOP_ERR_FAILED;
    }
}

static int32_t desktop_ensure_notif_delegate_sync(void) {
    if ([NSThread isMainThread]) {
        return desktop_install_notif_delegate_on_main();
    }
    if (atomic_load_explicit(&g_notif_delegate_installed, memory_order_acquire)) {
        return BLOOD_DESKTOP_OK;
    }
    /* Guard before queueing on the main queue so headless callers without a running
     * `NSApplication` fail fast instead of waiting on an unpumped main queue. */
    if (!desktop_has_app()) {
        return BLOOD_DESKTOP_ERR_NO_APP;
    }
    BloodNotifInstallWait *wait = nil;
    bool should_dispatch = false;
    pthread_mutex_lock(&g_notif_install_mu);
    if (atomic_load_explicit(&g_notif_delegate_installed, memory_order_acquire)) {
        pthread_mutex_unlock(&g_notif_install_mu);
        return BLOOD_DESKTOP_OK;
    }
    if (g_notif_delegate_install_wait != nil) {
        wait = g_notif_delegate_install_wait;
    } else {
        wait = [[BloodNotifInstallWait alloc] init];
        if (wait != nil) {
#ifdef BLOOD_UI_DESKTOP_TESTING
            wait->epoch = atomic_load_explicit(&g_test_install_epoch, memory_order_acquire);
#endif
            g_notif_delegate_install_wait = wait;
            should_dispatch = true;
        }
    }
    pthread_mutex_unlock(&g_notif_install_mu);
    if (wait == nil) {
        return BLOOD_DESKTOP_ERR_FAILED;
    }
    if (should_dispatch) {
#ifdef BLOOD_UI_DESKTOP_TESTING
        atomic_fetch_add_explicit(&g_test_install_dispatches, 1u, memory_order_relaxed);
#endif
        /* `wait` is ARC-retained by the block so callers timing out cannot dangle stack state,
         * and this block is the sole caller of `dispatch_group_leave`. */
        dispatch_async(dispatch_get_main_queue(), ^{
            int32_t rc = BLOOD_DESKTOP_ERR_FAILED;
            @try {
                bool stale = false;
#ifdef BLOOD_UI_DESKTOP_TESTING
                stale = (wait->epoch != atomic_load_explicit(&g_test_install_epoch, memory_order_acquire));
#endif
                if (!stale) {
                    @autoreleasepool {
                        rc = desktop_install_notif_delegate_on_main();
                    }
                }
            } @finally {
                atomic_store_explicit(&wait->status, rc, memory_order_release);
                pthread_mutex_lock(&g_notif_install_mu);
                if (g_notif_delegate_install_wait == wait) {
                    g_notif_delegate_install_wait = nil;
                }
                pthread_mutex_unlock(&g_notif_install_mu);
                dispatch_group_leave(wait->group);
            }
        });
    }
    int64_t timeout_ns = desktop_delegate_install_timeout_ns();
    if (dispatch_group_wait(wait->group, dispatch_time(DISPATCH_TIME_NOW, timeout_ns)) != 0) {
        return BLOOD_DESKTOP_ERR_FAILED;
    }
    return atomic_load_explicit(&wait->status, memory_order_acquire);
}

static void desktop_pending_notifs_push(UNNotificationRequest *req) {
    if (g_pending_notifs == nil) {
        g_pending_notifs = [NSMutableArray array];
    }
    if (g_pending_notifs.count >= BLOOD_DESKTOP_PENDING_NOTIF_CAP) {
        [g_pending_notifs removeObjectAtIndex:0];
    }
    [g_pending_notifs addObject:req];
}

static bool desktop_auth_status_is_allowed(UNAuthorizationStatus status) {
    return status == UNAuthorizationStatusAuthorized ||
           status == UNAuthorizationStatusProvisional;
}

/* Must run exclusively on the main queue/thread. */
static void desktop_deliver_notifs_on_main(NSArray<UNNotificationRequest *> *queued) {
    if (queued == nil || queued.count == 0) return;
    UNUserNotificationCenter *center = nil;
    @try {
        center = desktop_notification_center();
        if (center == nil) {
            atomic_store_explicit(&g_notif_delegate_installed, false, memory_order_release);
            return;
        }
        desktop_ensure_notif_delegate_on_main(center);
        for (UNNotificationRequest *item in queued) {
            [center addNotificationRequest:item withCompletionHandler:nil];
        }
    } @catch (__unused NSException *ex) {
    }
}

/* Must run exclusively on the main queue/thread. */
static void desktop_request_notif_auth_on_main(UNUserNotificationCenter *center) {
    uint64_t req_epoch = ++g_notif_auth_epoch;
    [center requestAuthorizationWithOptions:(UNAuthorizationOptionAlert | UNAuthorizationOptionBadge | UNAuthorizationOptionSound)
                          completionHandler:^(BOOL granted, NSError * _Nullable error) {
        dispatch_async(dispatch_get_main_queue(), ^{
            @autoreleasepool {
                if (!g_notif_auth_in_flight || req_epoch != g_notif_auth_epoch) return;
                /* Keep the pending snapshot outside `@try` so ARC releases it even if
                 * an Objective-C exception fires without `-fobjc-arc-exceptions`. */
                NSArray<UNNotificationRequest *> *queued = [g_pending_notifs copy];
                g_pending_notifs = nil;
                g_notif_auth_in_flight = false;
                if (error == nil && granted) {
                    desktop_deliver_notifs_on_main(queued);
                }
            }
        });
    }];
}

/* Must run exclusively on the main queue/thread. */
static int32_t desktop_notify_on_main(UNNotificationRequest *req) {
    bool started_check = false;
    uint64_t check_epoch = 0;
    UNUserNotificationCenter *center = nil;
    @try {
        center = desktop_notification_center();
        if (center == nil) {
            atomic_store_explicit(&g_notif_delegate_installed, false, memory_order_release);
            return BLOOD_DESKTOP_ERR_FAILED;
        }
        desktop_ensure_notif_delegate_on_main(center);
        if (g_notif_auth_in_flight) {
            desktop_pending_notifs_push(req);
            return BLOOD_DESKTOP_OK;
        }
        g_notif_auth_in_flight = true;
        started_check = true;
        check_epoch = ++g_notif_auth_epoch;
        desktop_pending_notifs_push(req);
        [center getNotificationSettingsWithCompletionHandler:^(UNNotificationSettings *settings) {
            dispatch_async(dispatch_get_main_queue(), ^{
                @autoreleasepool {
                    if (!g_notif_auth_in_flight || check_epoch != g_notif_auth_epoch) return;
                    if (g_pending_notifs == nil || g_pending_notifs.count == 0) {
                        g_pending_notifs = nil;
                        g_notif_auth_in_flight = false;
                        return;
                    }
                    /* Keep ARC-owned locals outside `@try` so ARC releases them even if
                     * an Objective-C exception fires without `-fobjc-arc-exceptions`. */
                    NSArray<UNNotificationRequest *> *queued = nil;
                    UNUserNotificationCenter *c = nil;
                    bool should_deliver = false;
                    bool should_request = false;
                    @try {
                        if (settings != nil && desktop_auth_status_is_allowed(settings.authorizationStatus)) {
                            queued = [g_pending_notifs copy];
                            g_pending_notifs = nil;
                            g_notif_auth_in_flight = false;
                            should_deliver = true;
                        } else if (settings != nil && settings.authorizationStatus == UNAuthorizationStatusNotDetermined) {
                            c = desktop_notification_center();
                            if (c != nil) {
                                desktop_ensure_notif_delegate_on_main(c);
                                should_request = true;
                            } else {
                                atomic_store_explicit(&g_notif_delegate_installed, false, memory_order_release);
                                g_pending_notifs = nil;
                                g_notif_auth_in_flight = false;
                            }
                        } else {
                            /* Denied (or nil settings): drop queued notifications without re-prompting.
                             * The next call rechecks settings so delivery resumes once permission changes. */
                            g_pending_notifs = nil;
                            g_notif_auth_in_flight = false;
                        }
                    } @catch (__unused NSException *ex) {
                        ++g_notif_auth_epoch;
                        g_pending_notifs = nil;
                        g_notif_auth_in_flight = false;
                        should_deliver = false;
                        should_request = false;
                    }
                    if (should_deliver) {
                        desktop_deliver_notifs_on_main(queued);
                    } else if (should_request) {
                        @try {
                            desktop_request_notif_auth_on_main(c);
                        } @catch (__unused NSException *ex) {
                            ++g_notif_auth_epoch;
                            g_pending_notifs = nil;
                            g_notif_auth_in_flight = false;
                        }
                    }
                }
            });
        }];
        return BLOOD_DESKTOP_OK;
    } @catch (__unused NSException *ex) {
        if (started_check && g_notif_auth_epoch == check_epoch) {
            ++g_notif_auth_epoch;
            g_pending_notifs = nil;
            g_notif_auth_in_flight = false;
        }
        return BLOOD_DESKTOP_ERR_FAILED;
    }
}

// Termy: a notification's buttons are a category of its own, one for each set of them. The center
// holds one set of categories, replaced whole, so all made this run go with each new one; past the
// cap the oldest goes, and what is still shown of it keeps its text without the buttons.
#define BLOOD_DESKTOP_CATEGORY_CAP 64u

static NSArray<UNNotificationAction *> *desktop_parse_actions(const uint8_t *ptr, uint64_t len, NSMutableString *key) {
    NSMutableArray<NSString *> *strings = [NSMutableArray array];
    uint64_t from = 0u;
    for (uint64_t i = 0u; i < len; i++) {
        if (ptr[i] != 0u) continue;
        NSString *one = [[NSString alloc] initWithBytes:ptr + from length:(NSUInteger)(i - from) encoding:NSUTF8StringEncoding];
        if (one == nil) return nil;
        [strings addObject:one];
        from = i + 1u;
    }
    NSMutableArray<UNNotificationAction *> *actions = [NSMutableArray array];
    for (NSUInteger i = 0u; i + 1u < strings.count && actions.count < 10u; i += 2u) {
        // No options: the app does not come forward, and the action itself decides.
        [actions addObject:[UNNotificationAction actionWithIdentifier:strings[i] title:strings[i + 1u] options:0]];
        [key appendFormat:@"%lu:%@%lu:%@", (unsigned long)strings[i].length, strings[i], (unsigned long)strings[i + 1u].length, strings[i + 1u]];
    }
    return actions;
}

/* Must run exclusively on the main queue/thread. */
static void desktop_register_category_on_main(UNNotificationCategory *category) {
    static NSMutableArray<UNNotificationCategory *> *kept = nil;
    if (kept == nil) kept = [NSMutableArray array];
    for (UNNotificationCategory *one in kept) {
        if ([one.identifier isEqualToString:category.identifier]) return;
    }
    if (kept.count >= BLOOD_DESKTOP_CATEGORY_CAP) [kept removeObjectAtIndex:0];
    [kept addObject:category];
    @try {
        [desktop_notification_center() setNotificationCategories:[NSSet setWithArray:kept]];
    } @catch (__unused NSException *ex) {
    }
}

int32_t blood_ui_desktop_notify(
    const uint8_t *title_ptr, uint64_t title_len,
    const uint8_t *body_ptr, uint64_t body_len,
    uint32_t has_subtitle, const uint8_t *subtitle_ptr, uint64_t subtitle_len,
    uint32_t has_identifier, const uint8_t *identifier_ptr, uint64_t identifier_len
) {
    return blood_ui_desktop_notify_with(title_ptr, title_len, body_ptr, body_len, has_subtitle, subtitle_ptr, subtitle_len,
        has_identifier, identifier_ptr, identifier_len, 1u, NULL, 0u);
}

int32_t blood_ui_desktop_notify_with(
    const uint8_t *title_ptr, uint64_t title_len,
    const uint8_t *body_ptr, uint64_t body_len,
    uint32_t has_subtitle, const uint8_t *subtitle_ptr, uint64_t subtitle_len,
    uint32_t has_identifier, const uint8_t *identifier_ptr, uint64_t identifier_len,
    uint32_t sound, const uint8_t *actions_ptr, uint64_t actions_len
) {
    if (has_subtitle == 0u && subtitle_len != 0) return BLOOD_DESKTOP_ERR_INVALID_ARG;
    if (has_identifier == 0u && identifier_len != 0) return BLOOD_DESKTOP_ERR_INVALID_ARG;
    if (has_identifier != 0u && identifier_len == 0) return BLOOD_DESKTOP_ERR_INVALID_ARG;
    @autoreleasepool {
        NSString *title = nil;
        NSString *body = nil;
        NSString *subtitle = nil;
        NSString *identifier = nil;
        if (!desktop_copy_utf8(title_ptr, title_len, true, BLOOD_DESKTOP_MAX_INPUT_BYTES, &title) ||
            !desktop_copy_utf8(body_ptr, body_len, true, BLOOD_DESKTOP_MAX_INPUT_BYTES, &body)) {
            return BLOOD_DESKTOP_ERR_INVALID_ARG;
        }
        if (has_subtitle != 0u) {
            if (!desktop_copy_utf8(subtitle_ptr, subtitle_len, true, BLOOD_DESKTOP_MAX_INPUT_BYTES, &subtitle)) {
                return BLOOD_DESKTOP_ERR_INVALID_ARG;
            }
        }
        if (has_identifier != 0u) {
            if (!desktop_copy_utf8(identifier_ptr, identifier_len, false, BLOOD_DESKTOP_MAX_INPUT_BYTES, &identifier) ||
                identifier == nil || identifier.length == 0) {
                return BLOOD_DESKTOP_ERR_INVALID_ARG;
            }
        }
        /* Guard before touching UNUserNotificationCenter: unbundled CLI binaries otherwise raise
         * NSInternalInconsistencyException inside +currentNotificationCenter. */
        if (!desktop_can_use_notifications()) {
            return BLOOD_DESKTOP_ERR_NO_BUNDLE;
        }
        UNNotificationCategory *category = nil;
        if (actions_ptr != NULL && actions_len > 0u) {
            NSMutableString *key = [NSMutableString stringWithString:@"termy."];
            NSArray<UNNotificationAction *> *actions = desktop_parse_actions(actions_ptr, actions_len, key);
            if (actions == nil) return BLOOD_DESKTOP_ERR_INVALID_ARG;
            category = [UNNotificationCategory categoryWithIdentifier:key actions:actions intentIdentifiers:@[] options:0];
        }
        /* Build the immutable request from ARC-owned NSStrings before any async dispatch. */
        UNNotificationRequest *req = nil;
        @try {
            UNMutableNotificationContent *content = [[UNMutableNotificationContent alloc] init];
            content.title = title;
            content.body = body;
            if (subtitle != nil) content.subtitle = subtitle;
            if (sound != 0u) content.sound = [UNNotificationSound defaultSound];
            if (category != nil) content.categoryIdentifier = category.identifier;
            NSString *reqId = (identifier != nil) ? identifier : [[NSUUID UUID] UUIDString];
            req = [UNNotificationRequest requestWithIdentifier:reqId content:content trigger:nil];
        } @catch (__unused NSException *ex) {
            return BLOOD_DESKTOP_ERR_FAILED;
        }
        if (req == nil) return BLOOD_DESKTOP_ERR_FAILED;
        if ([NSThread isMainThread]) {
            if (category != nil) desktop_register_category_on_main(category);
            return desktop_notify_on_main(req);
        }
        dispatch_async(dispatch_get_main_queue(), ^{
            @autoreleasepool {
                if (category != nil) desktop_register_category_on_main(category);
                (void)desktop_notify_on_main(req);
            }
        });
        return BLOOD_DESKTOP_OK;
    }
}

/* Must run exclusively on the main queue/thread. */
static int32_t desktop_dismiss_notification_on_main(NSString *identifier) {
    if (g_pending_notifs != nil) {
        NSUInteger i = g_pending_notifs.count;
        while (i > 0) {
            i--;
            if ([g_pending_notifs[i].identifier isEqualToString:identifier]) {
                [g_pending_notifs removeObjectAtIndex:i];
            }
        }
    }
    UNUserNotificationCenter *center = nil;
    NSArray<NSString *> *ids = @[identifier];
    @try {
        center = desktop_notification_center();
        if (center == nil) {
            atomic_store_explicit(&g_notif_delegate_installed, false, memory_order_release);
            return BLOOD_DESKTOP_ERR_FAILED;
        }
        [center removePendingNotificationRequestsWithIdentifiers:ids];
        [center removeDeliveredNotificationsWithIdentifiers:ids];
        return BLOOD_DESKTOP_OK;
    } @catch (__unused NSException *ex) {
        return BLOOD_DESKTOP_ERR_FAILED;
    }
}

int32_t blood_ui_desktop_dismiss_notification(const uint8_t *identifier_ptr, uint64_t identifier_len) {
    if (identifier_len == 0) return BLOOD_DESKTOP_ERR_INVALID_ARG;
    @autoreleasepool {
        NSString *identifier = nil;
        if (!desktop_copy_utf8(identifier_ptr, identifier_len, false, BLOOD_DESKTOP_MAX_INPUT_BYTES, &identifier) ||
            identifier == nil || identifier.length == 0) {
            return BLOOD_DESKTOP_ERR_INVALID_ARG;
        }
        if (!desktop_can_use_notifications()) {
            return BLOOD_DESKTOP_ERR_NO_BUNDLE;
        }
        if ([NSThread isMainThread]) {
            return desktop_dismiss_notification_on_main(identifier);
        }
        dispatch_async(dispatch_get_main_queue(), ^{
            @autoreleasepool {
                (void)desktop_dismiss_notification_on_main(identifier);
            }
        });
        return BLOOD_DESKTOP_OK;
    }
}

int32_t blood_ui_desktop_poll_notification_click(uint64_t *out_token, uint64_t *out_len) {
    if (out_token == NULL || out_len == NULL || out_token == out_len) return BLOOD_DESKTOP_ERR_INVALID_ARG;
    *out_token = 0;
    *out_len = 0;
    @autoreleasepool {
        if (!desktop_can_use_notifications()) {
            return BLOOD_DESKTOP_ERR_NO_BUNDLE;
        }
        int32_t install_rc = desktop_ensure_notif_delegate_sync();
        if (install_rc != BLOOD_DESKTOP_OK) {
            return install_rc;
        }

        int32_t rc = BLOOD_DESKTOP_OK;
        uint64_t tok = 0;
        uint64_t len = 0;
        NSData *head = nil;
        /* Hold `g_notif_clicks_mu` across `desktop_slot_store_bounded` (strict leaf `g_slots_mu`)
         * so concurrent failed polls cannot invert FIFO order via remove-then-restore. */
        pthread_mutex_lock(&g_notif_clicks_mu);
        @try {
            if (g_notif_clicks != nil && g_notif_clicks.count > 0) {
                head = g_notif_clicks[0];
                if (desktop_slot_store_bounded(head.bytes, head.length, BLOOD_DESKTOP_MAX_INPUT_BYTES, &tok, &len)) {
                    [g_notif_clicks removeObjectAtIndex:0];
                } else {
                    rc = BLOOD_DESKTOP_ERR_FAILED;
                }
            }
        } @catch (__unused NSException *ex) {
            rc = BLOOD_DESKTOP_ERR_FAILED;
        } @finally {
            pthread_mutex_unlock(&g_notif_clicks_mu);
        }
        if (rc != BLOOD_DESKTOP_OK) {
            blood_ui_desktop_result_free(tok);
            return rc;
        }
        *out_token = tok;
        *out_len = len;
        return BLOOD_DESKTOP_OK;
    }
}

#ifdef BLOOD_UI_DESKTOP_TESTING
void blood_ui_desktop_test_set_notification_center(id _Nullable center) {
    g_test_use_notif_center = true;
    g_test_notif_center = center;
}

void blood_ui_desktop_test_set_has_bundle(int state) {
    atomic_store_explicit(&g_test_has_bundle, state, memory_order_release);
}

void blood_ui_desktop_test_set_has_app(int state) {
    atomic_store_explicit(&g_test_has_app, state, memory_order_release);
}

void blood_ui_desktop_test_set_delegate_install_timeout_ns(int64_t timeout_ns) {
    atomic_store_explicit(&g_test_install_timeout_ns, timeout_ns, memory_order_release);
}

uint64_t blood_ui_desktop_test_delegate_install_dispatches(void) {
    return atomic_load_explicit(&g_test_install_dispatches, memory_order_acquire);
}

void blood_ui_desktop_test_set_pasteboard(id _Nullable pasteboard) {
    g_test_use_pasteboard = true;
    g_test_pasteboard = pasteboard;
}

void blood_ui_desktop_test_set_url_opener(BOOL (^ _Nullable opener)(NSURL * _Nonnull url)) {
    g_test_url_opener = [opener copy];
}

void blood_ui_desktop_test_set_file_revealer(void (^ _Nullable revealer)(NSURL * _Nonnull url)) {
    g_test_file_revealer = [revealer copy];
}

void blood_ui_desktop_test_reset(void) {
    ++g_notif_auth_epoch;
    g_notif_auth_in_flight = false;
    g_pending_notifs = nil;
    g_notif_delegate = nil;
    atomic_fetch_add_explicit(&g_test_install_epoch, 1u, memory_order_acq_rel);
    atomic_store_explicit(&g_notif_delegate_installed, false, memory_order_release);
    pthread_mutex_lock(&g_notif_install_mu);
    g_notif_delegate_install_wait = nil;
    pthread_mutex_unlock(&g_notif_install_mu);
    pthread_mutex_lock(&g_notif_clicks_mu);
    g_notif_clicks = nil;
    pthread_mutex_unlock(&g_notif_clicks_mu);
    pthread_mutex_lock(&g_slots_mu);
    for (int i = 0; i < BLOOD_DESKTOP_SLOT_CAP; i++) {
        free(g_slots[i].data);
        g_slots[i].token = 0;
        g_slots[i].data = NULL;
        g_slots[i].len = 0;
    }
    g_next_token = 1;
    pthread_mutex_unlock(&g_slots_mu);
    g_test_use_notif_center = false;
    g_test_notif_center = nil;
    atomic_store_explicit(&g_test_has_bundle, -1, memory_order_release);
    atomic_store_explicit(&g_test_has_app, -1, memory_order_release);
    atomic_store_explicit(&g_test_install_timeout_ns, -1, memory_order_release);
    atomic_store_explicit(&g_test_install_dispatches, 0u, memory_order_release);
    g_test_use_pasteboard = false;
    g_test_pasteboard = nil;
    g_test_url_opener = nil;
    g_test_file_revealer = nil;
}
#endif

/* ---- Clipboard file URLs & PNG images ---- */

int32_t blood_ui_desktop_clipboard_read_files(uint64_t *out_token, uint64_t *out_len) {
    if (out_token == NULL || out_len == NULL || out_token == out_len) return BLOOD_DESKTOP_ERR_INVALID_ARG;
    *out_token = 0;
    *out_len = 0;
    @autoreleasepool {
        BOOL is_main = [NSThread isMainThread];
        if (!is_main && !desktop_has_app()) return BLOOD_DESKTOP_ERR_NO_APP;

        __block int32_t status = BLOOD_DESKTOP_ERR_FAILED;
        __block uint64_t tok = 0;
        __block uint64_t total_len = 0;
        dispatch_block_t blk = ^{
            @autoreleasepool {
                NSMutableData *buf = nil;
                NSMutableData *encoded = nil;
                @try {
                    NSPasteboard *pb = desktop_pasteboard();
                    if (pb == nil) {
                        status = BLOOD_DESKTOP_ERR_FAILED;
                        return;
                    }
                    NSArray *urls = [pb readObjectsForClasses:@[[NSURL class]]
                                                      options:@{NSPasteboardURLReadingFileURLsOnlyKey: @YES}];
                    if (urls == nil || urls.count == 0) {
                        status = BLOOD_DESKTOP_OK;
                        return;
                    }
                    buf = [NSMutableData data];
                    for (id obj in urls) {
                        if (![obj isKindOfClass:[NSURL class]]) continue;
                        NSURL *u = (NSURL *)obj;
                        if (!u.isFileURL) continue;
                        NSURL *resolved = u.isFileReferenceURL ? u.filePathURL : u;
                        if (resolved == nil) continue;
                        if (!desktop_append_file_url_path(buf, resolved)) {
                            status = BLOOD_DESKTOP_ERR_FAILED;
                            return;
                        }
                    }
                    encoded = buf;
                    status = BLOOD_DESKTOP_OK;
                } @catch (__unused NSException *ex) {
                    encoded = nil;
                    status = BLOOD_DESKTOP_ERR_FAILED;
                }
                if (status == BLOOD_DESKTOP_OK && encoded != nil && encoded.length > 0) {
                    if (!desktop_slot_store_bounded(encoded.bytes, encoded.length, BLOOD_DESKTOP_MAX_RESULT_BYTES, &tok, &total_len)) {
                        status = BLOOD_DESKTOP_ERR_FAILED;
                    }
                }
            }
        };
        if (is_main) {
            blk();
        } else {
            dispatch_sync(dispatch_get_main_queue(), blk);
        }
        *out_token = tok;
        *out_len = total_len;
        return status;
    }
}

int32_t blood_ui_desktop_clipboard_write_files(const uint8_t *paths_nul, uint64_t paths_nul_len) {
    @autoreleasepool {
        NSArray<NSURL *> *urls = nil;
        if (!desktop_parse_nul_file_urls(paths_nul, paths_nul_len, &urls)) {
            return BLOOD_DESKTOP_ERR_INVALID_ARG;
        }
        BOOL is_main = [NSThread isMainThread];
        if (!is_main && !desktop_has_app()) return BLOOD_DESKTOP_ERR_NO_APP;

        __block int32_t status = BLOOD_DESKTOP_ERR_FAILED;
        dispatch_block_t blk = ^{
            @autoreleasepool {
                @try {
                    NSPasteboard *pb = desktop_pasteboard();
                    if (pb == nil) {
                        status = BLOOD_DESKTOP_ERR_FAILED;
                        return;
                    }
                    [pb clearContents];
                    status = [pb writeObjects:urls] ? BLOOD_DESKTOP_OK : BLOOD_DESKTOP_ERR_FAILED;
                } @catch (__unused NSException *ex) {
                    status = BLOOD_DESKTOP_ERR_FAILED;
                }
            }
        };
        if (is_main) {
            blk();
        } else {
            dispatch_sync(dispatch_get_main_queue(), blk);
        }
        return status;
    }
}

#define BLOOD_DESKTOP_MAX_TIFF_DIM    ((NSInteger)16384)
#define BLOOD_DESKTOP_MAX_TIFF_PIXELS 67108864ULL

int32_t blood_ui_desktop_clipboard_read_png(uint64_t *out_token, uint64_t *out_len) {
    if (out_token == NULL || out_len == NULL || out_token == out_len) return BLOOD_DESKTOP_ERR_INVALID_ARG;
    *out_token = 0;
    *out_len = 0;
    @autoreleasepool {
        BOOL is_main = [NSThread isMainThread];
        if (!is_main && !desktop_has_app()) return BLOOD_DESKTOP_ERR_NO_APP;

        __block int32_t status = BLOOD_DESKTOP_ERR_FAILED;
        __block uint64_t tok = 0;
        __block uint64_t total_len = 0;
        dispatch_block_t blk = ^{
            @autoreleasepool {
                NSData *d = nil;
                NSData *tiff = nil;
                NSBitmapImageRep *rep = nil;
                NSData *conv = nil;
                NSData *png = nil;
                @try {
                    NSPasteboard *pb = desktop_pasteboard();
                    if (pb == nil) {
                        status = BLOOD_DESKTOP_ERR_FAILED;
                        return;
                    }
                    d = [pb dataForType:NSPasteboardTypePNG];
                    if (d != nil && d.length > 0) {
                        if ((uint64_t)d.length > BLOOD_DESKTOP_MAX_CLIPBOARD_PNG_BYTES) {
                            status = BLOOD_DESKTOP_ERR_FAILED;
                            return;
                        }
                        png = d;
                        status = BLOOD_DESKTOP_OK;
                    } else {
                        tiff = [pb dataForType:NSPasteboardTypeTIFF];
                        if (tiff == nil || tiff.length == 0) {
                            status = BLOOD_DESKTOP_OK;
                            return;
                        }
                        if ((uint64_t)tiff.length > BLOOD_DESKTOP_MAX_CLIPBOARD_TIFF_BYTES) {
                            status = BLOOD_DESKTOP_ERR_FAILED;
                            return;
                        }
                        rep = [NSBitmapImageRep imageRepWithData:tiff];
                        if (rep == nil ||
                            rep.pixelsWide <= 0 || rep.pixelsHigh <= 0 ||
                            rep.pixelsWide > BLOOD_DESKTOP_MAX_TIFF_DIM ||
                            rep.pixelsHigh > BLOOD_DESKTOP_MAX_TIFF_DIM ||
                            (uint64_t)rep.pixelsWide * (uint64_t)rep.pixelsHigh > BLOOD_DESKTOP_MAX_TIFF_PIXELS) {
                            status = BLOOD_DESKTOP_ERR_FAILED;
                            return;
                        }
                        conv = [rep representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
                        if (conv == nil || conv.length == 0 ||
                            (uint64_t)conv.length > BLOOD_DESKTOP_MAX_CLIPBOARD_PNG_BYTES) {
                            status = BLOOD_DESKTOP_ERR_FAILED;
                            return;
                        }
                        png = conv;
                        status = BLOOD_DESKTOP_OK;
                    }
                } @catch (__unused NSException *ex) {
                    png = nil;
                    status = BLOOD_DESKTOP_ERR_FAILED;
                }
                if (status == BLOOD_DESKTOP_OK && png != nil && png.length > 0) {
                    if (!desktop_slot_store_bounded(png.bytes, png.length, BLOOD_DESKTOP_MAX_CLIPBOARD_PNG_BYTES, &tok, &total_len)) {
                        status = BLOOD_DESKTOP_ERR_FAILED;
                    }
                }
            }
        };
        if (is_main) {
            blk();
        } else {
            dispatch_sync(dispatch_get_main_queue(), blk);
        }
        *out_token = tok;
        *out_len = total_len;
        return status;
    }
}

int32_t blood_ui_desktop_clipboard_write_png(const uint8_t *png, uint64_t png_len) {
    if (png == NULL || png_len == 0 ||
        png_len > (uint64_t)SIZE_MAX || png_len > (uint64_t)NSUIntegerMax ||
        png_len > BLOOD_DESKTOP_MAX_CLIPBOARD_PNG_BYTES) {
        return BLOOD_DESKTOP_ERR_INVALID_ARG;
    }
    @autoreleasepool {
        BOOL is_main = [NSThread isMainThread];
        if (!is_main && !desktop_has_app()) return BLOOD_DESKTOP_ERR_NO_APP;

        NSData *data = [NSData dataWithBytes:png length:(NSUInteger)png_len];
        if (data == nil) return BLOOD_DESKTOP_ERR_FAILED;
        __block int32_t status = BLOOD_DESKTOP_ERR_FAILED;
        dispatch_block_t blk = ^{
            @autoreleasepool {
                @try {
                    NSPasteboard *pb = desktop_pasteboard();
                    if (pb == nil) {
                        status = BLOOD_DESKTOP_ERR_FAILED;
                        return;
                    }
                    [pb clearContents];
                    status = [pb setData:data forType:NSPasteboardTypePNG] ? BLOOD_DESKTOP_OK : BLOOD_DESKTOP_ERR_FAILED;
                } @catch (__unused NSException *ex) {
                    status = BLOOD_DESKTOP_ERR_FAILED;
                }
            }
        };
        if (is_main) {
            blk();
        } else {
            dispatch_sync(dispatch_get_main_queue(), blk);
        }
        return status;
    }
}
