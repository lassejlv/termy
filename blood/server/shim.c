/* What is one for the whole process: which build it started from, and how its heap behaves. */
#ifdef __linux__
#include <malloc.h>
#endif
#include <pthread.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static uint8_t build[64];
static int64_t build_len = -1;

void termy_server_build_keep(const uint8_t *bytes, size_t len) {
  pthread_mutex_lock(&lock);
  if (build_len < 0) {
    if (len > sizeof build) len = 0;
    if (len) memcpy(build, bytes, len);
    build_len = (int64_t)len;
  }
  pthread_mutex_unlock(&lock);
}

int64_t termy_server_build_kept(uint8_t *out, size_t len) {
  pthread_mutex_lock(&lock);
  int64_t kept = build_len;
  if (kept > (int64_t)len) kept = 0;
  if (kept > 0) memcpy(out, build, (size_t)kept);
  pthread_mutex_unlock(&lock);
  return kept;
}

/* glibc raises the free memory each thread's heap may keep to twice the largest block ever freed,
 * so a host held tens of megabytes of history long after its panes had closed. A fixed limit also
 * stops the raising. */
void termy_server_give_memory_back(void) {
#ifdef __GLIBC__
  mallopt(M_TRIM_THRESHOLD, 1 << 20);
#endif
}
