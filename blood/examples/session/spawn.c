/* fork and exec: only async-signal-safe calls between them, which Blood code is not. */
#define _DEFAULT_SOURCE
#define _DARWIN_C_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <unistd.h>

/* `argv` holds NUL-terminated strings back to back. The child gets `slave` as its controlling
 * terminal and stdio. Returns the pid, or -errno. */
int32_t ex_session_spawn(const char *slave, const uint8_t *argv, size_t len) {
  size_t n = 0;
  for (size_t i = 0; i < len; i++) n += argv[i] == 0;
  char **vec = calloc(n + 1, sizeof *vec);
  if (!vec) return -ENOMEM;
  const char *at = (const char *)argv;
  for (size_t k = 0; k < n; k++, at += strlen(at) + 1) vec[k] = (char *)(uintptr_t)at;
  pid_t pid = fork();
  if (pid == 0) {
    int fd;
    if (setsid() < 0 || (fd = open(slave, O_RDWR)) < 0 || ioctl(fd, TIOCSCTTY, 0) < 0) _exit(127);
    for (int i = 0; i < 3; i++) dup2(fd, i);
    if (fd > 2) close(fd);
    execvp(vec[0], vec);
    _exit(127);
  }
  int err = errno;
  free(vec);
  return pid < 0 ? -err : pid;
}
