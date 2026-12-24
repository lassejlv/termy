/* What Blood cannot say: thread-local state, turning C's pointers into slices and back, the lock
 * around handles that several threads may use, and calling back into C. Symbols here stay hidden
 * in the shared library; only @export functions leave it. */
#include <pthread.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

/* Runs `body` in a callback. A trap inside a callback ends the process with its message, which is
 * what panic=abort does to the Rust library; a trap directly in an @export function returns 0. */
uint32_t termy_ffi_call(uint32_t (*body)(void *ctx), void *ctx) { return body(ctx); }

uint32_t termy_ffi_with_bytes(uint32_t (*body)(void *ctx, const uint8_t *p, size_t len), void *ctx,
                              const uint8_t *p, uint64_t len) {
  return body(ctx, len ? p : NULL, len);
}

uint64_t termy_ffi_strlen(const uint8_t *s) { return strlen((const char *)s); }

void termy_ffi_copy_in(uint8_t *dst, size_t len, const uint8_t *src) {
  if (len) memcpy(dst, src, len);
}

void termy_ffi_copy_out(uint8_t *dst, const uint8_t *src, size_t len) {
  if (len) memcpy(dst, src, len);
}

/* The address of a slice the engine owns, for a borrowed pointer. */
const void *termy_ffi_ptr(const uint8_t *p, size_t len) { return len ? p : NULL; }
const void *termy_ffi_cells_ptr(const uint64_t *p, size_t len) { return len ? p : NULL; }

static _Thread_local char *last_error;

/* A NUL inside the message becomes a space. */
void termy_ffi_set_error(const uint8_t *p, size_t len) {
  char *message = malloc(len + 1);
  if (message) {
    for (size_t i = 0; i < len; i++) message[i] = p[i] ? (char)p[i] : ' ';
    message[len] = 0;
  }
  free(last_error);
  last_error = message;
}

const uint8_t *termy_ffi_last_error(void) { return (const uint8_t *)(last_error ? last_error : ""); }

/* Configs, queries and sessions may be used from several threads at once, but a std.hot box opens
 * for one at a time. Held only while a handle's `Shared` is taken out of its box. */
static pthread_mutex_t handles = PTHREAD_MUTEX_INITIALIZER;

void termy_ffi_lock(void) { pthread_mutex_lock(&handles); }
void termy_ffi_unlock(void) { pthread_mutex_unlock(&handles); }
