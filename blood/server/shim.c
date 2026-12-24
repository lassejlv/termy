/* The one process-wide value of the server: which build this process started from. */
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
