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

void termy_ffi_copy_some(uint8_t *dst, const uint8_t *src, uint64_t len) { memcpy(dst, src, len); }

void termy_ffi_copy_out(uint8_t *dst, const uint8_t *src, size_t len) {
  if (len) memcpy(dst, src, len);
}

/* The address of a slice the engine owns, for a borrowed pointer. As a number: the compiler takes
 * a pointer it returned for a view of the slice. */
uint64_t termy_ffi_ptr(const uint8_t *p, size_t len) { return len ? (uintptr_t)p : 0; }
uint64_t termy_ffi_cells_ptr(const uint64_t *p, size_t len) { return len ? (uintptr_t)p : 0; }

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

/* A callback of the C host that runs on a session's IO thread. `token` names the session. */
struct io_callback {
  void (*wake)(void *userdata);
  void (*tap)(void *userdata, const uint8_t *bytes, size_t len);
  void *userdata;
  uint64_t token;
};

/* The session whose IO callback is running on this thread, 0 for none. */
static _Thread_local uint64_t in_io;

uint64_t termy_ffi_io_token(void) { return in_io; }

/* 0 without memory. Freed with termy_ffi_io_free. */
uint64_t termy_ffi_io_new(void (*wake)(void *), void (*tap)(void *, const uint8_t *, size_t),
                          uint8_t *userdata, uint64_t token) {
  struct io_callback *c = malloc(sizeof *c);
  if (c) *c = (struct io_callback){wake, tap, userdata, token};
  return (uint64_t)(uintptr_t)c;
}

void termy_ffi_io_free(uint64_t c) { free((void *)(uintptr_t)c); }

void termy_ffi_wake(void *data) {
  const struct io_callback *c = data;
  if (!c->wake) return;
  uint64_t outer = in_io;
  in_io = c->token;
  c->wake(c->userdata);
  in_io = outer;
}

void termy_ffi_tap(void *data, const uint8_t *bytes, size_t len) {
  const struct io_callback *c = data;
  uint64_t outer = in_io;
  in_io = c->token;
  c->tap(c->userdata, bytes, len);
  in_io = outer;
}

/* The sessions whose terminal this thread holds in a termy_session_with_terminal callback. */
struct held {
  uint64_t session;
  const struct held *outer;
};
static _Thread_local const struct held *held;

bool termy_ffi_holds(uint64_t session) {
  for (const struct held *h = held; h; h = h->outer)
    if (h->session == session) return true;
  return false;
}

void termy_ffi_with_terminal(void (*f)(void *terminal, void *userdata), uint64_t terminal,
                             uint8_t *userdata, uint64_t session) {
  struct held h = {session, held};
  held = &h;
  f((void *)(uintptr_t)terminal, userdata);
  held = h.outer;
}
