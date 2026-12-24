/* Darwin (macOS and iOS) Keychain backend for `pkg/ui/desktop` (ARC only).
 *
 * Uses only `Foundation` and `Security` (no AppKit or UIKit imports) so the same
 * translation unit builds identically on macOS and iOS targets. All operations talk
 * directly to Security.framework with no in-memory plaintext cache.
 */
#include "keychain_darwin.h"

#import <Foundation/Foundation.h>
#import <Security/Security.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

#if !__has_feature(objc_arc)
#error "pkg/ui/desktop/darwin/keychain_darwin.m must be compiled with -fobjc-arc"
#endif

static NSString *cred_copy_key_utf8(const uint8_t *ptr, uint64_t len) {
    if (ptr == NULL || len == 0 ||
        len > (uint64_t)BLOOD_UI_CRED_MAX_KEY_BYTES ||
        len > (uint64_t)SIZE_MAX ||
        len > (uint64_t)NSUIntegerMax) {
        return nil;
    }
    size_t n = (size_t)len;
    if (memchr(ptr, 0, n) != NULL) {
        return nil;
    }
    return [[NSString alloc] initWithBytes:ptr
                                    length:(NSUInteger)n
                                  encoding:NSUTF8StringEncoding];
}

static bool cred_secret_len_valid(const uint8_t *ptr, uint64_t len) {
    return ptr != NULL &&
           len > 0 &&
           len <= (uint64_t)BLOOD_UI_CRED_MAX_SECRET_BYTES &&
           len <= (uint64_t)SIZE_MAX &&
           len <= (uint64_t)NSUIntegerMax;
}

static int32_t cred_map_osstatus(OSStatus status) {
    switch (status) {
        case errSecSuccess:
            return BLOOD_UI_CRED_OK;
        case errSecItemNotFound:
            return BLOOD_UI_CRED_ERR_NOT_FOUND;
        case errSecAuthFailed:
        case errSecInteractionNotAllowed:
        case errSecUserCanceled:
        case errSecNoAccessForItem:
        case errSecMissingEntitlement:
            return BLOOD_UI_CRED_ERR_ACCESS_DENIED;
        case errSecParam:
            return BLOOD_UI_CRED_ERR_INVALID_KEY;
        default:
            return BLOOD_UI_CRED_ERR_FAILED;
    }
}

static NSDictionary *cred_base_query(NSString *service, NSString *account) {
    return @{
        (__bridge id)kSecClass: (__bridge id)kSecClassGenericPassword,
        (__bridge id)kSecAttrService: service,
        (__bridge id)kSecAttrAccount: account,
    };
}

int32_t blood_ui_desktop_cred_get(
    const uint8_t *svc, uint64_t svc_len,
    const uint8_t *acct, uint64_t acct_len,
    uint8_t *out, uint64_t out_cap,
    uint64_t *out_len
) {
    if (out_len == NULL) {
        return BLOOD_UI_CRED_ERR_FAILED;
    }
    *out_len = 0;

    @autoreleasepool {
        NSString *service = cred_copy_key_utf8(svc, svc_len);
        NSString *account = cred_copy_key_utf8(acct, acct_len);
        if (service == nil || account == nil) {
            return BLOOD_UI_CRED_ERR_INVALID_KEY;
        }

        NSDictionary *query = @{
            (__bridge id)kSecClass: (__bridge id)kSecClassGenericPassword,
            (__bridge id)kSecAttrService: service,
            (__bridge id)kSecAttrAccount: account,
            (__bridge id)kSecReturnData: @YES,
            (__bridge id)kSecMatchLimit: (__bridge id)kSecMatchLimitOne,
        };

        CFTypeRef result = NULL;
        OSStatus status = SecItemCopyMatching((__bridge CFDictionaryRef)query, &result);
        if (status != errSecSuccess) {
            if (result != NULL) {
                CFRelease(result);
            }
            return cred_map_osstatus(status);
        }
        if (result == NULL) {
            return BLOOD_UI_CRED_ERR_FAILED;
        }

        id obj = (__bridge_transfer id)result;
        if (![obj isKindOfClass:[NSData class]]) {
            return BLOOD_UI_CRED_ERR_FAILED;
        }
        NSData *data = (NSData *)obj;
        uint64_t len = (uint64_t)data.length;
        if (len == 0 || len > (uint64_t)BLOOD_UI_CRED_MAX_SECRET_BYTES || data.bytes == NULL) {
            return BLOOD_UI_CRED_ERR_FAILED;
        }

        *out_len = len;
        if (out == NULL || out_cap < len) {
            return BLOOD_UI_CRED_ERR_BUFFER_TOO_SMALL;
        }
        memcpy(out, data.bytes, (size_t)len);
        return BLOOD_UI_CRED_OK;
    }
}

int32_t blood_ui_desktop_cred_set(
    const uint8_t *svc, uint64_t svc_len,
    const uint8_t *acct, uint64_t acct_len,
    const uint8_t *secret, uint64_t secret_len
) {
    @autoreleasepool {
        NSString *service = cred_copy_key_utf8(svc, svc_len);
        NSString *account = cred_copy_key_utf8(acct, acct_len);
        if (service == nil || account == nil) {
            return BLOOD_UI_CRED_ERR_INVALID_KEY;
        }
        if (!cred_secret_len_valid(secret, secret_len)) {
            return BLOOD_UI_CRED_ERR_INVALID_SECRET;
        }

        /* Borrow the caller's secret buffer directly for the synchronous SecItem* call
         * instead of copying plaintext into a second immutable heap buffer. */
        NSData *data = [NSData dataWithBytesNoCopy:(void *)(uintptr_t)secret
                                            length:(NSUInteger)secret_len
                                      freeWhenDone:NO];
        if (data == nil) {
            return BLOOD_UI_CRED_ERR_FAILED;
        }

        NSDictionary *query = cred_base_query(service, account);
        NSDictionary *update_attrs = @{
            (__bridge id)kSecValueData: data,
            (__bridge id)kSecAttrAccessible: (__bridge id)kSecAttrAccessibleAfterFirstUnlock,
        };

        OSStatus status = SecItemUpdate((__bridge CFDictionaryRef)query,
                                        (__bridge CFDictionaryRef)update_attrs);
        if (status == errSecItemNotFound) {
            NSDictionary *add_dict = @{
                (__bridge id)kSecClass: (__bridge id)kSecClassGenericPassword,
                (__bridge id)kSecAttrService: service,
                (__bridge id)kSecAttrAccount: account,
                (__bridge id)kSecValueData: data,
                (__bridge id)kSecAttrAccessible: (__bridge id)kSecAttrAccessibleAfterFirstUnlock,
            };
            status = SecItemAdd((__bridge CFDictionaryRef)add_dict, NULL);
            if (status == errSecDuplicateItem) {
                status = SecItemUpdate((__bridge CFDictionaryRef)query,
                                       (__bridge CFDictionaryRef)update_attrs);
            }
        }
        return cred_map_osstatus(status);
    }
}

int32_t blood_ui_desktop_cred_delete(
    const uint8_t *svc, uint64_t svc_len,
    const uint8_t *acct, uint64_t acct_len
) {
    @autoreleasepool {
        NSString *service = cred_copy_key_utf8(svc, svc_len);
        NSString *account = cred_copy_key_utf8(acct, acct_len);
        if (service == nil || account == nil) {
            return BLOOD_UI_CRED_ERR_INVALID_KEY;
        }

        NSDictionary *query = cred_base_query(service, account);
        OSStatus status = SecItemDelete((__bridge CFDictionaryRef)query);
        return cred_map_osstatus(status);
    }
}
