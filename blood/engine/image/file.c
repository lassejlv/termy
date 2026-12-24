/* What reading an image file or a shared memory object needs from the C library. Paths and names
 * are NUL-terminated. A negative result leaves the reason in errno. */
#ifdef __APPLE__
#define _DARWIN_C_SOURCE
#else
#define _GNU_SOURCE
#endif
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>

static int64_t put(const char *s, uint8_t *out, uint64_t cap) {
  size_t n = strlen(s);
  if (n > cap) {
    errno = ENAMETOOLONG;
    return -1;
  }
  memcpy(out, s, n);
  return (int64_t)n;
}

/* The path with every symlink resolved; its length. */
int64_t termy_engine_image_realpath(const uint8_t *path, uint8_t *out, uint64_t cap) {
  char *real = realpath((const char *)path, NULL);
  if (!real) return -1;
  int64_t n = put(real, out, cap);
  free(real);
  return n;
}

/* Never blocks, so a FIFO can't stall the terminal. */
int32_t termy_engine_image_open(const uint8_t *path) {
  int fd;
  do fd = open((const char *)path, O_RDONLY | O_CLOEXEC | O_NONBLOCK);
  while (fd < 0 && errno == EINTR);
  return fd;
}

int32_t termy_engine_image_close(int32_t fd) { return close(fd); }
int32_t termy_engine_image_unlink(const uint8_t *path) { return unlink((const char *)path); }

/* Linux passes the flags to openat: a FIFO there must not block either. */
int32_t termy_engine_image_shm_open(const uint8_t *name) {
#ifdef __linux__
  return shm_open((const char *)name, O_RDONLY | O_NONBLOCK, 0);
#else
  return shm_open((const char *)name, O_RDONLY, 0);
#endif
}

int32_t termy_engine_image_shm_unlink(const uint8_t *name) { return shm_unlink((const char *)name); }

/* Size of an open object, and whether it is a regular file. */
int64_t termy_engine_image_stat(int32_t fd, int32_t *regular) {
  struct stat st;
  if (fstat(fd, &st) != 0) return -1;
  *regular = S_ISREG(st.st_mode);
  return (int64_t)st.st_size;
}

/* Fills `out` from `offset`; how much came before the end of the file. */
int64_t termy_engine_image_read(int32_t fd, uint8_t *out, uint64_t len, uint64_t offset) {
  uint64_t done = 0;
  while (done < len) {
    ssize_t n = pread(fd, out + done, len - done, (off_t)(offset + done));
    if (n < 0 && errno == EINTR) continue;
    if (n < 0) return -1;
    if (n == 0) break;
    done += (uint64_t)n;
  }
  return (int64_t)done;
}

/* Copies `len` bytes from `start` out of a read-only mapping of the object up to their end (an
 * unaligned offset can't be mapped directly). `len` is not 0 and the range is inside the object. */
int32_t termy_engine_image_map(int32_t fd, uint8_t *out, uint64_t len, uint64_t start) {
  void *map = mmap(NULL, start + len, PROT_READ, MAP_SHARED, fd, 0);
  if (map == MAP_FAILED) return -1;
  memcpy(out, (const uint8_t *)map + start, len);
  munmap(map, start + len);
  return 0;
}

/* `std::env::temp_dir()`. */
int64_t termy_engine_image_temp_dir(uint8_t *out, uint64_t cap) {
  const char *dir = getenv("TMPDIR");
  if (dir) return put(dir, out, cap);
#ifdef __APPLE__
  char user[PATH_MAX];
  size_t n = confstr(_CS_DARWIN_USER_TEMP_DIR, user, sizeof user);
  if (n > 0 && n <= sizeof user) return put(user, out, cap);
#endif
  return put("/tmp", out, cap);
}

int64_t termy_engine_image_strerror(int32_t code, uint8_t *out, uint64_t cap) {
  char text[256];
#if defined(__GLIBC__)
  return put(strerror_r(code, text, sizeof text), out, cap);
#else
  strerror_r(code, text, sizeof text);
  return put(text, out, cap);
#endif
}
