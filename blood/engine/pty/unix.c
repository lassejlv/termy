/* What the pty needs from C: the code between fork and exec, which may only make async-signal-safe
 * calls, the passwd entry, and the process-wide count of reapers (Blood has no mutable globals). */
#define _GNU_SOURCE
#define _DARWIN_C_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <pwd.h>
#include <signal.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

extern char **environ;

/* A close-on-exec pipe. 0, or an errno. */
int32_t termy_engine_pipe(int32_t *reader, int32_t *writer) {
  int fds[2];
#ifdef __linux__
  if (pipe2(fds, O_CLOEXEC) < 0) return errno;
#else
  if (pipe(fds) < 0) return errno;
  fcntl(fds[0], F_SETFD, FD_CLOEXEC);
  fcntl(fds[1], F_SETFD, FD_CLOEXEC);
#endif
  *reader = fds[0];
  *writer = fds[1];
  return 0;
}

/* The NUL-terminated strings of `block` as a NULL-terminated array. */
static char **split(const uint8_t *block, size_t len) {
  size_t n = 0;
  for (size_t i = 0; i < len; i++) n += block[i] == 0;
  char **out = calloc(n + 1, sizeof *out);
  if (!out) return NULL;
  char *at = (char *)(uintptr_t)block;
  for (size_t k = 0; k < n; k++, at += strlen(at) + 1) out[k] = at;
  return out;
}

/* Only async-signal-safe calls. Reports the errno of whatever failed through `report`. */
static void child(int tty, int report, char **argv, char **envp, const char *cwd) {
  sigset_t none;
  int err;
  for (int i = 0; i < 3; i++)
    if (dup2(tty, i) < 0) goto fail;
  sigemptyset(&none);
  sigprocmask(SIG_SETMASK, &none, NULL);
  if (cwd && chdir(cwd) < 0) goto fail;
  if (setsid() < 0) goto fail;
  if (ioctl(0, TIOCSCTTY, 0) < 0) goto fail;
  for (int sig = 1; sig <= 31; sig++) signal(sig, SIG_DFL);
  environ = envp;
  execvp(argv[0], argv + 1);
fail:
  err = errno;
  while (write(report, &err, sizeof err) < 0 && errno == EINTR) {
  }
  _exit(127);
}

/* Starts a child on `tty`, its controlling terminal and stdio. `argv` holds the program, then
 * argv[0] and the arguments; `envp` is the whole environment; `cwd` is empty for the current
 * directory. Every string ends in a NUL. Returns the pid once the child runs the program, or
 * -errno. */
int32_t termy_engine_pty_spawn(int32_t tty, const uint8_t *argv, size_t argv_len, const uint8_t *envp,
                               size_t envp_len, const uint8_t *cwd, size_t cwd_len) {
  int32_t out = -ENOMEM, reader = -1, writer = -1;
  int fd = -1, report = -1, err = 0;
  char **args = split(argv, argv_len), **env = split(envp, envp_len);
  if (!args || !env) goto done;
  if ((err = termy_engine_pipe(&reader, &writer)) != 0) {
    out = -err;
    goto done;
  }
  /* Above the stdio descriptors the child replaces, which this process may have closed. */
  if ((fd = fcntl(tty, F_DUPFD_CLOEXEC, 3)) < 0 || (report = fcntl(writer, F_DUPFD_CLOEXEC, 3)) < 0) {
    out = -errno;
    goto done;
  }
  pid_t pid = fork();
  if (pid == 0) child(fd, report, args, env, cwd_len ? (const char *)cwd : NULL);
  if (pid < 0) {
    out = -errno;
    goto done;
  }
  close(report);
  close(writer);
  report = writer = -1;
  ssize_t n;
  while ((n = read(reader, &err, sizeof err)) < 0 && errno == EINTR) {
  }
  if (n == (ssize_t)sizeof err) {
    while (waitpid(pid, NULL, 0) < 0 && errno == EINTR) {
    }
    out = -err;
  } else {
    out = pid;
  }
done:
  if (fd >= 0) close(fd);
  if (report >= 0) close(report);
  if (writer >= 0) close(writer);
  if (reader >= 0) close(reader);
  free(args);
  free(env);
  return out;
}

/* The login shell of this user's passwd entry: its length, 0 for none or one longer than `len`. */
size_t termy_engine_passwd_shell(uint8_t *out, size_t len) {
  for (size_t size = 1024; size <= 1 << 20; size *= 4) {
    struct passwd entry, *found = NULL;
    char *buf = malloc(size);
    if (!buf) return 0;
    int rc = getpwuid_r(getuid(), &entry, buf, size, &found);
    size_t n = rc == 0 && found && entry.pw_shell ? strlen(entry.pw_shell) : 0;
    if (n > len) n = 0;
    if (n) memcpy(out, entry.pw_shell, n);
    free(buf);
    if (rc != ERANGE) return n;
  }
  return 0;
}

static pthread_mutex_t reaper_lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t reaped = PTHREAD_COND_INITIALIZER;
static uint64_t reapers;

/* Counts a reaper in (1) or out (-1). */
void termy_engine_reapers_add(int32_t by) {
  pthread_mutex_lock(&reaper_lock);
  reapers += (uint64_t)(int64_t)by;
  if (reapers == 0) pthread_cond_broadcast(&reaped);
  pthread_mutex_unlock(&reaper_lock);
}

/* Waits until no reaper is left, at most `timeout_ns`. Whether none is. */
int32_t termy_engine_reapers_wait(uint64_t timeout_ns) {
  struct timespec end;
  clock_gettime(CLOCK_REALTIME, &end);
  uint64_t ns = (uint64_t)end.tv_nsec + timeout_ns % 1000000000;
  end.tv_sec += (time_t)(timeout_ns / 1000000000 + ns / 1000000000);
  end.tv_nsec = (long)(ns % 1000000000);
  pthread_mutex_lock(&reaper_lock);
  while (reapers > 0 && pthread_cond_timedwait(&reaped, &reaper_lock, &end) != ETIMEDOUT) {
  }
  int32_t none = reapers == 0;
  pthread_mutex_unlock(&reaper_lock);
  return none;
}
