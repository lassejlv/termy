/* What Blood cannot say: thread-local state, calling a stored C function pointer, and turning a
 * (pointer, length) or NUL-terminated argument into a slice. Symbols here stay hidden in the
 * shared library; only @export functions leave it. */
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

/* Runs `body` in a callback. A trap inside a callback ends the process with its message, which is
 * what panic=abort does to the Rust library; a trap directly in an @export function returns 0. */
uint32_t shim_call(uint32_t (*body)(void *ctx), void *ctx) { return body(ctx); }

uint32_t shim_with_bytes(uint32_t (*body)(void *ctx, const uint8_t *p, size_t len), void *ctx,
                         const uint8_t *p, uint64_t len) {
  return body(ctx, len ? p : NULL, len);
}

uint32_t shim_with_cstr(uint32_t (*body)(void *ctx, const uint8_t *p, size_t len), void *ctx,
                        const uint8_t *s) {
  return body(ctx, s, strlen((const char *)s));
}

void shim_fire(void (*f)(void *), void *data) { f(data); }

const void *shim_ptr(const uint64_t *p, size_t len) { return len ? p : NULL; }

static _Thread_local char *last_error;

void shim_set_error(const uint8_t *p, size_t len) {
  free(last_error);
  last_error = malloc(len + 1);
  if (!last_error) return;
  if (len) memcpy(last_error, p, len);
  last_error[len] = 0;
}

const uint8_t *shim_last_error(void) { return (const uint8_t *)(last_error ? last_error : ""); }
