/* Starts the detached host: a new session, stdin and stderr on /dev/null, stdout on a pipe. */
#define _GNU_SOURCE
#define _DARWIN_C_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <spawn.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#ifdef __APPLE__
#include <crt_externs.h>
/* The private libSystem call iTerm2 and LLDB use: the child answers for its own privacy
 * requests. */
extern int responsibility_spawnattrs_setdisclaim(posix_spawnattr_t *attr, int disclaim);
#define ENVIRON (*_NSGetEnviron())
#else
extern char **environ;
#define ENVIRON environ
#endif

/* Close-on-exec from the start where the system can. */
static int make_pipe(int fds[2]) {
#ifdef __linux__
  return pipe2(fds, O_CLOEXEC) < 0 ? errno : 0;
#else
  if (pipe(fds) < 0) return errno;
  fcntl(fds[0], F_SETFD, FD_CLOEXEC);
  fcntl(fds[1], F_SETFD, FD_CLOEXEC);
  return 0;
#endif
}

static int configure(posix_spawnattr_t *attr, int disclaim) {
  sigset_t none, reset;
  sigemptyset(&none);
  short flags = POSIX_SPAWN_SETSID | POSIX_SPAWN_SETSIGMASK | POSIX_SPAWN_SETSIGDEF;
#ifdef __APPLE__
  sigfillset(&reset);
  flags |= POSIX_SPAWN_CLOEXEC_DEFAULT;
#else
  sigemptyset(&reset);
  sigaddset(&reset, SIGPIPE);
#endif
  int err = posix_spawnattr_setflags(attr, flags);
  if (!err) err = posix_spawnattr_setsigmask(attr, &none);
  if (!err) err = posix_spawnattr_setsigdefault(attr, &reset);
#ifdef __APPLE__
  if (!err && disclaim) err = responsibility_spawnattrs_setdisclaim(attr, 1);
#else
  (void)disclaim;
#endif
  return err;
}

/* `argv` holds NUL-terminated strings back to back, the program first. Fills in the pid and the
 * read end of the child's stdout. 0, or an errno. */
int32_t termy_server_spawn(const uint8_t *argv, size_t len, int32_t disclaim, int32_t *pid, int32_t *out) {
  size_t n = 0;
  for (size_t i = 0; i < len; i++) n += argv[i] == 0;
  if (n == 0) return EINVAL;
  char **vec = calloc(n + 1, sizeof *vec);
  if (!vec) return ENOMEM;
  const char *at = (const char *)argv;
  for (size_t k = 0; k < n; k++, at += strlen(at) + 1) vec[k] = (char *)(uintptr_t)at;

  int fds[2];
  int err = make_pipe(fds);
  if (err) {
    free(vec);
    return err;
  }
  posix_spawnattr_t attr;
  posix_spawn_file_actions_t actions;
  err = posix_spawnattr_init(&attr);
  if (!err) {
    err = posix_spawn_file_actions_init(&actions);
    if (!err) {
      err = configure(&attr, disclaim);
      if (!err) err = posix_spawn_file_actions_adddup2(&actions, fds[1], 1);
      if (!err) err = posix_spawn_file_actions_addopen(&actions, 0, "/dev/null", O_RDONLY, 0);
      if (!err) err = posix_spawn_file_actions_addopen(&actions, 2, "/dev/null", O_WRONLY, 0);
      pid_t child = 0;
      if (!err) err = posix_spawn(&child, vec[0], &actions, &attr, vec, ENVIRON);
      *pid = (int32_t)child;
      posix_spawn_file_actions_destroy(&actions);
    }
    posix_spawnattr_destroy(&attr);
  }
  free(vec);
  close(fds[1]);
  if (err) {
    close(fds[0]);
    return err;
  }
  *out = fds[0];
  return 0;
}
