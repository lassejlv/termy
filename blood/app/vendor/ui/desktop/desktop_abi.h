/* Shared C ABI for `pkg/ui_desktop` (`namespace ui.desktop`).
 *
 * Implemented on macOS in `mac/desktop_mac.m` and stubbed (returning
 * `BLOOD_DESKTOP_ERR_UNSUPPORTED`) on Linux and Windows in `desktop_stub.c`.
 * Blood validates inputs (including strict URL scheme filtering and embedded
 * NUL checks) before crossing FFI; the macOS implementation repeats length,
 * overflow, NUL, and scheme checks as defense-in-depth.
 */
#ifndef BLOOD_UI_DESKTOP_ABI_H
#define BLOOD_UI_DESKTOP_ABI_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Status codes returned by `blood_ui_desktop_*` operations. */
#define BLOOD_DESKTOP_OK              0
#define BLOOD_DESKTOP_CANCELLED       1
#define BLOOD_DESKTOP_ERR_UNSUPPORTED (-1)
#define BLOOD_DESKTOP_ERR_INVALID_URL (-2)
#define BLOOD_DESKTOP_ERR_INVALID_ARG (-3)
#define BLOOD_DESKTOP_ERR_FAILED      (-4)
#define BLOOD_DESKTOP_ERR_NO_APP      (-5)
#define BLOOD_DESKTOP_ERR_NO_BUNDLE   (-6)

/* Bitflags for `blood_ui_desktop_open_files`. */
#define BLOOD_DESKTOP_OPEN_FILES      1u
#define BLOOD_DESKTOP_OPEN_DIRS       2u
#define BLOOD_DESKTOP_OPEN_MULTI      4u

/* Defensive byte and queue caps across the FFI boundary. */
#define BLOOD_DESKTOP_MAX_INPUT_BYTES          ((uint64_t)1048576u)
#define BLOOD_DESKTOP_MAX_URL_BYTES            ((uint64_t)65536u)
#define BLOOD_DESKTOP_MAX_RESULT_BYTES         ((uint64_t)16777216u)
#define BLOOD_DESKTOP_MAX_CLIPBOARD_PNG_BYTES  ((uint64_t)67108864u)
#define BLOOD_DESKTOP_MAX_CLIPBOARD_TIFF_BYTES ((uint64_t)134217728u)
#define BLOOD_DESKTOP_NOTIF_CLICK_CAP          64u

/* Opens a modal file/directory picker.
 *
 * `exts_nl` is an optional newline-separated list of bare filename extensions
 * (without `.`, ASCII whitespace/controls, or path separators). `out_token` and `out_len` must be non-NULL and
 * distinct. On `BLOOD_DESKTOP_OK`, `*out_token` and `*out_len` describe a
 * NUL-separated UTF-8 path buffer held by the host until released with
 * `blood_ui_desktop_result_free(*out_token)` (`0` when empty).
 *
 * Threading (macOS): returns `BLOOD_DESKTOP_ERR_NO_APP` before synchronizing if
 * `NSApp` is nil. Once `NSApp` exists, off-main-thread calls synchronize with
 * the main queue and require an actively drained main run loop (the main thread
 * must not block joining the calling worker thread).
 */
int32_t blood_ui_desktop_open_files(
    const uint8_t *title, uint64_t title_len,
    const uint8_t *prompt, uint64_t prompt_len,
    const uint8_t *dir, uint64_t dir_len,
    const uint8_t *exts_nl, uint64_t exts_nl_len,
    uint32_t flags,
    uint64_t *out_token,
    uint64_t *out_len
);

/* Opens a modal save-file dialog.
 *
 * `out_token` and `out_len` must be non-NULL and distinct. On
 * `BLOOD_DESKTOP_OK`, `*out_token` and `*out_len` describe a single UTF-8
 * destination path held by the host until `blood_ui_desktop_result_free`.
 *
 * Threading (macOS): same main-run-loop contract as `blood_ui_desktop_open_files`.
 */
int32_t blood_ui_desktop_save_file(
    const uint8_t *title, uint64_t title_len,
    const uint8_t *prompt, uint64_t prompt_len,
    const uint8_t *dir, uint64_t dir_len,
    const uint8_t *default_name, uint64_t default_name_len,
    const uint8_t *exts_nl, uint64_t exts_nl_len,
    uint64_t *out_token,
    uint64_t *out_len
);

/* Copies the full result buffer for `token` into `out[0..out_cap]`.
 * Returns the byte count written on success, or `0` on invalid token or short buffer.
 */
uint64_t blood_ui_desktop_result_copy(uint64_t token, uint8_t *out, uint64_t out_cap);

/* Releases a result buffer returned by any token-producing `blood_ui_desktop_*` call. No-op for `0`. */
void blood_ui_desktop_result_free(uint64_t token);

/* Sets (`has_label != 0`) or clears (`has_label == 0` or `label_len == 0`) the dock badge.
 * Off-main-thread calls validate/copy synchronously and return immediately upon queueing on the main queue.
 */
int32_t blood_ui_desktop_set_dock_badge(uint32_t has_label, const uint8_t *label, uint64_t label_len);

/* Opens a validated `https://`, `http://`, or `mailto:` URL in the OS handler without a shell.
 * Off-main-thread calls validate/copy synchronously and return immediately upon queueing on the main queue.
 */
int32_t blood_ui_desktop_open_url(const uint8_t *url, uint64_t url_len);

/* Reveals an existing absolute file or directory path in the system file manager without
 * executing it. `path` must be non-empty valid UTF-8 with no embedded NUL (at most
 * `BLOOD_DESKTOP_MAX_INPUT_BYTES`). macOS requires a leading `/` and returns
 * `BLOOD_DESKTOP_ERR_NO_APP` when `NSApp` is nil (before queueing off-main-thread work);
 * Windows requires a drive-letter (`C:\` or `C:/`) prefix (UNC and device prefixes `\\...` are rejected).
 * Off-main-thread calls on macOS validate/copy synchronously and return immediately upon
 * queueing on the main queue.
 */
int32_t blood_ui_desktop_reveal_file(const uint8_t *path, uint64_t path_len);

/* Posts a local user notification. Requires a bundled macOS `.app` with a bundle identifier.
 * When `has_identifier != 0`, `identifier` must be non-empty valid UTF-8 with no embedded NUL
 * (at most `BLOOD_DESKTOP_MAX_INPUT_BYTES`) and is used as the request identifier returned by
 * `blood_ui_desktop_poll_notification_click` when clicked; otherwise a UUID is generated.
 * On macOS, takes exclusive ownership of `UNUserNotificationCenter.delegate` (replacing any
 * prior delegate) when the center is non-nil. Authorization checks, permission prompts, and
 * delivery run asynchronously without blocking the caller: `BLOOD_DESKTOP_OK` indicates the
 * request passed validation and bundle checks and was queued (not that permission was granted
 * or the notification was displayed). When permission is denied, queued notifications are
 * dropped without re-prompting, and subsequent calls recheck notification settings so delivery
 * resumes once permission is restored (or re-prompts if reset to not determined). Off-main-thread
 * calls validate/copy synchronously and return immediately upon queueing on the main queue.
 */
int32_t blood_ui_desktop_notify(
    const uint8_t *title, uint64_t title_len,
    const uint8_t *body, uint64_t body_len,
    uint32_t has_subtitle, const uint8_t *subtitle, uint64_t subtitle_len,
    uint32_t has_identifier, const uint8_t *identifier, uint64_t identifier_len
);

/* Termy: `blood_ui_desktop_notify` with a choice of sound and buttons. `actions` holds each button's
 * identifier and its label, every string ended by a zero byte; at most ten show. A click
 * is queued as before, and also posted on the main thread as the NSNotification
 * `BLOOD_DESKTOP_NOTIF_CLICKED`, with "id" and "action" (empty for the body) in its userInfo.
 */
#define BLOOD_DESKTOP_NOTIF_CLICKED "BloodDesktopNotificationClicked"
int32_t blood_ui_desktop_notify_with(
    const uint8_t *title, uint64_t title_len,
    const uint8_t *body, uint64_t body_len,
    uint32_t has_subtitle, const uint8_t *subtitle, uint64_t subtitle_len,
    uint32_t has_identifier, const uint8_t *identifier, uint64_t identifier_len,
    uint32_t sound, const uint8_t *actions, uint64_t actions_len
);

/* Dismisses any pending or delivered local notification matching `identifier`.
 * `identifier` must be non-empty valid UTF-8 with no embedded NUL (at most
 * `BLOOD_DESKTOP_MAX_INPUT_BYTES`). On macOS, requires a bundled `.app` with a bundle
 * identifier (returning `BLOOD_DESKTOP_ERR_NO_BUNDLE` otherwise), removes matching entries
 * from the in-flight pending queue, and removes matching pending and delivered requests from
 * `UNUserNotificationCenter`. Off-main-thread calls validate/copy synchronously and return
 * immediately upon queueing on the main queue.
 */
int32_t blood_ui_desktop_dismiss_notification(const uint8_t *identifier, uint64_t identifier_len);

/* Pops the oldest clicked notification identifier from the bounded FIFO queue
 * (`BLOOD_DESKTOP_NOTIF_CLICK_CAP`, dropping oldest on overflow). `out_token` and
 * `out_len` must be non-NULL and distinct. Returns `BLOOD_DESKTOP_OK` with
 * `*out_token == 0` and `*out_len == 0` when no click is queued.
 * On macOS, requires a bundled `.app` and installs the delegate exclusively if not yet attached;
 * call before app launch finishes to capture cold-start notification clicks.
 *
 * Threading (macOS): call on the main thread during startup or while the main queue is being
 * drained; never call from a worker thread joined synchronously on an unpumped main thread.
 * Before the delegate is installed, off-main-thread calls return `BLOOD_DESKTOP_ERR_NO_APP`
 * if `NSApp` is nil, otherwise queue a single shared install on the main queue and wait up to
 * a bounded timeout, returning `BLOOD_DESKTOP_ERR_FAILED` if the main queue does not service
 * installation in time. Once installed, off-main-thread calls read the queue without waiting
 * on the main queue.
 */
int32_t blood_ui_desktop_poll_notification_click(
    uint64_t *out_token,
    uint64_t *out_len
);

/* Reads file-URL paths from the system clipboard as a NUL-separated UTF-8 buffer (at most
 * `BLOOD_DESKTOP_MAX_RESULT_BYTES`), held until `blood_ui_desktop_result_free(*out_token)`.
 * `out_token` and `out_len` must be non-NULL and distinct. Returns `BLOOD_DESKTOP_OK` with
 * `*out_token == 0` and `*out_len == 0` when no file URLs are present.
 *
 * On macOS, unresolvable file-reference URLs are skipped.
 * Threading (macOS): off-main-thread calls return `BLOOD_DESKTOP_ERR_NO_APP` if `NSApp` is nil
 * before synchronizing with the main queue.
 */
int32_t blood_ui_desktop_clipboard_read_files(
    uint64_t *out_token,
    uint64_t *out_len
);

/* Writes a non-empty NUL-separated list of non-empty UTF-8 file paths (aggregate length at most
 * `BLOOD_DESKTOP_MAX_RESULT_BYTES`, each path at most `BLOOD_DESKTOP_MAX_INPUT_BYTES`) to the
 * system clipboard, clearing prior contents.
 *
 * On macOS, relative paths are resolved against the process working directory.
 * Threading (macOS): same off-main-thread `NSApp` guard as `blood_ui_desktop_clipboard_read_files`.
 */
int32_t blood_ui_desktop_clipboard_write_files(
    const uint8_t *paths_nul, uint64_t paths_nul_len
);

/* Reads PNG image bytes from the system clipboard (falling back to TIFF converted to PNG on macOS),
 * capped at `BLOOD_DESKTOP_MAX_CLIPBOARD_PNG_BYTES` (64 MiB), held until `blood_ui_desktop_result_free`.
 * `out_token` and `out_len` must be non-NULL and distinct. Returns `BLOOD_DESKTOP_OK` with
 * `*out_token == 0` and `*out_len == 0` when no image is present.
 *
 * Threading (macOS): same off-main-thread `NSApp` guard as `blood_ui_desktop_clipboard_read_files`.
 */
int32_t blood_ui_desktop_clipboard_read_png(
    uint64_t *out_token,
    uint64_t *out_len
);

/* Writes non-empty PNG image bytes (at most `BLOOD_DESKTOP_MAX_CLIPBOARD_PNG_BYTES`) to the
 * system clipboard, clearing prior contents.
 *
 * Threading (macOS): same off-main-thread `NSApp` guard as `blood_ui_desktop_clipboard_read_files`.
 */
int32_t blood_ui_desktop_clipboard_write_png(
    const uint8_t *png, uint64_t png_len
);

#ifdef __cplusplus
}
#endif

#endif /* BLOOD_UI_DESKTOP_ABI_H */
