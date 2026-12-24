/* The C the engine cannot do without: calling a stored C function pointer, and starting a thread
 * that outlives the function that started it. */
#define _GNU_SOURCE
#define _DARWIN_C_SOURCE
#include <errno.h>
#include <pthread.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>

void termy_engine_fire(void (*f)(void *), uint64_t data) { f((void *)(uintptr_t)data); }

struct start {
  void (*entry)(uint64_t);
  uint64_t arg;
};

static void *run(void *p) {
  struct start s = *(struct start *)p;
  free(p);
  s.entry(s.arg);
  return NULL;
}

/* 0, or an errno; then `entry` never runs. */
int32_t termy_engine_thread_start(void (*entry)(uint64_t), uint64_t arg, uint64_t *id) {
  struct start *s = malloc(sizeof *s);
  if (!s) return ENOMEM;
  *s = (struct start){entry, arg};
  pthread_t thread;
  int err = pthread_create(&thread, NULL, run, s);
  if (err) {
    free(s);
    return err;
  }
  *id = (uint64_t)(uintptr_t)thread;
  return 0;
}

int32_t termy_engine_thread_join(uint64_t id) { return pthread_join((pthread_t)(uintptr_t)id, NULL); }
int32_t termy_engine_thread_detach(uint64_t id) { return pthread_detach((pthread_t)(uintptr_t)id); }

void termy_engine_thread_set_name(const char *name) {
#ifdef __APPLE__
  pthread_setname_np(name);
#else
  pthread_setname_np(pthread_self(), name);
#endif
}

void termy_engine_tap(void (*f)(void *, const uint8_t *, size_t), uint64_t data, const uint8_t *bytes, size_t len) {
  f((void *)(uintptr_t)data, bytes, len);
}

void termy_engine_observe(void (*f)(void *, uint32_t, uint16_t, uint16_t, const uint8_t *, size_t), uint64_t data,
                          uint32_t kind, uint16_t cols, uint16_t rows, const uint8_t *bytes, size_t len) {
  f((void *)(uintptr_t)data, kind, cols, rows, bytes, len);
}
