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

void termy_engine_thread_set_name(const char *name);

/* Threads are kept for the next job instead of ending. Blood's runtime caches the blocks a thread
 * frees and hands that cache back only when one of its own threads ends, so a thread made here
 * would leave some 12 KiB behind each time. This way there are never more than were busy at once. */
struct job {
  void (*entry)(uint64_t);
  uint64_t arg;
  pthread_cond_t ended;
  int done, detached;
};

struct worker {
  struct job *job;
  pthread_cond_t wake;
  struct worker *next;
};

static pthread_mutex_t pool = PTHREAD_MUTEX_INITIALIZER;
static struct worker *idle;

static void free_job(struct job *j) {
  pthread_cond_destroy(&j->ended);
  free(j);
}

static void *work(void *p) {
  struct worker *self = p;
  pthread_mutex_lock(&pool);
  for (;;) {
    while (!self->job) pthread_cond_wait(&self->wake, &pool);
    struct job *j = self->job;
    pthread_mutex_unlock(&pool);
    j->entry(j->arg);
    termy_engine_thread_set_name("termy-idle");
    pthread_mutex_lock(&pool);
    self->job = NULL;
    self->next = idle;
    idle = self;
    j->done = 1;
    if (j->detached) free_job(j);
    else pthread_cond_signal(&j->ended);
  }
}

/* Caller holds `pool`. 0, or an errno. */
static int hire(struct job *j) {
  if (idle) {
    struct worker *w = idle;
    idle = w->next;
    w->job = j;
    pthread_cond_signal(&w->wake);
    return 0;
  }
  struct worker *w = calloc(1, sizeof *w);
  if (!w) return ENOMEM;
  pthread_cond_init(&w->wake, NULL);
  w->job = j;
  pthread_t thread;
  int err = pthread_create(&thread, NULL, work, w);
  if (err) {
    pthread_cond_destroy(&w->wake);
    free(w);
    return err;
  }
  pthread_detach(thread);
  return 0;
}

/* 0, or an errno; then `entry` never runs. */
int32_t termy_engine_thread_start(void (*entry)(uint64_t), uint64_t arg, uint64_t *id) {
  struct job *j = calloc(1, sizeof *j);
  if (!j) return ENOMEM;
  j->entry = entry;
  j->arg = arg;
  pthread_cond_init(&j->ended, NULL);
  pthread_mutex_lock(&pool);
  int err = hire(j);
  pthread_mutex_unlock(&pool);
  if (err) {
    free_job(j);
    return err;
  }
  *id = (uint64_t)(uintptr_t)j;
  return 0;
}

int32_t termy_engine_thread_join(uint64_t id) {
  struct job *j = (struct job *)(uintptr_t)id;
  pthread_mutex_lock(&pool);
  while (!j->done) pthread_cond_wait(&j->ended, &pool);
  pthread_mutex_unlock(&pool);
  free_job(j);
  return 0;
}

int32_t termy_engine_thread_detach(uint64_t id) {
  struct job *j = (struct job *)(uintptr_t)id;
  pthread_mutex_lock(&pool);
  j->detached = 1;
  if (j->done) free_job(j);
  pthread_mutex_unlock(&pool);
  return 0;
}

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
